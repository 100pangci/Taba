//! A single scheduler owns every active plan and all capacity decisions.
//! No archive I/O is performed on the worker's request loop for scheduling.
use super::*;
use std::sync::{Arc, OnceLock};

type Roots = HashSet<[u8; 32]>;
type RootIndex = Arc<OnceLock<Option<Roots>>>;

#[derive(Default)]
pub(super) struct Scope {
    roots: RootIndex,
    paths: OnceLock<Box<Paths>>,
}

struct Paths {
    target: Option<PathBuf>,
    sources: Vec<PathBuf>,
}

impl Item {
    // Plans are immutable for the lifetime of one item, including a retry.
    // Compute the folded forms once, off the filesystem, not on every poll.
    fn paths(&self) -> &Paths {
        self.scope.paths.get_or_init(|| {
            let plan = &self.plan;
            Box::new(Paths {
                target: target(plan).map(reservation::path_key),
                sources: std::iter::once(&plan.source)
                    .chain(plan.members.iter().filter(|p| *p != &plan.source))
                    .map(|p| reservation::path_key(p))
                    .collect(),
            })
        })
    }
}

#[derive(Default)]
pub(super) struct Index {
    pending: Option<(RootIndex, Control, JoinHandle<()>)>,
}
impl Index {
    fn poll(&mut self) {
        if let Some((scope, control, handle)) = &self.pending {
            if handle.is_finished() {
                let (scope, _, handle) = self.pending.take().unwrap();
                let _ = handle.join();
                let _ = scope.set(None);
            } else if Arc::strong_count(scope) == 2 {
                control.cancel();
            }
        }
    }
    fn roots<'a>(&mut self, item: &'a Item) -> Option<&'a Roots> {
        if self.pending.is_none() && item.scope.roots.get().is_none() {
            let scope = item.scope.roots.clone();
            let plan = item.plan.clone();
            let control = Control::default();
            let worker = control.clone();
            self.pending = Some((
                scope.clone(),
                control,
                thread::spawn(move || {
                    let _ = scope.set(index_roots(&plan, &worker));
                }),
            ));
        }
        item.scope.roots.get()?.as_ref()
    }
}

fn index_roots(plan: &Plan, c: &Control) -> Option<Roots> {
    let Operation::Extract {
        selection,
        conflict,
        smart: None,
        encoding: None,
    } = &plan.op
    else {
        return None;
    };
    if *conflict == Conflict::Rename {
        return None;
    }
    let mut current = plan.clone();
    current.refresh_with(c).ok()?;
    if current.identities != plan.identities || current.members != plan.members {
        return None;
    }
    let a = list(&plan.source, None, c).ok()?;
    if a.entries.len() > 10_000 {
        return None;
    }
    let selected = selection.resolve(&a, c).ok()?;
    let mapped = crate::extract::map_with_control(&a, &selected, Some(c)).ok()?;
    let mut roots = HashSet::new();
    for m in mapped {
        c.check().ok()?;
        let first = m.output.split('/').next().filter(|s| !s.is_empty())?;
        // Automatic conflict renaming can create another member of this family.
        let family = first.split(" (").next()?.split('.').next()?;
        roots.insert(Sha256::digest(key(family)).into());
    }
    current.refresh_with(c).ok()?;
    (current.identities == plan.identities && current.members == plan.members).then_some(roots)
}

fn target(plan: &Plan) -> Option<&Path> {
    let dest = plan.dest.as_deref()?;
    if matches!(
        plan.op,
        Operation::Create {
            volume: Some(_),
            ..
        }
    ) {
        // A volume set can reserve multiple generated siblings including REV files.
        Some(dest.parent().unwrap_or(dest))
    } else {
        Some(dest)
    }
}

fn intersects(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn touches_input(target: Option<&Path>, other: &Paths) -> bool {
    target.is_some_and(|a| other.sources.iter().any(|b| intersects(a, b)))
}

fn blocked(candidate: &Item, owner: &Item, sibling: bool, index: &mut Index) -> bool {
    let a = candidate.paths().target.as_deref();
    let b = owner.paths().target.as_deref();
    if touches_input(a, owner.paths()) || touches_input(b, candidate.paths()) {
        return true;
    }
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    if !intersects(a, b) {
        return false;
    }
    // Permit independent entries of one strict batch to make progress during
    // a question, only if both source identities and path families are known.
    if sibling
        && target(&candidate.plan) == target(&owner.plan)
        && matches!(owner.status.as_str(), "conflict" | "password")
        && let Some(left) = index.roots(owner)
        && let Some(right) = index.roots(candidate)
    {
        return !left.is_disjoint(right);
    }
    true
}

impl Store {
    pub(super) fn advance(&mut self, dir: &Path) -> Result<bool> {
        self.index.poll();
        let mut order = Vec::new();
        let mut active = Vec::new();
        for j in self.jobs.values_mut() {
            if !j.children.iter().any(Item::pending) {
                continue;
            }
            j.reap(dir)?;
            if j.children.iter().any(Item::pending) {
                order.push((j.created, j.job_id.clone()));
                for (idx, item) in j.children.iter().enumerate() {
                    if item.active.is_some() || item.status == "password" {
                        active.push((j.job_id.clone(), idx));
                    }
                }
            }
        }
        let mut slots = self.parallelism.saturating_sub(
            active
                .iter()
                .filter(|(id, n)| self.jobs[id].children[*n].active.is_some())
                .count(),
        );
        if slots == 0 || order.is_empty() {
            return Ok(!order.is_empty());
        }
        order.sort_unstable();
        for (_, id) in order {
            // A batch is ordered. Its later items must remain stoppable
            // while the first one is running. Share slots between jobs.
            if self.jobs[&id].paused
                || self.jobs[&id]
                    .children
                    .iter()
                    .any(|i| i.status == "running")
            {
                continue;
            }
            for idx in 0..self.jobs[&id].children.len() {
                let candidate = &self.jobs[&id].children[idx];
                if candidate.status != "queued"
                    || active.iter().any(|(owner, n)| {
                        blocked(
                            candidate,
                            &self.jobs[owner].children[*n],
                            *owner == id,
                            &mut self.index,
                        )
                    })
                {
                    continue;
                }
                let job = self.jobs.get_mut(&id).unwrap();
                job.start(idx, dir)?;
                if job.children[idx].active.is_some() {
                    active.push((id.clone(), idx));
                    slots -= 1;
                    if slots == 0 {
                        return Ok(true);
                    }
                    break;
                }
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_recognizes_the_same_target_families_as_reservations() {
        let overlap =
            |a: &Path, b: &Path| intersects(&reservation::path_key(a), &reservation::path_key(b));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let target = root.join("out");
        let alias = root.join("alias").join("..").join("out");
        assert!(overlap(&alias, &target));
        assert!(overlap(&target, &alias.join("folder")));
        assert!(overlap(&target, &root.join("OUT")));
        assert!(!overlap(&target, &root.join("output")));
        assert!(!overlap(&target, &alias.join("..").join("other")));
    }
}
