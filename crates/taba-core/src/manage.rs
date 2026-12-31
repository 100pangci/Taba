mod common;
mod disk;
mod publication;

use self::{
    common::{
        Desired, Prepared, attach_partial, desired_tree, full_archive_path, normalized_entries,
        relative_base, relative_entry, strip_archive_base,
    },
    disk::{DiskSource, DiskTarget, disk_path, disk_rename},
};
use crate::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Debug)]
pub enum Location {
    Disk(PathBuf),
    Archive(Arc<Archive>, String),
}

pub struct Plan {
    kind: PlanKind,
    paths: Vec<String>,
    conflicts: Vec<String>,
    mismatch: Option<String>,
}

impl fmt::Debug for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plan")
            .field("paths", &self.paths)
            .field("conflicts", &self.conflicts)
            .field("mismatch", &self.mismatch)
            .finish()
    }
}

enum PlanKind {
    DiskTransfer {
        source: DiskSource,
        target: DiskTarget,
        cut: bool,
    },
    DiskToArchive {
        source: DiskSource,
        archive: Arc<Archive>,
        base: String,
        target: ArchiveTarget,
        cut: bool,
    },
    ArchiveToDisk {
        source: ArchiveSource,
        target: DiskTarget,
        cut: bool,
        remove: Option<ArchiveChange>,
    },
    ArchiveToArchive {
        source: ArchiveSource,
        archive: Arc<Archive>,
        base: String,
        target: ArchiveTarget,
        cut: bool,
        remove: Option<ArchiveChange>,
    },
    DiskRename {
        source: DiskSource,
        entry: String,
        destination: PathBuf,
    },
    DiskDelete(DiskSource),
    ArchiveRename {
        archive: Arc<Archive>,
        change: Option<ArchiveChange>,
        base: String,
        from: String,
        to: String,
    },
    ArchiveDelete {
        archive: Arc<Archive>,
        change: ArchiveChange,
        base: String,
    },
}

#[derive(Clone, Debug)]
struct ArchiveTargetEntry {
    desired: Desired,
    conflict: bool,
    mismatch: bool,
}

struct ArchiveTarget {
    entries: Vec<ArchiveTargetEntry>,
}

impl ArchiveTarget {
    fn build(archive: &Arc<Archive>, base: &str, desired: &[Desired], c: &Control) -> Result<Self> {
        archive.writable(c)?;
        let index = archive_index(archive, c)?;
        if !base.is_empty()
            && !index
                .get(&key(base))
                .is_some_and(|(name, dir)| *dir && name == base)
        {
            return Err(Error::msg(Code::MissingEntry, "extract.base").at(base));
        }
        let mut entries = Vec::with_capacity(desired.len());
        for node in desired {
            c.check()?;
            let full = full_archive_path(base, &node.rel);
            let existing = index.get(&key(&full));
            let mismatch = existing.is_some_and(|(name, dir)| name != &full || *dir != node.dir);
            let conflict = existing.is_some() && (!node.dir || mismatch);
            entries.push(ArchiveTargetEntry {
                desired: node.clone(),
                conflict,
                mismatch,
            });
        }
        Ok(Self { entries })
    }

    fn conflicts(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| entry.conflict)
            .map(|entry| entry.desired.rel.clone())
            .collect()
    }

    fn has_mismatch(&self) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| entry.mismatch)
            .map(|entry| entry.desired.rel.as_str())
    }
}

struct ArchiveSource {
    archive: Arc<Archive>,
    base: String,
    selection: Selection,
    mapped: Vec<Mapping>,
    desired: Vec<Desired>,
    total: u64,
}

impl ArchiveSource {
    fn snapshot(
        archive: &Arc<Archive>,
        base: &str,
        entries: &[String],
        c: &Control,
    ) -> Result<Self> {
        let base = relative_base(base)?;
        let entries = normalized_entries(entries, c)?;
        let selection = Selection {
            base: base.clone(),
            entries: entries.clone(),
        };
        c.begin("stage.mapping", None)?;
        archive.check_source_with(c)?;
        let mapped = extract::map_with_control(archive, &selection, Some(c))?;
        let mut actual = Vec::with_capacity(mapped.len());
        let mut total = 0u64;
        for mapping in &mapped {
            c.check()?;
            let entry = archive
                .entries
                .get(mapping.index as usize)
                .ok_or_else(|| Error::msg(Code::Changed, "update.changed").at(&archive.path))?;
            if entry.link {
                return Err(Error::msg(Code::UnsafePath, "extract.link").at(&entry.path));
            }
            if archive.header_encrypted || entry.encrypted {
                return Err(
                    Error::msg(Code::PasswordRequired, "extract.password").at(&archive.path)
                );
            }
            if !entry.dir() {
                let size = entry
                    .size
                    .ok_or_else(|| Error::msg(Code::Limit, "extract.unknown").at(&entry.path))?;
                total = total
                    .checked_add(size)
                    .ok_or_else(|| Error::msg(Code::Limit, "extract.limit").at(&archive.path))?;
            }
            actual.push(Desired {
                rel: mapping.output.clone(),
                dir: entry.dir(),
                explicit: true,
                index: Some(mapping.index),
            });
        }
        archive.check_source_with(c)?;
        Ok(Self {
            archive: archive.clone(),
            base,
            selection,
            mapped,
            desired: desired_tree(actual)?,
            total,
        })
    }

    fn overlays_archive(&self, target: &DiskTarget) -> Option<String> {
        target.entries.iter().find_map(|entry| {
            let prior = entry.prior.as_ref()?;
            self.archive
                .stamps
                .iter()
                .any(|stamp| stamp.id == prior.id)
                .then(|| target.base.join(&entry.desired.rel).display().to_string())
        })
    }

    fn prepare(
        &self,
        stage: &Stage,
        c: &Control,
    ) -> Result<(BTreeMap<String, Prepared>, BTreeMap<u32, PathBuf>)> {
        let ids = self
            .mapped
            .iter()
            .filter_map(|mapping| {
                let entry = &self.archive.entries[mapping.index as usize];
                (!entry.dir()).then_some(mapping.index)
            })
            .collect::<Vec<_>>();
        extract::unpack(&self.archive, &ids, stage, None, c)?;
        self.archive.check_source_with(c)?;
        c.begin("stage.verify", Some(ids.len() as u64))?;
        let mut prepared = BTreeMap::new();
        let mut files = BTreeMap::new();
        let file_outputs = self
            .mapped
            .iter()
            .filter_map(|mapping| {
                (!self.archive.entries[mapping.index as usize].dir())
                    .then_some((mapping.index, mapping.output.clone()))
            })
            .collect::<Vec<_>>();
        for (position, (index, output)) in file_outputs.into_iter().enumerate() {
            c.check()?;
            let file = stage.path().join(index.to_string());
            let staged_file = stage.open_owned(&file, false)?;
            let digest = extract::hash_open(&staged_file, c)?;
            let staged = stamp(&file)?;
            prepared.insert(
                output.clone(),
                Prepared {
                    file: file.clone(),
                    stamp: staged,
                    digest,
                },
            );
            files.insert(index, file);
            c.update(|progress| {
                progress.done = (position + 1) as u64;
                progress.items = (position + 1) as u64;
            })?;
        }
        self.archive.check_source_with(c)?;
        Ok((prepared, files))
    }
}

fn archive_index(archive: &Archive, c: &Control) -> Result<BTreeMap<String, (String, bool)>> {
    let mut names = BTreeMap::new();
    for entry in &archive.entries {
        c.check()?;
        let mut path = entry.path.as_str();
        let mut exact = true;
        loop {
            let dir = !exact || entry.dir();
            let k = key(path);
            if let Some((name, known_dir)) = names.get(&k) {
                if name != path || *known_dir != dir {
                    return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(path));
                }
            } else {
                names.insert(k, (path.to_owned(), dir));
            }
            let Some((parent, _)) = path.rsplit_once('/') else {
                break;
            };
            path = parent;
            exact = false;
        }
    }
    Ok(names)
}

// Both views must refer to the same unmodified outermost archive. A
// different spelling of the same underlying file is not a second target.
fn shared_route(left: &Archive, right: &Archive, c: &Control) -> Result<bool> {
    left.check_source_with(c)?;
    right.check_source_with(c)?;
    if left.path != right.path {
        if left
            .stamps
            .first()
            .zip(right.stamps.first())
            .is_some_and(|(a, b)| a.id != 0 && a.id == b.id)
        {
            return Err(Error::msg(Code::UnsafePath, "extract.self").at(&right.path));
        }
        return Ok(false);
    }
    if left.stamps != right.stamps {
        return Err(Error::msg(Code::Changed, "model.changed").at(&right.path));
    }
    if left.chain.len() != right.chain.len() || !chain_starts_with(&left.chain, &right.chain) {
        return Ok(false);
    }
    // When writing back into the *same* layer, a destination in the other
    // view could resolve to the selected source under a different spelling.
    // Identical mappings (including aliases) are unambiguous.
    if left.zip_encoding() != right.zip_encoding() {
        if left.entries.len() != right.entries.len() {
            return Err(Error::msg(Code::Changed, "model.changed").at(&right.path));
        }
        for (a, b) in left.entries.iter().zip(&right.entries) {
            c.check()?;
            if a.index != b.index || a.path != b.path {
                return Err(Error::msg(Code::Conflict, "manage.shared_decoder").at(&right.path));
            }
        }
    }
    Ok(true)
}

fn check_conflicts(
    target: &DiskTarget,
    conflicts: &[String],
    mismatch: Option<&str>,
    overwrite: bool,
) -> Result<()> {
    if let Some(path) = mismatch {
        return Err(Error::conflict(target.base.join(path)));
    }
    if !overwrite && !conflicts.is_empty() {
        return Err(Error::conflict(target.base.join(&conflicts[0])));
    }
    Ok(())
}

fn check_archive_conflicts(
    archive: &Archive,
    conflicts: &[String],
    mismatch: Option<&str>,
    base: &str,
    overwrite: bool,
) -> Result<()> {
    if let Some(path) = mismatch {
        return Err(Error::conflict(full_archive_path(base, path)).at(&archive.path));
    }
    if !overwrite && !conflicts.is_empty() {
        return Err(Error::conflict(full_archive_path(base, &conflicts[0])).at(&archive.path));
    }
    Ok(())
}

fn update_conflicts(update: &UpdatePlan, base: &str) -> Result<BTreeSet<String>> {
    let mut conflicts = BTreeSet::new();
    for target in update.targets() {
        if target.replace_index.is_none() {
            continue;
        }
        let rel = strip_archive_base(&target.path, base)
            .ok_or_else(|| Error::msg(Code::Internal, "update.changed"))?;
        conflicts.insert(rel.to_owned());
    }
    Ok(conflicts)
}

fn verify_update_conflicts(update: &UpdatePlan, base: &str, expected: &[String]) -> Result<()> {
    let actual = update_conflicts(update, base)?;
    let expected = expected
        .iter()
        .map(|path| key(path))
        .collect::<BTreeSet<_>>();
    let actual = actual
        .into_iter()
        .map(|path| key(&path))
        .collect::<BTreeSet<_>>();
    if actual != expected {
        return Err(Error::msg(Code::Conflict, "error.overwrite"));
    }
    Ok(())
}

fn failed_sources(source: &DiskSource) -> Vec<String> {
    source.items.iter().map(|item| item.rel.clone()).collect()
}

fn failed_archive_sources(source: &ArchiveSource) -> Vec<String> {
    source
        .desired
        .iter()
        .filter(|node| node.explicit)
        .map(|node| node.rel.clone())
        .collect()
}

fn normalize_report(report: &mut Report, base: &str) {
    let relative = |path: &mut String| {
        if let Some(stripped) = strip_archive_base(path, base) {
            *path = stripped.to_owned();
        }
    };
    for path in &mut report.completed {
        relative(path);
    }
    for path in &mut report.created_parents {
        relative(path);
    }
    for path in &mut report.skipped {
        relative(path);
    }
    for path in &mut report.failed {
        relative(path);
    }
    for (from, to) in &mut report.renamed {
        relative(from);
        relative(to);
    }
}

fn normalize_partial_paths(mut error: Error, base: &str) -> Error {
    if let Some(partial) = error.partial.as_deref_mut() {
        normalize_report(partial, base);
    }
    error
}

/// A failed source removal (including an unconfirmed post-swap rewrite) must
/// never be reported as completed on the source side. Destination progress
/// stays in the caller's report and every source item is listed as failed.
fn archive_cut_failure(error: Error, base: &str, failed: Vec<String>) -> Error {
    let mut error = normalize_partial_paths(error, base);
    if let Some(partial) = error.partial.as_deref_mut() {
        partial.completed.clear();
        partial.created_parents.clear();
        partial.skipped.clear();
        partial.renamed.clear();
        partial.failed = failed;
    }
    error
}

fn chain_starts_with(long: &[Member], short: &[Member]) -> bool {
    long.len() >= short.len()
        && long
            .iter()
            .zip(short)
            .all(|(left, right)| left.index == right.index)
}

fn carrier_in<'a>(ancestor: &'a Archive, descendant: &Archive) -> Result<&'a str> {
    let member = &descendant.chain[ancestor.chain.len()];
    ancestor
        .entries
        .get(member.index as usize)
        .filter(|entry| entry.index == member.index)
        .map(|entry| entry.path.as_str())
        .ok_or_else(|| Error::msg(Code::Changed, "model.changed").at(&ancestor.path))
}

fn same_desired(left: &[Desired], right: &[Desired]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a.rel == b.rel && a.dir == b.dir && a.explicit == b.explicit)
}

/// Verify that the source route still contains exactly the delivered bytes,
/// then remove the source selection from the refreshed archive.
fn cut_from_refreshed(
    source: &ArchiveSource,
    publication: &ArchivePublication,
    prepared: &BTreeMap<String, Prepared>,
    c: &Control,
) -> Result<Report> {
    c.after_publication()?;
    // UpdatePlan checked every added body and each enclosing layer before
    // issuing this proof. Bind the second transaction to those precise bytes.
    let fresh = publication.reopen(&source.archive, c)?;
    let fresh_source = ArchiveSource::snapshot(&fresh, &source.base, &source.selection.entries, c)?;
    if !same_desired(&source.desired, &fresh_source.desired) {
        return Err(Error::msg(Code::Changed, "create.changed").at(&fresh.path));
    }
    let dir = fresh
        .path
        .parent()
        .ok_or_else(|| Error::option("modify.source"))?;
    Stage::scratch(dir, |stage| {
        let (current, _) = fresh_source.prepare(stage, c)?;
        if current.len() != prepared.len()
            || prepared.iter().any(|(rel, original)| {
                current
                    .get(rel)
                    .is_none_or(|fresh| fresh.digest != original.digest)
            })
        {
            return Err(Error::msg(Code::Changed, "create.changed").at(&fresh.path));
        }
        Ok(())
    })?;
    c.begin(
        "stage.recheck",
        Some(fresh_source.selection.entries.len() as u64),
    )?;
    c.update(|progress| {
        progress.item = fresh_source
            .selection
            .entries
            .first()
            .cloned()
            .unwrap_or_default();
    })?;
    let change = ArchiveChange::remove(&fresh_source.archive, &fresh_source.selection, c)?;
    publication.check_removal(&change)?;
    change
        .commit(&fresh_source.archive, c)
        .map_err(|error| archive_cut_failure(error, &source.base, failed_archive_sources(source)))
}

// Only a verified destination can authorize a source deletion or this message.
// A publication error may itself carry partial output from the target instead.
fn delivered_error(mut cause: Error) -> Error {
    let path = cause.path.take();
    let partial = cause.partial.take();
    let mut error = Error::msg(cause.code, "manage.move_partial").caused_by(cause);
    error.path = path;
    error.partial = partial;
    error
}

fn source_partial(mut error: Error, mut report: Report, failed: Vec<String>) -> Error {
    if report.has_output() {
        error = delivered_error(error);
    }
    if let Some(mut inner) = error.partial.take() {
        report.publications.append(&mut inner.publications);
        report.warnings += inner.warnings;
        report.completed.append(&mut inner.completed);
        report.created_parents.append(&mut inner.created_parents);
        report.skipped.append(&mut inner.skipped);
        report.renamed.append(&mut inner.renamed);
        if inner.failed.is_empty() {
            inner.failed = failed;
        }
        report.failed.append(&mut inner.failed);
    } else {
        report.failed = failed;
    }
    attach_partial(error, report)
}

fn finish_cut_disk(
    source: &DiskSource,
    report: &mut Report,
    c: &Control,
    enabled: bool,
    check_target: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if !enabled {
        return Ok(());
    }
    // The destination commit may have deferred a cancellation. It must
    // revoke deletion before we even start validating the second commit.
    let partial = |error| source_partial(error, std::mem::take(report), failed_sources(source));
    let _reservation = (|| {
        c.after_publication()?;
        #[cfg(any(windows, target_os = "linux"))]
        let reservation = crate::queue::reserve(&source.base, c)?;
        #[cfg(not(any(windows, target_os = "linux")))]
        let reservation = ();
        c.begin("stage.recheck", Some(source.roots.len() as u64))?;
        c.update(|progress| {
            progress.item = source.roots.first().map_or("", |v| v.0.as_str()).into();
        })?;
        source.verify(c)?;
        check_target()?;
        c.commit()?;
        Ok(reservation)
    })()
    .map_err(partial)?;
    source.remove_selected(c, report, false).map_err(|error| {
        report.renamed.clear();
        attach_partial(delivered_error(error), std::mem::take(report))
    })
}

fn finish_cut_archive(
    source: &ArchiveSource,
    change: &ArchiveChange,
    report: &mut Report,
    c: &Control,
    check_target: impl Fn() -> Result<()>,
) -> Result<()> {
    let verify = || {
        c.after_publication()?;
        c.begin("stage.recheck", Some(source.selection.entries.len() as u64))?;
        c.update(|progress| {
            progress.item = source
                .selection
                .entries
                .first()
                .cloned()
                .unwrap_or_default();
        })?;
        source.archive.check_source_with(c)
    };
    if let Err(error) = verify() {
        return Err(source_partial(
            error,
            std::mem::take(report),
            failed_archive_sources(source),
        ));
    }
    match change.commit_checked(&source.archive, c, check_target) {
        Ok(removed) => {
            report.publications.extend(removed.publications);
            Ok(())
        }
        Err(error) => Err(source_partial(
            archive_cut_failure(error, &source.base, failed_archive_sources(source)),
            std::mem::take(report),
            failed_archive_sources(source),
        )),
    }
}

impl Plan {
    pub fn transfer(
        source: Location,
        entries: Vec<String>,
        dest: Location,
        cut: bool,
        c: &Control,
    ) -> Result<Self> {
        c.check()?;
        match (source, dest) {
            (Location::Disk(source_path), Location::Disk(dest_path)) => {
                let source = DiskSource::snapshot(&source_path, &entries, c)?;
                let (dest_path, _) = disk_directory(&dest_path)?;
                source.ensure_destination_outside(&dest_path)?;
                let desired = source
                    .items
                    .iter()
                    .map(|item| Desired {
                        rel: item.rel.clone(),
                        dir: item.dir,
                        explicit: true,
                        index: None,
                    })
                    .collect::<Vec<_>>();
                let desired = desired_tree(desired)?;
                let target = DiskTarget::build(&dest_path, &desired, c)?;
                if let Some(path) = target.overlaps_source(&source) {
                    return Err(Error::msg(Code::UnsafePath, "create.inside").at(path));
                }
                check_space(&target.base, source.total.saturating_add(65_536))
                    .map_err(|error| error.space_at(&target.base))?;
                let conflicts = target.conflicts();
                let mismatch = target.has_mismatch().map(str::to_owned);
                let paths = desired
                    .iter()
                    .filter(|node| node.explicit)
                    .map(|node| node.rel.clone())
                    .collect();
                Ok(Self {
                    kind: PlanKind::DiskTransfer {
                        source,
                        target,
                        cut,
                    },
                    paths,
                    conflicts,
                    mismatch,
                })
            }
            (Location::Disk(source_path), Location::Archive(archive, base)) => {
                let source = DiskSource::snapshot(&source_path, &entries, c)?;
                source.ensure_destination_outside(&archive.path)?;
                let base = relative_base(&base)?;
                let desired = desired_tree(
                    source
                        .items
                        .iter()
                        .map(|item| Desired {
                            rel: item.rel.clone(),
                            dir: item.dir,
                            explicit: true,
                            index: None,
                        })
                        .collect(),
                )?;
                let target = ArchiveTarget::build(&archive, &base, &desired, c)?;
                let conflicts = target.conflicts();
                let mismatch = target.has_mismatch().map(str::to_owned);
                let paths = desired
                    .iter()
                    .filter(|node| node.explicit)
                    .map(|node| node.rel.clone())
                    .collect();
                Ok(Self {
                    kind: PlanKind::DiskToArchive {
                        source,
                        archive,
                        base,
                        target,
                        cut,
                    },
                    paths,
                    conflicts,
                    mismatch,
                })
            }
            (Location::Archive(archive, base), Location::Disk(dest_path)) => {
                let source = ArchiveSource::snapshot(&archive, &base, &entries, c)?;
                let (dest_path, _) = disk_directory(&dest_path)?;
                let target = DiskTarget::build(&dest_path, &source.desired, c)?;
                if let Some(path) = source.overlays_archive(&target) {
                    return Err(Error::msg(Code::UnsafePath, "extract.self").at(path));
                }
                check_space(&target.base, source.total.saturating_add(65_536))
                    .map_err(|error| error.space_at(&target.base))?;
                let remove = if cut {
                    Some(ArchiveChange::remove(
                        &source.archive,
                        &source.selection,
                        c,
                    )?)
                } else {
                    None
                };
                let conflicts = target.conflicts();
                let mismatch = target.has_mismatch().map(str::to_owned);
                let paths = source
                    .desired
                    .iter()
                    .filter(|node| node.explicit)
                    .map(|node| node.rel.clone())
                    .collect();
                Ok(Self {
                    kind: PlanKind::ArchiveToDisk {
                        source,
                        target,
                        cut,
                        remove,
                    },
                    paths,
                    conflicts,
                    mismatch,
                })
            }
            (
                Location::Archive(source_archive, source_base),
                Location::Archive(dest_archive, dest_base),
            ) => {
                let source = ArchiveSource::snapshot(&source_archive, &source_base, &entries, c)?;
                let base = relative_base(&dest_base)?;
                let same = shared_route(&source.archive, &dest_archive, c)?;
                let same_outer = source.archive.path == dest_archive.path;
                if same {
                    for entry in &source.selection.entries {
                        let from = full_archive_path(&source.base, entry);
                        let to = full_archive_path(&base, entry);
                        let directory = source
                            .desired
                            .iter()
                            .find(|node| node.rel == entry.as_str())
                            .is_some_and(|node| node.dir);
                        if key(&to) == key(&from) || directory && is_below(&key(&to), &key(&from)) {
                            return Err(Error::msg(Code::UnsafePath, "extract.self").at(to));
                        }
                    }
                } else if same_outer {
                    // Different nested routes in the same outer archive can
                    // rewrite each other through their shared outer layers.
                    // Never move a carrier archive (or a directory containing
                    // it) into or across itself.
                    if chain_starts_with(&dest_archive.chain, &source.archive.chain) {
                        let carrier = carrier_in(&source.archive, &dest_archive)?;
                        for entry in &source.selection.entries {
                            let from = full_archive_path(&source.base, entry);
                            let from_key = key(&from);
                            if from_key == key(carrier) || is_below(&key(carrier), &from_key) {
                                return Err(Error::msg(Code::UnsafePath, "extract.self").at(from));
                            }
                        }
                    } else if chain_starts_with(&source.archive.chain, &dest_archive.chain) {
                        let carrier = carrier_in(&dest_archive, &source.archive)?;
                        let carrier_key = key(carrier);
                        for node in &source.desired {
                            let to = full_archive_path(&base, &node.rel);
                            if key(&to) == carrier_key {
                                return Err(Error::msg(Code::UnsafePath, "extract.self").at(to));
                            }
                        }
                    }
                }
                let target = ArchiveTarget::build(&dest_archive, &base, &source.desired, c)?;
                let remove = if cut && !same && !same_outer {
                    Some(ArchiveChange::remove(
                        &source.archive,
                        &source.selection,
                        c,
                    )?)
                } else {
                    None
                };
                let conflicts = target.conflicts();
                let mismatch = target.has_mismatch().map(str::to_owned);
                let paths = source
                    .desired
                    .iter()
                    .filter(|node| node.explicit)
                    .map(|node| node.rel.clone())
                    .collect();
                Ok(Self {
                    kind: PlanKind::ArchiveToArchive {
                        source,
                        archive: dest_archive,
                        base,
                        target,
                        cut,
                        remove,
                    },
                    paths,
                    conflicts,
                    mismatch,
                })
            }
        }
    }

    pub fn rename(source: Location, entry: &str, new_name: &str, c: &Control) -> Result<Self> {
        c.check()?;
        let entry = relative_entry(entry)?;
        let new_name = common::new_component(new_name)?;
        let target_rel = join_entry(parent_entry(&entry), &new_name);
        if target_rel == entry {
            return Err(Error::option("create.filename"));
        }
        match source {
            Location::Disk(base) => {
                let snapshot = DiskSource::snapshot(&base, std::slice::from_ref(&entry), c)?;
                let destination = snapshot.base.join(&target_rel);
                let prior = existing(&destination)?
                    .map(|_| stamp(&destination))
                    .transpose()?;
                if prior
                    .as_ref()
                    .is_some_and(|existing| snapshot.contains_id(existing.id))
                {
                    return Err(Error::msg(Code::UnsafePath, "create.inside").at(&destination));
                }
                let conflicts = if prior.is_some() {
                    vec![target_rel.clone()]
                } else {
                    Vec::new()
                };
                Ok(Self {
                    kind: PlanKind::DiskRename {
                        source: snapshot,
                        entry,
                        destination,
                    },
                    paths: vec![target_rel],
                    conflicts,
                    mismatch: None,
                })
            }
            Location::Archive(archive, base) => {
                let base = relative_base(&base)?;
                archive.check_source_with(c)?;
                archive.writable(c)?;
                let index = archive_index(&archive, c)?;
                let from = full_archive_path(&base, &entry);
                if !index.contains_key(&key(&from)) {
                    return Err(Error::msg(Code::MissingEntry, "extract.relative").at(from));
                }
                let to = full_archive_path(&base, &target_rel);
                let conflict = index.contains_key(&key(&to));
                let change = if conflict {
                    None
                } else {
                    Some(ArchiveChange::rename(&archive, &from, &to, c)?)
                };
                Ok(Self {
                    kind: PlanKind::ArchiveRename {
                        archive,
                        change,
                        base,
                        from,
                        to,
                    },
                    paths: vec![target_rel.clone()],
                    conflicts: conflict.then_some(target_rel).into_iter().collect(),
                    mismatch: None,
                })
            }
        }
    }

    pub fn delete(source: Location, entries: Vec<String>, c: &Control) -> Result<Self> {
        c.check()?;
        match source {
            Location::Disk(base) => {
                let snapshot = DiskSource::snapshot(&base, &entries, c)?;
                let paths = snapshot
                    .roots
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect();
                Ok(Self {
                    kind: PlanKind::DiskDelete(snapshot),
                    paths,
                    conflicts: Vec::new(),
                    mismatch: None,
                })
            }
            Location::Archive(archive, base) => {
                let base = relative_base(&base)?;
                let entries = normalized_entries(&entries, c)?;
                let selection = Selection {
                    base: base.clone(),
                    entries: entries.clone(),
                };
                archive.check_source_with(c)?;
                let change = ArchiveChange::remove(&archive, &selection, c)?;
                Ok(Self {
                    kind: PlanKind::ArchiveDelete {
                        archive,
                        change,
                        base,
                    },
                    paths: entries,
                    conflicts: Vec::new(),
                    mismatch: None,
                })
            }
        }
    }

    pub(crate) fn delete_disk_checked(
        base: PathBuf,
        entries: Vec<String>,
        expected: &[(PathBuf, Stamp)],
        c: &Control,
    ) -> Result<Self> {
        c.check()?;
        let snapshot = DiskSource::snapshot(&base, &entries, c)?;
        let mut expected_by_path = BTreeMap::new();
        for (path, stamp) in expected {
            if expected_by_path.insert(path, stamp).is_some() {
                return Err(Error::msg(Code::Ambiguous, "transfer.overlap").at(path));
            }
        }
        if snapshot.items.len() != expected_by_path.len()
            || snapshot.items.iter().any(|item| {
                expected_by_path
                    .get(&item.path)
                    .is_none_or(|expected| **expected != item.stamp)
            })
        {
            let path = snapshot
                .items
                .iter()
                .find(|item| {
                    expected_by_path
                        .get(&item.path)
                        .is_none_or(|expected| **expected != item.stamp)
                })
                .map_or_else(|| base.clone(), |item| item.path.clone());
            return Err(Error::msg(Code::Changed, "create.changed").at(path));
        }
        let paths = snapshot
            .roots
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        Ok(Self {
            kind: PlanKind::DiskDelete(snapshot),
            paths,
            conflicts: Vec::new(),
            mismatch: None,
        })
    }

    pub(crate) fn verify_disk_delete_snapshot(&self, c: &Control) -> Result<()> {
        match &self.kind {
            PlanKind::DiskDelete(source) => source.verify(c),
            _ => Err(Error::msg(Code::Internal, "modify.changed")),
        }
    }

    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    /// The full impact of a plan, including descendants of a selected deletion.
    /// Preview borrows the validated snapshot instead of expanding the tree again.
    pub fn affected(&self) -> Box<dyn ExactSizeIterator<Item = &str> + '_> {
        match &self.kind {
            PlanKind::DiskDelete(source) => {
                Box::new(source.items.iter().map(|item| item.rel.as_str()))
            }
            PlanKind::ArchiveDelete { change, base, .. } => Box::new(
                change
                    .paths()
                    .iter()
                    .map(|path| strip_archive_base(path, base).unwrap_or(path)),
            ),
            _ => Box::new(self.paths.iter().map(String::as_str)),
        }
    }

    pub fn conflicts(&self) -> &[String] {
        &self.conflicts
    }

    pub(crate) fn commit_disk_delete(
        &self,
        c: &Control,
        verify_output: impl FnOnce() -> Result<()>,
    ) -> Result<Report> {
        let PlanKind::DiskDelete(source) = &self.kind else {
            return Err(Error::msg(Code::Internal, "modify.changed"));
        };
        #[cfg(any(windows, target_os = "linux"))]
        let _reservation = crate::queue::reserve(&source.base, c)?;
        source.verify(c)?;
        verify_output()?;
        c.commit()?;
        let mut report = Report::default();
        if let Err(error) = source.remove_selected(c, &mut report, true) {
            return Err(attach_partial(error, report));
        }
        Ok(report)
    }
    pub fn commit(&self, overwrite: bool, c: &Control) -> Result<Report> {
        c.check()?;
        match &self.kind {
            PlanKind::DiskTransfer {
                source,
                target,
                cut,
            } => {
                check_conflicts(target, &self.conflicts, self.mismatch.as_deref(), overwrite)?;
                #[cfg(any(windows, target_os = "linux"))]
                let reservation = crate::queue::reserve(&target.base, c)?;
                source.verify(c)?;
                target.verify(overwrite, c)?;
                Stage::write(&target.base, |stage| {
                    let prepared = source.prepare(stage, c)?;
                    target.verify(overwrite, c)?;
                    c.commit()?;
                    let mut report = Report::default();
                    let published = match target.publish(stage, &prepared, c, &mut report) {
                        Ok(published) => published,
                        Err(error) => return Err(attach_partial(error, report)),
                    };
                    if let Err(error) =
                        target.verify_published(&published.identities, &prepared, c, &mut report)
                    {
                        if published.displaced {
                            stage.keep_for_recovery();
                        }
                        return Err(attach_partial(error, report));
                    }
                    #[cfg(any(windows, target_os = "linux"))]
                    drop(reservation);
                    finish_cut_disk(source, &mut report, c, *cut, || {
                        target.verify_published(
                            &published.identities,
                            &prepared,
                            c,
                            &mut Report::default(),
                        )
                    })?;
                    Ok(report)
                })
                .map_err(|error| error.space_at(&target.base))
            }
            PlanKind::DiskToArchive {
                source,
                archive,
                base,
                target,
                cut,
            } => {
                check_archive_conflicts(
                    archive,
                    &self.conflicts,
                    self.mismatch.as_deref(),
                    base,
                    overwrite,
                )?;
                source.verify(c)?;
                archive.check_source_with(c)?;
                archive.writable(c)?;
                let labels = source
                    .roots
                    .iter()
                    .map(|(entry, _)| entry.clone())
                    .collect::<Vec<_>>();
                let paths = source
                    .roots
                    .iter()
                    .map(|(_, path)| path.clone())
                    .collect::<Vec<_>>();
                let update = UpdatePlan::append_named(archive, base, &paths, Some(&labels), c)?;
                verify_update_conflicts(&update, base, &target.conflicts())?;
                let (mut report, publication) =
                    match ArchivePublication::publish(&update, archive, overwrite, c) {
                        Ok(report) => report,
                        Err(error) => {
                            let error = normalize_partial_paths(error, base);
                            if *cut && error.partial.is_some() {
                                return Err(source_partial(
                                    error,
                                    Report::default(),
                                    failed_sources(source),
                                ));
                            }
                            return Err(error);
                        }
                    };
                report.completed = self.paths.clone();
                report.created_parents.clear();
                finish_cut_disk(source, &mut report, c, *cut, || publication.verify(c))?;
                Ok(report)
            }
            PlanKind::ArchiveToDisk {
                source,
                target,
                cut,
                remove,
            } => {
                check_conflicts(target, &self.conflicts, self.mismatch.as_deref(), overwrite)?;
                #[cfg(any(windows, target_os = "linux"))]
                let reservation = crate::queue::reserve(&target.base, c)?;
                source.archive.check_source_with(c)?;
                target.verify(overwrite, c)?;
                Stage::write(&target.base, |stage| {
                    let (prepared, _) = source.prepare(stage, c)?;
                    target.verify(overwrite, c)?;
                    c.commit()?;
                    let mut report = Report::default();
                    let published = target
                        .publish(stage, &prepared, c, &mut report)
                        .map_err(|error| attach_partial(error, std::mem::take(&mut report)))?;
                    if let Err(error) =
                        target.verify_published(&published.identities, &prepared, c, &mut report)
                    {
                        if published.displaced {
                            stage.keep_for_recovery();
                        }
                        return Err(attach_partial(error, report));
                    }
                    #[cfg(any(windows, target_os = "linux"))]
                    drop(reservation);
                    if *cut {
                        let change = remove
                            .as_ref()
                            .ok_or_else(|| Error::msg(Code::Internal, "modify.changed"))?;
                        finish_cut_archive(source, change, &mut report, c, || {
                            target.verify_published(
                                &published.identities,
                                &prepared,
                                c,
                                &mut Report::default(),
                            )
                        })?;
                    }
                    Ok(report)
                })
                .map_err(|error| error.space_at(&target.base))
            }
            PlanKind::ArchiveToArchive {
                source,
                archive,
                base,
                target,
                cut,
                remove,
            } => {
                check_archive_conflicts(
                    archive,
                    &self.conflicts,
                    self.mismatch.as_deref(),
                    base,
                    overwrite,
                )?;
                source.archive.check_source_with(c)?;
                archive.check_source_with(c)?;
                archive.writable(c)?;
                let dir = archive
                    .path
                    .parent()
                    .ok_or_else(|| Error::option("modify.source"))?;
                Stage::scratch(dir, |stage| {
                    let (prepared, files) = source.prepare(stage, c)?;
                    let temp = tempfile::Builder::new()
                        .prefix(".taba-manage-")
                        .tempdir_in(dir)
                        .map_err(|error| Error::io(error, dir))?;
                    for node in &source.desired {
                        let output = temp.path().join(&node.rel);
                        if node.dir {
                            fs::create_dir_all(&output)
                                .map_err(|error| Error::io(error, &output))?;
                        } else {
                            let staged = files.get(&node.index.unwrap()).ok_or_else(|| {
                                Error::msg(Code::Internal, "stage.changed").at(&output)
                            })?;
                            let parent = output
                                .parent()
                                .ok_or_else(|| Error::option("paths.parent"))?;
                            fs::create_dir_all(parent).map_err(|error| Error::io(error, parent))?;
                            fs::rename(staged, &output)
                                .map_err(|error| Error::io(error, &output))?;
                        }
                    }
                    let roots = source
                        .selection
                        .entries
                        .iter()
                        .map(|entry| temp.path().join(entry))
                        .collect::<Vec<_>>();
                    source.archive.check_source_with(c)?;
                    archive.check_source_with(c)?;
                    let update = UpdatePlan::append_named(
                        archive,
                        base,
                        &roots,
                        Some(&source.selection.entries),
                        c,
                    )?;
                    verify_update_conflicts(&update, base, &target.conflicts())?;
                    let (mut report, publication) =
                        match ArchivePublication::publish(&update, archive, overwrite, c) {
                            Ok(report) => report,
                            Err(error) => {
                                let error = normalize_partial_paths(error, base);
                                if *cut && error.partial.is_some() {
                                    return Err(source_partial(
                                        error,
                                        Report::default(),
                                        failed_archive_sources(source),
                                    ));
                                }
                                return Err(error);
                            }
                        };
                    report.completed = self.paths.clone();
                    report.created_parents.clear();
                    if *cut && source.archive.path == archive.path {
                        match cut_from_refreshed(source, &publication, &prepared, c) {
                            Ok(removed) => report.publications.extend(removed.publications),
                            Err(error) => {
                                return Err(source_partial(
                                    error,
                                    report,
                                    failed_archive_sources(source),
                                ));
                            }
                        }
                    } else if *cut {
                        let change = remove
                            .as_ref()
                            .ok_or_else(|| Error::msg(Code::Internal, "modify.changed"))?;
                        finish_cut_archive(source, change, &mut report, c, || {
                            publication.verify(c)
                        })?;
                    }
                    Ok(report)
                })
            }
            PlanKind::DiskRename {
                source,
                entry,
                destination,
                ..
            } => {
                if !self.conflicts.is_empty() {
                    return Err(Error::conflict(destination));
                }
                #[cfg(any(windows, target_os = "linux"))]
                let _reservation = crate::queue::reserve(&source.base, c)?;
                if existing(destination)?.is_some() {
                    return Err(Error::conflict(destination));
                }
                disk_rename(source, entry, destination, c)?;
                Ok(Report {
                    completed: vec![self.paths[0].clone()],
                    renamed: vec![(entry.clone(), self.paths[0].clone())],
                    ..Default::default()
                })
            }
            PlanKind::DiskDelete(_) => self.commit_disk_delete(c, || Ok(())),
            PlanKind::ArchiveRename {
                archive,
                change,
                base,
                from,
                to,
            } => {
                if !self.conflicts.is_empty() {
                    return Err(Error::conflict(to).at(&archive.path));
                }
                archive.check_source_with(c)?;
                let change = change
                    .as_ref()
                    .ok_or_else(|| Error::msg(Code::Internal, "modify.changed"))?;
                let mut report = change.commit(archive, c).map_err(|error| {
                    let error = normalize_partial_paths(error, base);
                    if error.path.is_none() {
                        error.at(from)
                    } else {
                        error
                    }
                })?;
                normalize_report(&mut report, base);
                Ok(report)
            }
            PlanKind::ArchiveDelete {
                archive,
                change,
                base,
            } => {
                archive.check_source_with(c)?;
                let mut report = change
                    .commit(archive, c)
                    .map_err(|error| normalize_partial_paths(error, base))?;
                normalize_report(&mut report, base);
                Ok(report)
            }
        }
    }
}

fn disk_directory(path: &Path) -> Result<(PathBuf, Stamp)> {
    let path = disk_path(path)?;
    let metadata =
        existing(&path)?.ok_or_else(|| Error::msg(Code::NotFound, "paths.folder").at(&path))?;
    if !metadata.is_dir() {
        return Err(Error::conflict(&path));
    }
    let _guard = DirGuard::take(&path, false)?;
    let current = stamp(&path)?;
    Ok((path, current))
}

#[test]
fn cancellation_during_destination_publication_revokes_source_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("source");
    fs::create_dir(&root).unwrap();
    let original = root.join("driver.inf");
    let copy = dir.path().join("driver.inf");
    fs::write(&original, b"[Version]").unwrap();
    let control = Control::default();
    let src = DiskSource::snapshot(&root, &["driver.inf".into()], &control).unwrap();
    control.commit().unwrap();
    fs::copy(&original, &copy).unwrap();
    control.cancel();
    let mut report = Report {
        completed: vec!["driver.inf".into()],
        ..Default::default()
    };
    let result = finish_cut_disk(&src, &mut report, &control, true, || {
        assert_eq!(fs::read(&copy).unwrap(), b"[Version]");
        Ok(())
    });
    assert!(
        original.is_file(),
        "a cancelled second commit removed the original"
    );
    let error = result.unwrap_err();
    assert_eq!(error.code, Code::Cancelled);
    assert_eq!(error.partial.unwrap().completed, ["driver.inf"]);
    assert_eq!(fs::read(copy).unwrap(), fs::read(original).unwrap());
}
