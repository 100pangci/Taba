//! Never restart a write after losing the worker. Only trust the portion of
//! the delivery journal that can be checked against the actual destination.
use super::*;

fn valid(job: &Job, name: &std::ffi::OsStr) -> bool {
    job.job_id.len() == 32
        && job.job_id.bytes().all(|b| b.is_ascii_hexdigit())
        && name == format!("{}.json", job.job_id).as_str()
        && matches!(job.version, 1..=3)
        && job.attempt > 0
        && !job.key.is_empty()
        && job.key.len() <= 128
        && (1..=10_000).contains(&job.children.len())
        && job.children.iter().enumerate().all(|(n, i)| {
            i.id == n + 1
                && (job.version != 1 || !extended(&i.plan))
                && (i.pending()
                    || matches!(
                        i.status.as_str(),
                        "completed"
                            | "failed"
                            | "partial"
                            | "interrupted"
                            | "cancelled"
                            | "skipped"
                    ))
        })
}

fn recovery(old: Option<&str>, current: Option<&str>) -> &'static str {
    match (old, current) {
        (Some(a), Some(b)) if a == b => "worker_lost",
        (Some(_), Some(_)) => "reboot",
        _ => "unknown",
    }
}
fn load_job(path: &Path) -> Result<Job> {
    const LIMIT: u64 = 32 * 1024 * 1024;
    let f = journal::open_private(path, false)?;
    if f.metadata()?.len() > LIMIT {
        return Err(Error::msg(Code::Limit, "service.length"));
    }
    serde_json::from_reader(io::BufReader::new(f.take(LIMIT + 1)))
        .map_err(|_| Error::option("service.invalid"))
}

impl Store {
    pub(super) fn restore(dir: &Path) -> Result<Self> {
        let mut remaining = 128 * 1024 * 1024;
        let mut db = Self::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.path().extension() != Some("json".as_ref()) {
                continue;
            }
            let mut job = match load_job(&entry.path()) {
                Ok(job) if valid(&job, &entry.file_name()) => job,
                _ => {
                    db.invalid_records += 1;
                    continue;
                }
            };
            job.restored = true;
            let mut changed = false;
            if job.children.iter().any(Item::pending) {
                job.recovery = Some(recovery(job.boot_id.as_deref(), db.boot_id.as_deref()).into());
                job.boot_id = db.boot_id.clone();
                changed = true;
            }
            for i in &mut job.children {
                let log = journal::path(dir, &job.job_id, i.id);
                let started = i.started
                    || matches!(i.status.as_str(), "running" | "conflict" | "password")
                    || job.version < 3 && matches!(i.status.as_str(), "failed" | "interrupted");
                let missing =
                    started && i.plan.dest.is_some() && !log.try_exists().unwrap_or(false);
                let recorded = log
                    .symlink_metadata()
                    .is_ok_and(|m| m.len() > 0 || reparse(&m));
                if missing
                    || recorded
                        && (i.pending()
                            || i.retryable()
                            || (i.status == "partial" && (i.uncertain || i.result.is_null())))
                {
                    let already_partial_uncertain = i.status == "partial" && i.uncertain;
                    let (rows, damaged) = journal::load(dir, &job.job_id, i.id);
                    if damaged {
                        db.invalid_records += 1
                    }
                    let (files, inodes) = scan_root(&i.plan)
                        .filter(|_| !rows.is_empty())
                        .map(|r| scan_files(&r, matches!(i.plan.op, Operation::Extract { .. })))
                        .unwrap_or_default();
                    let rec = reconcile(&rows, &files, &inodes, &mut remaining);
                    i.verification = Some((rec.confirmed, rec.unresolved, damaged || missing));
                    i.review = rec.review;
                    if i.status != "partial" || !i.uncertain {
                        i.status = "partial".into();
                        i.uncertain = true;
                        changed = true;
                    }
                    if !already_partial_uncertain || i.error.is_none() {
                        // v1 workers persist a language-invariant message. Clients only
                        // localize this historical field at presentation time.
                        let error = Language::Chinese.format(
                            "error.stopped",
                            &[
                                ("done", &rec.confirmed.to_string()),
                                (
                                    "pending",
                                    &(i.review.len() + rec.unresolved + usize::from(damaged))
                                        .to_string(),
                                ),
                            ],
                        );
                        if i.error.as_deref() != Some(error.as_str()) {
                            i.error = Some(error);
                            changed = true;
                        }
                    }
                    if i.request_id.is_some() {
                        i.request_id = None;
                        changed = true;
                    }
                } else if i.status == "password" {
                    i.request_id = Some(random()?);
                    changed = true;
                } else if i.pending() {
                    i.status = "interrupted".into();
                    i.request_id = None;
                    changed = true;
                }
            }
            if changed {
                job.save(dir)?
            }
            db.jobs.insert(job.job_id.clone(), job);
        }

        db.repair_retries(dir)?;
        Ok(db)
    }

    // The child is made durable first. Restore the reverse index before a
    // client can clear it, including after a crash between the two renames.
    fn repair_retries(&mut self, dir: &Path) -> Result<()> {
        let children = self
            .jobs
            .values()
            .filter_map(|j| Some((j.parent.clone()?, j.job_id.clone(), j.retried_from.clone())))
            .collect::<Vec<_>>();
        for (parent, id, mut indices) in children {
            let Some(job) = self.jobs.get(&parent) else {
                continue;
            };
            if indices.is_empty() {
                // A v1/v2 retry cloned the plan, then refreshed the volume
                // family and downgraded overwrite to ask. These fields survive
                // both changes. Ambiguous matches must not permit replay.
                let resolved = legacy_indices(&job.children, &self.jobs[&id].children);
                let unique;
                (indices, unique) = resolved.unwrap_or_else(|| {
                    self.invalid_records += 1;
                    (
                        job.children
                            .iter()
                            .filter(|i| i.retryable())
                            .map(|i| i.id)
                            .collect(),
                        false,
                    )
                });
                if unique {
                    let child = self.jobs.get_mut(&id).unwrap();
                    child.retried_from.clone_from(&indices);
                    child.version = 3;
                    child.save(dir)?;
                }
            }
            let job = self.jobs.get_mut(&parent).unwrap();
            let mut changed = false;
            for n in indices {
                let Some(item) = n.checked_sub(1).and_then(|i| job.children.get_mut(i)) else {
                    self.invalid_records += 1;
                    continue;
                };
                if item.retried_as.is_none() {
                    item.retried_as = Some(id.clone());
                    changed = true;
                }
            }
            if changed {
                job.version = 3;
                job.save(dir)?;
            }
        }
        Ok(())
    }
}

// Match source to source or a volume in either direction. Matching two
// arbitrary volume names would make unrelated plans equivalent.
fn legacy_indices(parent: &[Item], retry: &[Item]) -> Option<(Vec<usize>, bool)> {
    use std::{collections::BTreeSet, iter::once, mem::discriminant};
    let mut index = HashMap::new();
    for item in parent {
        let plan = &item.plan;
        for (member, path) in
            once((false, &plan.source)).chain(plan.members.iter().map(|path| (true, path)))
        {
            let ids = index
                .entry((discriminant(&plan.op), &plan.dest, member, path))
                .or_insert_with(Vec::new);
            if ids.last() != Some(&item.id) {
                ids.push(item.id);
            }
        }
    }
    let mut matched = BTreeSet::new();
    let mut unique = true;
    let mut previous = 0;
    for item in retry {
        let plan = &item.plan;
        let mut candidate = None;
        for (member, path) in [(false, &plan.source), (true, &plan.source)]
            .into_iter()
            .chain(plan.members.iter().map(|path| (false, path)))
        {
            if let Some(ids) = index.get_mut(&(discriminant(&plan.op), &plan.dest, member, path)) {
                let first = ids[0];
                unique &= ids.len() == 1 && candidate.is_none_or(|id| id == first);
                candidate = Some(first);
                // Consume a shared group only once. Keep one witness for
                // subsequent lookups, even for 10,000 identical plans.
                matched.insert(first);
                matched.extend(ids.drain(1..));
            }
        }
        let id = candidate?;
        unique &= id > previous;
        previous = id;
    }
    Some((matched.into_iter().collect(), unique))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn request(action: &str, id: &str, child: &str) -> Request {
        Request {
            version: 3,
            action: action.into(),
            id: id.into(),
            request: String::new(),
            answer: child.into(),
            plans: vec![],
        }
    }

    #[test]
    fn legacy_retry_does_not_claim_unrelated_failed_siblings() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let mut db = Store::new();
        let mut initial = request("submit", "legacy", "");
        for name in ["a.zip", "b.zip"] {
            let path = dir.join(name);
            fs::write(&path, b"test").unwrap();
            initial.plans.push(Plan::read(path, None).unwrap());
        }
        let receipt = handle(initial, None, &mut db, dir).unwrap();
        let parent = receipt["job_id"].as_str().unwrap();
        for i in &mut db.jobs.get_mut(parent).unwrap().children {
            i.status = "failed".into();
        }
        let receipt = handle(request("retry", parent, "1"), None, &mut db, dir).unwrap();
        let first = receipt["job_id"].as_str().unwrap();
        for j in db.jobs.values_mut() {
            j.version = 1;
            j.retried_from.clear();
            for i in &mut j.children {
                i.retried_as = None;
            }
            j.save(dir).unwrap();
        }
        let mut db = Store::restore(dir).unwrap();
        assert_eq!(
            db.jobs[parent].children[0].retried_as.as_deref(),
            Some(first)
        );
        assert_eq!(db.jobs[parent].children[1].retried_as, None);
        assert_eq!(
            handle(request("retry", parent, "1"), None, &mut db, dir).unwrap()["job_id"],
            first
        );
        let next = handle(request("retry", parent, "2"), None, &mut db, dir).unwrap();
        assert_ne!(next["job_id"], first);
        assert_eq!(
            next["children"][0]["source"],
            dir.join("b.zip").to_str().unwrap()
        );
        assert_eq!(Store::restore(dir).unwrap().jobs.len(), 3);
    }

    #[test]
    fn ambiguous_legacy_sources_block_replay_without_expanding_the_cross_product() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("part.zip");
        fs::write(&path, b"fixture").unwrap();
        let mut db = Store::new();
        let mut initial = request("submit", "original", "");
        initial.plans.push(Plan::read(path, None).unwrap());
        let receipt = handle(initial, None, &mut db, dir.path()).unwrap();
        let parent = receipt["job_id"].as_str().unwrap();
        let job = &db.jobs[parent];
        let copies = (1..=10_000)
            .map(|id| Item {
                id,
                ..serde_json::from_value(serde_json::to_value(&job.children[0]).unwrap()).unwrap()
            })
            .collect::<Vec<_>>();
        let (indices, unique) = legacy_indices(&copies, &copies).unwrap();
        assert!(!unique);
        assert_eq!(indices, (1..=10_000).collect::<Vec<_>>());
        assert!(legacy_indices(&[], &copies).is_none());
    }

    #[test]
    fn lost_receipt_lookup_checks_identity_without_another_submission() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = dir.join("input.zip");
        fs::write(&path, b"sample").unwrap();
        let mut db = Store::new();
        let mut initial = request("submit", "lost", "");
        initial.plans = vec![Plan::read(path, None).unwrap()];
        let hash = submission_id(&initial.plans).unwrap().0;
        let accepted = handle(initial, None, &mut db, dir).unwrap();
        drop(db);
        let mut db = Store::restore(dir).unwrap();
        for (key, digest) in [("lost", "wrong"), ("other", hash.as_str())] {
            assert!(handle(request("receipt", key, digest), None, &mut db, dir).is_err());
        }
        let found = handle(request("receipt", "lost", &hash), None, &mut db, dir).unwrap();
        assert_eq!(found["job_id"], accepted["job_id"]);
        assert_eq!(db.jobs.len(), 1);
    }

    #[test]
    fn uncertain_partial_with_result_rechecks_missing_and_rewritten_outputs_on_every_restore() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let archive = dir.join("source.zip");
        let output = dir.join("out");
        fs::write(&archive, b"synthetic archive identity").unwrap();
        fs::create_dir(&output).unwrap();
        let plan = Plan::read(
            archive,
            Some(&ExtractRequest {
                selection: Selection::all(),
                dest: output.clone(),
                conflict: Conflict::Fail,
            }),
        )
        .unwrap();

        let job_id = "a".repeat(32);
        let rewritten = output.join("rewritten.bin");
        let missing = output.join("missing.bin");
        let first_source = dir.join("first.source");
        let second_source = dir.join("second.source");
        fs::write(&first_source, b"first published bytes").unwrap();
        fs::write(&second_source, b"second published bytes").unwrap();
        let log = journal::open(dir, &job_id, 1).unwrap();
        journal::scoped(log, &Control::default(), || {
            journal::deliver(&first_source, &rewritten, || {
                fs::copy(&first_source, &rewritten)?;
                Ok(())
            })?;
            journal::deliver(&second_source, &missing, || {
                fs::copy(&second_source, &missing)?;
                Ok(())
            })
        })
        .unwrap();
        fs::write(&rewritten, b"rewritten by another operation").unwrap();
        fs::remove_file(&missing).unwrap();

        let result = json!({"completed":2,"skipped":0,"failed":1});
        let reason = Some("original partial failure".to_owned());
        let job = Job {
            version: 3,
            job_id: job_id.clone(),
            key: "synthetic-partial".into(),
            fingerprint: "synthetic-fingerprint".into(),
            attempt: 1,
            parent: None,
            retried_from: vec![],
            boot_id: None,
            recovery: None,
            restored: false,
            retry_index_pending: false,
            reservations: Default::default(),
            created: 1,
            paused: false,
            children: vec![Item {
                id: 1,
                plan,
                status: "partial".into(),
                error: reason.clone(),
                request_id: None,
                result: result.clone(),
                bytes: 0,
                retried_as: None,
                uncertain: true,
                started: true,
                password: None,
                active: None,
                review: vec![],
                verification: None,
                scope: Default::default(),
            }],
        };
        job.save(dir).unwrap();

        let (rows, damaged) = journal::load(dir, &job_id, 1);
        assert!(!damaged);
        let (files, inodes) = scan_files(&output, true);
        let rec = reconcile(&rows, &files, &inodes, &mut (128 * 1024 * 1024));
        assert_eq!(rec.review, [rewritten.display().to_string()]);
        assert_eq!(rec.unresolved, 1);

        for _ in 0..2 {
            let mut restored = Store::restore(dir).unwrap();
            let child = &restored.jobs[&job_id].children[0];
            assert_eq!(child.review, [rewritten.display().to_string()]);
            assert_eq!(child.result, result);
            assert_eq!(child.error, reason);
            assert_eq!(
                child.view()["verification"],
                json!({
                    "confirmed": 0, "unresolved": 1, "incomplete": false
                })
            );
            assert!(handle(request("retry", &job_id, "1"), None, &mut restored, dir).is_err());
        }
    }
}
