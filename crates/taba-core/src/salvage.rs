//! Opt-in rescue of complete files, never an assertion about archive integrity.
use crate::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::Path,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SalvageStatus {
    Verified,
    Failed,
    Skipped,
    Unverified,
}

#[derive(Debug, Clone, Serialize)]
pub struct SalvageItem {
    pub index: u32,
    pub path: String,
    pub status: SalvageStatus,
    pub reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

fn ambiguous_names(a: &Archive, c: &Control) -> Result<HashSet<String>> {
    let mut names = HashMap::new();
    let mut bad = HashSet::new();
    let mut budget = IndexBudget::default();
    for entry in &a.entries {
        c.check()?;
        let mut path = entry.path.as_str();
        let mut explicit = true;
        loop {
            budget.charge(path.len())?;
            let name = key(path);
            let dir = entry.dir() || !explicit;
            let (original, is_dir, seen) = names.entry(name.clone()).or_insert((path, dir, false));
            if *original != path || *is_dir != dir || *seen && explicit {
                bad.insert(name);
            }
            *seen |= explicit;
            if let Some((ancestor, _)) = path.rsplit_once('/') {
                path = ancestor;
                explicit = false;
            } else {
                break;
            }
        }
    }
    Ok(bad)
}

fn check(
    entry: &Entry,
    ambiguous: &HashSet<String>,
) -> std::result::Result<u32, (SalvageStatus, &'static str)> {
    use SalvageStatus::*;
    if entry.link || relative(&entry.path).is_err() {
        return Err((Skipped, "salvage.unsafe"));
    }
    let mut path = entry.path.as_str();
    loop {
        if ambiguous.contains(&key(path)) {
            return Err((Skipped, "salvage.ambiguous"));
        }
        if let Some((ancestor, _)) = path.rsplit_once('/') {
            path = ancestor;
        } else {
            break;
        }
    }
    if entry.dir() {
        return Err((Skipped, "salvage.directory"));
    }
    if entry.size.is_none() {
        return Err((Unverified, "salvage.unknown"));
    }
    entry
        .crc
        .as_ref()
        .and_then(|s| u32::from_str_radix(s, 16).ok())
        .ok_or((Unverified, "salvage.no_crc"))
}

fn verify(stage: &Stage, path: &Path, expected: u32, c: &Control) -> Result<Option<String>> {
    let mut file = stage.open_owned(path, false)?;
    let mut sha = Sha256::new();
    let mut crc = crc32fast::Hasher::new();
    let mut data = vec![0; 256 * 1024];
    loop {
        c.check()?;
        let read = file.read(&mut data)?;
        if read == 0 {
            break;
        }
        c.update(|p| p.done += read as u64)?;
        sha.update(&data[..read]);
        crc.update(&data[..read]);
    }
    stage.seal(path)?;
    Ok((crc.finalize() == expected).then(|| hex_lower(&sha.finalize())))
}

pub fn salvage(
    source: &Path,
    output: &Path,
    password: Option<&str>,
    c: &Control,
) -> Result<Report> {
    use SalvageStatus::*;
    let source = normal(source)?;
    Stage::reject_source(&source)?;
    let _guard = DirGuard::take(
        source
            .parent()
            .ok_or_else(|| Error::option("repair.destination"))?,
        false,
    )?;
    let before = stamp(&source)?;
    let output = normal(output)?;
    let target = delivery::Target::new(&output, 0)?;
    let archive = engine::list_with(&source, password, c, true)?;
    let ambiguous = ambiguous_names(&archive, c)?;
    let verify_source = || {
        if stamp(&source)? != before {
            return Err(Error::msg(Code::Changed, "model.changed").at(&source));
        }
        archive.check_source_with(c)
    };
    verify_source()?;
    Stage::write(target.parent(), |stage| {
        let mut tree = target.start(stage)?;
        let mut report = Report {
            warnings: archive.warnings,
            ..Report::default()
        };
        let mut results = Vec::with_capacity(archive.entries.len());
        for entry in &archive.entries {
            c.check()?;
            let path = stage.path().join(entry.index.to_string());
            let mut sha256 = None;
            let (status, reason) = match check(entry, &ambiguous) {
                Err(issue) => issue,
                Ok(crc) => {
                    let result =
                        extract::unpack_with(&archive, &[entry.index], stage, password, c, true);
                    match result {
                        Ok(()) => {
                            c.begin("salvage.verifying", entry.size)?;
                            sha256 = verify(stage, &path, crc, c)?;
                            if sha256.is_some() {
                                tree.put(&path, &entry.path)?;
                                (Verified, "salvage.good")
                            } else {
                                (Failed, "salvage.bad_crc")
                            }
                        }
                        Err(err) => match err.code {
                            Code::Corrupt => (Failed, "salvage.bad_data"),
                            Code::MissingVolume => (Unverified, "salvage.incomplete"),
                            Code::Unsupported => (Unverified, "salvage.decoder"),
                            Code::Limit => (Unverified, "salvage.limit"),
                            _ => return Err(err),
                        },
                    }
                }
            };
            match status {
                Verified => report
                    .completed
                    .push(output.join(&entry.path).display().to_string()),
                Failed => report.failed.push(entry.path.clone()),
                Skipped | Unverified => report.skipped.push(entry.path.clone()),
            }
            results.push(SalvageItem {
                index: entry.index,
                path: entry.path.clone(),
                status,
                reason,
                sha256,
            });
        }
        report.salvage = Some(results);
        if report.has_output() {
            tree.publish(c, verify_source)?;
        } else {
            verify_source()?;
        }
        Ok(report)
    })
}
