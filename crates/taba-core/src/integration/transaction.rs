use super::record::{Ledger, Mark, Record, Registration, fingerprints};
use super::*;

#[derive(Clone, Debug)]
pub struct Revision(Ledger);

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    #[serde(skip)]
    pub revision: Revision,
    pub installed: bool,
    pub registered: bool,
    pub moved: bool,
    pub outdated: bool,
    pub legacy: bool,
    pub interrupted: bool,
    pub exe: Option<PathBuf>,
    pub selection: Selection,
    pub missing: Vec<String>,
    pub foreign: Vec<String>,
    pub changed: usize,
    pub refresh_failed: bool,
}

impl Status {
    /// Registration choices which may still have live entries. The pending
    /// target alone is empty during removal. Actual writes require a fresh
    /// value and ownership check, even after the user reviews this scope.
    pub fn removal_scope(&self) -> Selection {
        self.revision.0.removal_scope()
    }

    pub fn partial(&self) -> bool {
        !self.foreign.is_empty() || self.refresh_failed
    }
    pub fn description(&self, language: Language) -> String {
        language.text(self.message()).into()
    }
    pub fn message(&self) -> &'static str {
        if self.interrupted && !self.registered {
            "integration.removing"
        } else if self.interrupted {
            "integration.interrupted"
        } else if !self.foreign.is_empty() {
            "integration.kept"
        } else if self.refresh_failed {
            "integration.refresh_failed"
        } else if self.moved {
            "integration.moved"
        } else if self.legacy {
            "integration.migrate"
        } else if self.installed {
            "integration.installed"
        } else if self.registered {
            "integration.needs_repair"
        } else {
            "integration.absent"
        }
    }
}

struct Inspection {
    owned: Entries,
    foreign: Vec<String>,
    missing: Vec<String>,
}

fn inspect(
    platform: &Platform,
    ledger: &Ledger,
    desired: &Entries,
    c: &Control,
) -> Result<Inspection> {
    let mut owned = Entries::new();
    let mut foreign = vec![];
    let mut missing = vec![];
    let ids = ledger
        .tracked()
        .flat_map(|r| r.marks.keys())
        .chain(desired.keys())
        .collect::<BTreeSet<_>>();
    for id in ids {
        c.check()?;
        match platform.read(id)? {
            Some(live) => {
                let mark = Mark::from(&live);
                if ledger.tracked().any(|r| r.marks.get(id) == Some(&mark)) {
                    owned.insert(id.clone(), live);
                } else {
                    foreign.push(id.clone());
                }
            }
            None if ledger.target().marks.contains_key(id) => missing.push(id.clone()),
            None => {}
        }
    }
    Ok(Inspection {
        owned,
        foreign,
        missing,
    })
}

fn status(exe: &Path, ledger: &Ledger, inspection: Inspection, desired: &Entries) -> Status {
    let target = ledger.target();
    let registered = target.exe.is_some();
    let moved = target.exe.as_deref().is_some_and(|saved| saved != exe);
    let interrupted = ledger.pending.is_some();
    let outdated = registered && !target.legacy && target.marks != fingerprints(desired);
    Status {
        revision: Revision(ledger.clone()),
        registered,
        installed: registered
            && !moved
            && !outdated
            && !interrupted
            && inspection.missing.is_empty()
            && inspection.foreign.is_empty(),
        exe: target.exe.clone(),
        legacy: target.legacy,
        interrupted,
        outdated,
        moved,
        selection: target.selection.clone(),
        foreign: inspection.foreign,
        missing: inspection.missing,
        changed: 0,
        refresh_failed: false,
    }
}

pub fn manage(op: Operation, choices: Choices, c: &Control) -> Result<Status> {
    manage_if(op, choices, None, c)
}

/// An open settings panel may be stale after a change by another window.
pub fn manage_if(
    op: Operation,
    choices: Choices,
    expected: Option<&Revision>,
    c: &Control,
) -> Result<Status> {
    c.check()?;
    let exe = std::env::current_exe()?;
    let platform = Platform::new()?;
    let writing = op != Operation::Status;
    let root = crate::queue::integration_root(writing)?;
    let _guard = if writing {
        let file = crate::queue::journal::open_lock(&root.join("integration.lock"))?;
        file.try_lock()
            .map_err(|_| Error::msg(Code::Conflict, "integration.busy"))?;
        Some(file)
    } else {
        None
    };
    let mut record = Record::read(&platform, &root, &exe)?;
    if expected.is_some_and(|prior| &prior.0 != record.ledger()) {
        return Err(Error::msg(Code::Changed, "integration.changed"));
    }
    execute(&platform, &mut record, &exe, op, choices, c)
}

fn execute(
    platform: &Platform,
    record: &mut Record,
    exe: &Path,
    op: Operation,
    choices: Choices,
    c: &Control,
) -> Result<Status> {
    let ledger = record.ledger();
    if ledger.pending.is_some() && op == Operation::Install {
        return Err(Error::msg(Code::Changed, "integration.interrupted"));
    }
    let target = ledger.target();
    let fallback = if target.exe.is_none() && op == Operation::Install {
        Selection::all()
    } else {
        target.selection.clone()
    };
    let op = if op == Operation::Repair
        && ledger.pending.is_some()
        && target.exe.is_none()
        && choices.extensions.is_none()
        && choices.actions.is_none()
    {
        Operation::Uninstall
    } else {
        op
    };
    let selection = choices.resolve(op, fallback)?;
    #[cfg(windows)]
    let adapter_missing = !selection.actions.is_empty()
        && !crate::existing(&exe.with_file_name("taba_explorer.dll"))?
            .is_some_and(|item| item.is_file() && item.len() > 0);
    #[cfg(windows)]
    if adapter_missing && op != Operation::Status {
        return Err(Error::msg(Code::MissingEngine, "integration.adapter"));
    }
    let desired = if selection == Selection::default() {
        Entries::new()
    } else {
        platform.render(exe, &selection)?
    };
    let check = inspect(platform, ledger, &desired, c)?;
    if op == Operation::Status {
        #[cfg(windows)]
        let check = {
            let mut checked = check;
            if adapter_missing {
                checked.missing.push("taba_explorer.dll".into());
            }
            checked
        };
        return Ok(status(exe, ledger, check, &desired));
    }
    for id in &check.foreign {
        if desired.contains_key(id) {
            return Err(Error::msg(Code::Conflict, "integration.foreign").at(id));
        }
    }
    #[cfg(target_os = "linux")]
    if ledger.pending.is_some()
        && let Some(token) = &ledger.scratch
    {
        for id in ledger
            .tracked()
            .flat_map(|r| r.marks.keys())
            .collect::<BTreeSet<_>>()
        {
            c.check()?;
            platform.reclaim(token, id, |entry| {
                let mark = Mark::from(entry);
                ledger.tracked().any(|r| r.marks.get(id) == Some(&mark))
            })?;
        }
    }

    let parents = ledger.parents();
    let new_parents = platform.missing_parents(&desired)?;
    let needed = platform.parents(&desired)?;
    let retained = parents
        .union(&new_parents)
        .filter(|p| needed.contains(*p))
        .cloned()
        .collect();
    let after = Registration::new(exe, selection, &desired, retained);
    let retired = parents
        .difference(&needed)
        .cloned()
        .collect::<BTreeSet<_>>();
    let final_record = Ledger::new(platform, after.clone());
    let changes = check
        .owned
        .keys()
        .chain(desired.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|id| check.owned.get(*id) != desired.get(*id))
        .collect::<Vec<_>>();
    let mut refresh_failed = false;
    if !changes.is_empty() || ledger.pending.is_some() || ledger.owned != after {
        c.check()?;
        let original = ledger.clone();
        // A retry may encounter both old and new values. Only carry forward
        // exact previously recorded matches, never a third party's value.
        let mut transaction = Ledger::new(platform, ledger.owned.clone());
        // A second interruption must not forget choices from the first intent.
        transaction.owned.selection = ledger.removal_scope();
        transaction.owned.marks = fingerprints(&check.owned);
        transaction.owned.created = parents;
        transaction.pending = Some(after);
        #[cfg(target_os = "linux")]
        {
            let mut nonce = [0u8; 16];
            getrandom::fill(&mut nonce).map_err(|_| Error::msg(Code::Io, "service.random"))?;
            let token = crate::hex_lower(&nonce);
            platform.begin(&token)?;
            transaction.scratch = Some(token);
        }
        record.save(transaction)?;
        let mut done = vec![];
        let update = (|| -> Result<()> {
            for &id in &changes {
                c.check()?;
                let old = check.owned.get(id);
                let new = desired.get(id);
                platform.replace(id, old, new)?;
                done.push(id);
            }
            c.check()?;
            verify(platform, &check.owned, &desired)?;
            Ok(())
        })();
        if let Err(error) = update {
            let restore = (|| -> Result<()> {
                for id in done.iter().rev() {
                    platform.replace(id, desired.get(*id), check.owned.get(*id))?;
                }
                verify(platform, &desired, &check.owned)?;
                platform.prune(&new_parents)?;
                record.save(original)
            })();
            if let Err(failure) = restore {
                return Err(incomplete(failure));
            }
            return Err(error);
        }
        // Once removal of unused parents starts the intent must remain
        // recoverable. A new transaction can finish it without replaying data.
        platform.prune(&retired).map_err(incomplete)?;
        record.save(final_record).map_err(incomplete)?;
        if !changes.is_empty() || original.pending.is_some() {
            refresh_failed = platform.notify().is_err();
        }
    } else if op == Operation::Repair && !desired.is_empty() {
        refresh_failed = platform.notify().is_err();
    }
    let mut result = status(
        exe,
        record.ledger(),
        Inspection {
            owned: Entries::new(),
            missing: vec![],
            foreign: vec![],
        },
        &desired,
    );
    result.changed = changes.len();
    result.foreign = check.foreign;
    result.refresh_failed = refresh_failed;
    Ok(result)
}

fn incomplete(error: Error) -> Error {
    Error::msg(Code::Changed, "integration.recover").caused_by(error)
}

fn verify(platform: &Platform, old: &Entries, new: &Entries) -> Result<()> {
    for id in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
        if platform.read(id)?.as_ref() != new.get(id) {
            return Err(Error::msg(Code::Changed, "integration.changed").at(id));
        }
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
