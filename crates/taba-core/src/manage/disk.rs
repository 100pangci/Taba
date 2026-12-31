use super::common::*;
use crate::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug)]
pub(super) struct DiskItem {
    pub(super) rel: String,
    pub(super) path: PathBuf,
    pub(super) dir: bool,
    pub(super) stamp: Stamp,
}

pub(super) struct DiskSource {
    pub(super) base: PathBuf,
    pub(super) base_id: u128,
    base_readonly: bool,
    pub(super) roots: Vec<(String, PathBuf)>,
    pub(super) items: Vec<DiskItem>,
    pub(super) total: u64,
    ranges: BTreeMap<String, std::ops::Range<usize>>,
    identities: BTreeSet<u128>,
}

fn source_changed(path: &Path) -> Error {
    Error::msg(Code::Changed, "create.changed").at(path)
}

/// Resolve a caller-supplied disk path without allowing `..` to make two
/// lexical spellings disagree with the filesystem target.
pub(super) fn disk_path(path: &Path) -> Result<PathBuf> {
    if path
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(Error::msg(Code::UnsafePath, "paths.unsafe").at(path));
    }
    normal(path)
}

fn disk_root(path: &Path) -> Result<(PathBuf, Stamp)> {
    let path = disk_path(path)?;
    let metadata =
        existing(&path)?.ok_or_else(|| Error::msg(Code::NotFound, "paths.folder").at(&path))?;
    if !metadata.is_dir() {
        return Err(Error::conflict(&path));
    }
    let _guard = DirGuard::take(&path, false)?;
    let source = stamp(&path)?;
    Ok((path, source))
}

/// Take the public name out of circulation before unlinking. A replacement
/// save at the original path can never become the object we remove. A read
/// lease blocks in-place writes, including an idle writable descriptor.
#[cfg(target_os = "linux")]
fn retire_linux(stage: &Stage, item: &DiskItem) -> Result<()> {
    let source = &item.path;
    let lease = if item.dir {
        None
    } else {
        Some(
            FileLease::readers_only(source, &item.stamp)
                .map_err(|error| Error::msg(error.code, "manage.in_use").at(source))?,
        )
    };
    let retired = stage.path().join("retired");
    stage.checked_dir()?;
    if !item.dir && stamp(source)? != item.stamp {
        return Err(source_changed(source));
    }
    if let Err(error) = rename_no_replace(source, &retired, item.stamp.id) {
        if retired.try_exists().unwrap_or(true) {
            stage.keep_for_recovery();
        }
        return Err(error);
    }
    let result = (|| {
        stage.checked_dir()?;
        if let Some(lease) = lease {
            let mut version = stamp(&retired)?;
            // rename updates ctime, but must not change the actual body.
            version.changed = item.stamp.changed;
            if version != item.stamp {
                return Err(source_changed(source));
            }
            lease.check()?;
            linux::remove(&retired, item.stamp.id, false)?;
            drop(lease);
        } else {
            linux::remove(&retired, item.stamp.id, true)?;
        }
        Ok(())
    })();
    if result.is_err()
        && (stage.checked_dir().is_err()
            || rename_no_replace(&retired, source, item.stamp.id).is_err())
    {
        // The old name may now belong to someone else. Leave the private copy
        // and Stage's recovery notice intact and report the recovery path.
        stage.keep_for_recovery();
    }
    result
}

impl DiskSource {
    pub(super) fn snapshot(base: &Path, entries: &[String], c: &Control) -> Result<Self> {
        let entries = normalized_entries(entries, c)?;
        let (base, base_stamp) = disk_root(base)?;
        for ancestor in base.ancestors() {
            Stage::reject_source(ancestor)?;
        }
        let paths = entries
            .iter()
            .map(|entry| base.join(entry))
            .collect::<Vec<_>>();
        let files = create::inventory(&paths, Some(&entries), None, c)?;
        let mut items = Vec::with_capacity(files.len());
        let mut total = 0u64;
        for file in files {
            c.check()?;
            let current = stamp(&file.disk)?;
            if current.id != file.source_id
                || current.changed != file.source_change
                || current.modified.unwrap_or(0) != file.mtime
                || (!file.dir && current.size != file.size)
                || (file.dir && file.size != 0)
            {
                return Err(source_changed(&file.disk));
            }
            if !file.dir {
                total = total
                    .checked_add(current.size)
                    .ok_or_else(|| Error::msg(Code::Limit, "transfer.limit").at(&file.disk))?;
            }
            items.push(DiskItem {
                rel: file.path,
                path: file.disk,
                dir: file.dir,
                stamp: current,
            });
        }
        // inventory walks each selected root in depth-first order. Index
        // disjoint ranges once, so deleting many roots stays linear.
        let mut ranges = BTreeMap::new();
        let mut first = 0;
        for name in &entries {
            c.check()?;
            let mut end = first;
            if items.get(first).is_none_or(|item| item.rel != *name) {
                return Err(source_changed(&base));
            }
            end += 1;
            while end < items.len() && is_below(&items[end].rel, name) {
                end += 1;
            }
            ranges.insert(name.clone(), first..end);
            first = end;
        }
        if first != items.len() {
            return Err(source_changed(&base));
        }
        let identities = items.iter().map(|item| item.stamp.id).collect();
        let roots = entries.into_iter().zip(paths).collect::<Vec<_>>();
        let source = Self {
            base,
            base_id: base_stamp.id,
            base_readonly: base_stamp.readonly,
            roots,
            items,
            total,
            ranges,
            identities,
        };
        source.verify(c)?;
        Ok(source)
    }

    pub(super) fn contains_id(&self, identity: u128) -> bool {
        identity != 0 && self.identities.contains(&identity)
    }

    pub(super) fn ensure_destination_outside(&self, destination: &Path) -> Result<()> {
        let destination = disk_path(destination)?;
        let destination_id = stamp(&destination)?.id;
        if self.contains_id(destination_id) {
            return Err(Error::msg(Code::UnsafePath, "create.inside").at(&destination));
        }
        for (entry, root) in &self.roots {
            if self.items[self.ranges[entry].start].dir && path_within(&destination, root) {
                return Err(Error::msg(Code::UnsafePath, "create.inside").at(&destination));
            }
        }
        Ok(())
    }

    pub(super) fn verify(&self, c: &Control) -> Result<()> {
        let _guard = DirGuard::take(&self.base, false)?;
        if stamp(&self.base)?.id != self.base_id {
            return Err(source_changed(&self.base));
        }
        for item in &self.items {
            c.check()?;
            if stamp(&item.path)? != item.stamp {
                return Err(source_changed(&item.path));
            }
        }
        Self::verify_children(&self.items, c)
    }

    fn verify_children(items: &[DiskItem], c: &Control) -> Result<()> {
        let mut children: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for item in items {
            c.check()?;
            if let Some((parent, name)) = item.rel.rsplit_once('/') {
                children.entry(parent).or_default().insert(name);
            }
        }
        for directory in items.iter().filter(|item| item.dir) {
            c.check()?;
            let mut expected = children.remove(directory.rel.as_str()).unwrap_or_default();
            let guard = DirGuard::take(&directory.path, false)?;
            #[cfg(target_os = "linux")]
            let listing = guard.anchor();
            #[cfg(not(target_os = "linux"))]
            let listing = directory.path.clone();
            for entry in fs::read_dir(&listing).map_err(|e| Error::io(e, &directory.path))? {
                let entry = entry.map_err(|e| Error::io(e, &directory.path))?;
                let name = entry.file_name().into_string().map_err(|_| {
                    Error::msg(Code::UnsafePath, "create.unicode").at(&directory.path)
                })?;
                c.check()?;
                if !expected.remove(name.as_str()) {
                    return Err(source_changed(&directory.path));
                }
            }
            if !expected.is_empty() {
                return Err(source_changed(&directory.path));
            }
            // Keep the directory pinned on Windows through the last check.
            drop(guard);
        }
        Ok(())
    }

    pub(super) fn prepare(&self, stage: &Stage, c: &Control) -> Result<BTreeMap<String, Prepared>> {
        c.begin("stage.copy", Some(self.total))?;
        let mut prepared = BTreeMap::new();
        for (index, item) in self.items.iter().filter(|item| !item.dir).enumerate() {
            c.check()?;
            let current = stamp(&item.path)?;
            if current != item.stamp {
                return Err(source_changed(&item.path));
            }
            let destination = stage.path().join(format!("item-{index}"));
            let digest = copy_file(&item.path, &item.stamp, stage, &destination, c)?;
            let staged = stamp(&destination)?;
            prepared.insert(
                item.rel.clone(),
                Prepared {
                    file: destination,
                    stamp: staged,
                    digest,
                },
            );
        }
        self.verify(c)?;
        Ok(prepared)
    }

    pub(super) fn remove_selected(
        &self,
        c: &Control,
        report: &mut Report,
        record_completed: bool,
    ) -> Result<()> {
        // Avoid leaving a selection looking successful if the parent itself
        // became unwritable between delivery and the removal transaction.
        let mut started = false;
        let mut remove = |retire: &dyn Fn(&DiskItem) -> Result<()>| {
            started = true;
            for (position, (entry, _)) in self.roots.iter().enumerate() {
                if let Err(error) = self.delete_root(entry, c, report, record_completed, retire) {
                    for (remaining, _) in &self.roots[position + 1..] {
                        report.failed.extend(
                            self.root_members(remaining)
                                .iter()
                                .map(|item| item.rel.clone()),
                        );
                    }
                    return Err(error);
                }
            }
            Ok(())
        };
        let result = (|| {
            let parent = stamp(&self.base)?;
            if parent.id != self.base_id || parent.readonly != self.base_readonly {
                return Err(source_changed(&self.base));
            }
            #[cfg(target_os = "linux")]
            {
                Stage::scratch(&self.base, |stage| {
                    remove(&|item| retire_linux(stage, item))
                })
            }
            #[cfg(windows)]
            {
                remove(&|item| {
                    let removed = if item.dir {
                        stage::remove_verified(&item.path, item.stamp.id, true)
                    } else {
                        stage::remove_document(&item.path, &item.stamp, false)
                    };
                    if !removed {
                        return Err(Error::msg(Code::Changed, "manage.in_use").at(&item.path));
                    }
                    Ok(())
                })
            }
            #[cfg(not(any(target_os = "linux", windows)))]
            {
                remove(&|item| Err(Error::msg(Code::Unsupported, "paths.platform").at(&item.path)))
            }
        })();
        if !started && result.is_err() {
            report
                .failed
                .extend(self.items.iter().map(|item| item.rel.clone()));
        }
        result
    }

    fn root_members(&self, entry: &str) -> &[DiskItem] {
        &self.items[self.ranges[entry].clone()]
    }

    /// Remove one selected root, recording exactly what was removed and what
    /// remains. Successful member paths go to `completed` only when the caller
    /// has no separate destination-side outcome to report.
    fn delete_root(
        &self,
        entry: &str,
        c: &Control,
        report: &mut Report,
        record_completed: bool,
        retire: &dyn Fn(&DiskItem) -> Result<()>,
    ) -> Result<()> {
        let members = self.root_members(entry);
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        for item in members {
            if item.dir {
                dirs.push(item);
            } else {
                files.push(item);
            }
        }
        dirs.sort_by_key(|item| std::cmp::Reverse(item.rel.bytes().filter(|b| *b == b'/').count()));
        let mut deleted = BTreeSet::new();
        let result = (|| -> Result<()> {
            for item in files {
                c.after_publication()?;
                if stamp(&item.path)? != item.stamp {
                    return Err(source_changed(&item.path));
                }
                c.commit()?;
                retire(item)?;
                deleted.insert(item.rel.clone());
            }
            for item in dirs {
                c.after_publication()?;
                let current = stamp(&item.path)?;
                if current.id != item.stamp.id || !fs::symlink_metadata(&item.path)?.is_dir() {
                    return Err(source_changed(&item.path));
                }
                c.commit()?;
                retire(item)?;
                deleted.insert(item.rel.clone());
            }
            Ok(())
        })();
        if record_completed {
            for item in members {
                if deleted.contains(&item.rel) {
                    report.completed.push(item.rel.clone());
                }
            }
        }
        if let Err(error) = result {
            for item in members {
                if !deleted.contains(&item.rel) {
                    report.failed.push(item.rel.clone());
                }
            }
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn verify_moved(&self, entry: &str, destination: &Path, c: &Control) -> Result<()> {
        let prefix = format!("{entry}/");
        let moved = self
            .items
            .iter()
            .map(|item| {
                let target = if item.rel == entry {
                    destination.to_owned()
                } else {
                    destination.join(item.rel.strip_prefix(&prefix).unwrap())
                };
                DiskItem {
                    rel: item.rel.clone(),
                    path: target,
                    dir: item.dir,
                    stamp: item.stamp.clone(),
                }
            })
            .collect::<Vec<_>>();
        for item in &moved {
            c.check()?;
            let current = stamp(&item.path)?;
            if current.id != item.stamp.id
                || current.size != item.stamp.size
                || (!item.dir && current.modified != item.stamp.modified)
            {
                return Err(source_changed(&item.path));
            }
        }
        Self::verify_children(&moved, c)
    }
}

#[derive(Clone, Debug)]
pub(super) struct DiskTargetEntry {
    pub(super) desired: Desired,
    pub(super) prior: Option<Stamp>,
    pub(super) conflict: bool,
    pub(super) mismatch: bool,
    pub(super) blocked: bool,
}

pub(super) struct DiskTarget {
    pub(super) base: PathBuf,
    pub(super) base_id: u128,
    pub(super) entries: Vec<DiskTargetEntry>,
}

pub(super) struct Published {
    pub(super) identities: BTreeMap<String, u128>,
    pub(super) displaced: bool,
}

impl DiskTarget {
    pub(super) fn build(base: &Path, desired: &[Desired], c: &Control) -> Result<Self> {
        let (base, source) = disk_root(base)?;
        let mut entries = Vec::with_capacity(desired.len());
        let mut blocked = BTreeSet::new();
        for node in desired {
            c.check()?;
            let parent = parent_entry(&node.rel);
            let is_blocked = !parent.is_empty() && blocked.contains(parent);
            if is_blocked {
                blocked.insert(node.rel.clone());
                entries.push(DiskTargetEntry {
                    desired: node.clone(),
                    prior: None,
                    conflict: false,
                    mismatch: false,
                    blocked: true,
                });
                continue;
            }
            let full = base.join(&node.rel);
            let prior = match existing(&full)? {
                Some(metadata) => {
                    let current = stamp(&full)?;
                    let target_dir = metadata.is_dir();
                    let mismatch = target_dir != node.dir;
                    if mismatch && node.dir {
                        blocked.insert(node.rel.clone());
                    }
                    entries.push(DiskTargetEntry {
                        desired: node.clone(),
                        prior: Some(current),
                        conflict: mismatch || !node.dir,
                        mismatch,
                        blocked: false,
                    });
                    continue;
                }
                None => None,
            };
            entries.push(DiskTargetEntry {
                desired: node.clone(),
                prior,
                conflict: false,
                mismatch: false,
                blocked: false,
            });
        }
        Ok(Self {
            base,
            base_id: source.id,
            entries,
        })
    }

    pub(super) fn conflicts(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| entry.conflict)
            .map(|entry| entry.desired.rel.clone())
            .collect()
    }

    pub(super) fn has_mismatch(&self) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| entry.mismatch)
            .map(|entry| entry.desired.rel.as_str())
    }

    pub(super) fn overlaps_source(&self, source: &DiskSource) -> Option<String> {
        self.entries.iter().find_map(|entry| {
            let prior = entry.prior.as_ref()?;
            source
                .contains_id(prior.id)
                .then(|| self.base.join(&entry.desired.rel).display().to_string())
        })
    }

    pub(super) fn verify(&self, overwrite: bool, c: &Control) -> Result<()> {
        let _guard = DirGuard::take(&self.base, false)?;
        if stamp(&self.base)?.id != self.base_id {
            return Err(Error::msg(Code::Changed, "update.changed").at(&self.base));
        }
        for entry in &self.entries {
            c.check()?;
            if entry.blocked {
                continue;
            }
            let full = self.base.join(&entry.desired.rel);
            let current = existing(&full)?.map(|_| stamp(&full)).transpose()?;
            if current != entry.prior {
                return Err(Error::conflict(&full));
            }
            if entry.conflict {
                if !overwrite || entry.mismatch {
                    return Err(Error::conflict(&full));
                }
                if entry.prior.as_ref().is_some_and(|prior| prior.readonly) {
                    return Err(Error::msg(Code::ReadOnly, "extract.readonly").at(&full));
                }
            }
        }
        Ok(())
    }

    pub(super) fn publish(
        &self,
        stage: &Stage,
        prepared: &BTreeMap<String, Prepared>,
        c: &Control,
        report: &mut Report,
    ) -> Result<Published> {
        let mut identities = BTreeMap::new();
        let mut saved_index = 0usize;
        let mut displaced = false;
        for (position, entry) in self.entries.iter().enumerate() {
            let mut publish = || {
                c.after_publication()?;
                c.commit()?;
                self.publish_entry(entry, stage, prepared, &mut saved_index, &mut displaced, c)
            };
            match publish() {
                Ok(identity) => {
                    identities.insert(entry.desired.rel.clone(), identity);
                    if entry.desired.explicit {
                        report.completed.push(entry.desired.rel.clone());
                    } else if entry.prior.is_none() {
                        report.created_parents.push(entry.desired.rel.clone());
                    }
                }
                Err(error) => {
                    if displaced {
                        // Later entries may fail after an earlier overwrite.
                        // Keep displaced originals available for recovery.
                        stage.keep_for_recovery();
                    }
                    if error.code != Code::Cancelled {
                        for pending in &self.entries[position..] {
                            if pending.desired.explicit {
                                report.failed.push(pending.desired.rel.clone());
                            }
                        }
                    }
                    return Err(error);
                }
            }
        }
        Ok(Published {
            identities,
            displaced,
        })
    }

    fn publish_entry(
        &self,
        entry: &DiskTargetEntry,
        stage: &Stage,
        prepared: &BTreeMap<String, Prepared>,
        saved_index: &mut usize,
        displaced: &mut bool,
        c: &Control,
    ) -> Result<u128> {
        c.check()?;
        if entry.blocked {
            return Err(Error::conflict(self.base.join(&entry.desired.rel)));
        }
        let full = self.base.join(&entry.desired.rel);
        if entry.desired.dir {
            return if let Some(prior) = &entry.prior {
                let _guard = DirGuard::take(&full, false)?;
                if stamp(&full)? != *prior {
                    return Err(Error::conflict(&full));
                }
                Ok(prior.id)
            } else {
                let guard = DirGuard::take(&full, true)?;
                if !guard.created_leaf {
                    return Err(Error::conflict(&full));
                }
                Ok(stamp(&full)?.id)
            };
        }

        let file = prepared
            .get(&entry.desired.rel)
            .ok_or_else(|| Error::msg(Code::Internal, "stage.changed").at(&full))?;
        let parent = full.parent().ok_or_else(|| Error::option("paths.parent"))?;
        let _parent = DirGuard::take(parent, false)?;
        if let Some(prior) = &entry.prior {
            let digest = source_digest(&full, prior, c)?;
            let saved = stage.path().join(format!("saved-{}", *saved_index));
            *saved_index += 1;
            stage.swap(&file.file, &full, prior, &saved, Prior::File(digest))?;
            *displaced = true;
        } else {
            stage.publish_to(&file.file, &full, Some(&_parent))?;
        }
        let current = stamp(&full)?;
        if current.id != file.stamp.id || current.size != file.stamp.size {
            return Err(Error::msg(Code::Changed, "paths.delivery").at(&full));
        }
        Ok(current.id)
    }

    fn mark_failed(report: &mut Report, rel: &str) {
        report.completed.retain(|path| path != rel);
        report.created_parents.retain(|path| path != rel);
        if !report.failed.iter().any(|path| path == rel) {
            report.failed.push(rel.to_owned());
        }
    }

    fn fail_all(&self, report: &mut Report) {
        report.completed.clear();
        report.created_parents.clear();
        for entry in &self.entries {
            if entry.desired.explicit {
                Self::mark_failed(report, &entry.desired.rel);
            }
        }
    }

    pub(super) fn verify_published(
        &self,
        identities: &BTreeMap<String, u128>,
        prepared: &BTreeMap<String, Prepared>,
        c: &Control,
        report: &mut Report,
    ) -> Result<()> {
        let _guard = match DirGuard::take(&self.base, false) {
            Ok(guard) => guard,
            Err(error) => {
                self.fail_all(report);
                return Err(error);
            }
        };
        match stamp(&self.base) {
            Ok(current) if current.id == self.base_id => {}
            Ok(_) => {
                self.fail_all(report);
                return Err(Error::msg(Code::Changed, "paths.delivery").at(&self.base));
            }
            Err(error) => {
                self.fail_all(report);
                return Err(error);
            }
        }
        let mut first_error = None;
        for (position, entry) in self.entries.iter().enumerate() {
            if let Err(error) = c.check() {
                for pending in &self.entries[position..] {
                    if pending.desired.explicit {
                        Self::mark_failed(report, &pending.desired.rel);
                    }
                }
                return Err(error);
            }
            if entry.blocked {
                continue;
            }
            let full = self.base.join(&entry.desired.rel);
            let checked = (|| -> Result<()> {
                let metadata = existing(&full)?
                    .ok_or_else(|| Error::msg(Code::Changed, "paths.delivery").at(&full))?;
                if metadata.is_dir() != entry.desired.dir {
                    return Err(Error::msg(Code::Changed, "paths.delivery").at(&full));
                }
                let current = stamp(&full)?;
                if identities.get(&entry.desired.rel) != Some(&current.id) {
                    return Err(Error::msg(Code::Changed, "paths.delivery").at(&full));
                }
                if !entry.desired.dir {
                    let file = prepared
                        .get(&entry.desired.rel)
                        .ok_or_else(|| Error::msg(Code::Internal, "stage.changed").at(&full))?;
                    if source_digest(&full, &current, c)? != file.digest {
                        return Err(Error::msg(Code::Changed, "paths.delivery").at(&full));
                    }
                }
                Ok(())
            })();
            if let Err(error) = checked {
                if error.code == Code::Cancelled {
                    for pending in &self.entries[position..] {
                        if pending.desired.explicit {
                            Self::mark_failed(report, &pending.desired.rel);
                        }
                    }
                    return Err(error);
                }
                if entry.desired.explicit {
                    Self::mark_failed(report, &entry.desired.rel);
                } else {
                    report
                        .created_parents
                        .retain(|path| path != &entry.desired.rel);
                }
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

pub(super) fn disk_rename(
    source: &DiskSource,
    entry: &str,
    destination: &Path,
    c: &Control,
) -> Result<()> {
    source.verify(c)?;
    let origin = source
        .roots
        .iter()
        .find(|(rel, _)| rel == entry)
        .map(|(_, path)| path)
        .ok_or_else(|| Error::option("create.source"))?;
    let _base = DirGuard::take(&source.base, false)?;
    if stamp(&source.base)?.id != source.base_id {
        return Err(Error::msg(Code::Changed, "update.changed").at(&source.base));
    }
    if existing(destination)?.is_some() {
        return Err(Error::conflict(destination));
    }
    c.commit()?;
    let original = &source.items[source.ranges[entry].start];
    rename_no_replace(origin, destination, original.stamp.id)?;
    source
        .verify_moved(entry, destination, c)
        .map_err(|mut error| {
            // The rename has already returned success. Never retry it blindly
            // or undo a later external change to a descendant.
            let target = destination
                .strip_prefix(&source.base)
                .unwrap_or(destination)
                .to_string_lossy()
                .replace('\\', "/");
            error.partial = Some(Box::new(Report {
                renamed: vec![(entry.into(), target.clone())],
                completed: vec![target],
                ..Default::default()
            }));
            error
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn late_child_refuses_directory_retirement_and_restores_its_original_name() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("selected");
        fs::create_dir(&path).unwrap();
        let item = DiskItem {
            rel: "selected".into(),
            stamp: stamp(&path).unwrap(),
            path: path.clone(),
            dir: true,
        };
        fs::write(path.join("new"), b"late").unwrap();
        Stage::scratch(root.path(), |stage| retire_linux(stage, &item)).unwrap_err();
        assert_eq!(stamp(&path).unwrap().id, item.stamp.id);
        assert_eq!(fs::read(path.join("new")).unwrap(), b"late");
        assert!(stage_directories(root.path()).is_empty());
    }

    #[test]
    fn rename_checks_the_preview_identity_before_moving_a_replacement() {
        let root = tempfile::tempdir().unwrap();
        let from = root.path().join("from");
        let to = root.path().join("to");
        fs::write(&from, b"old").unwrap();
        let id = stamp(&from).unwrap().id;
        fs::rename(&from, root.path().join("old")).unwrap();
        fs::write(&from, b"new").unwrap();
        assert_eq!(
            rename_no_replace(&from, &to, id).unwrap_err().code,
            Code::Changed
        );
        assert!(!to.exists());
        assert_eq!(fs::read(from).unwrap(), b"new");
    }

    fn stage_file(stage: &Stage, name: &str, bytes: &[u8], c: &Control) -> Result<Prepared> {
        let path = stage.path().join(name);
        let mut file = stage.create(&path)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        drop(file);
        stage.seal(&path)?;
        let stamp = stamp(&path)?;
        let digest = extract::hash_open(&stage.open_owned(&path, false)?, c)?;
        Ok(Prepared {
            file: path,
            stamp,
            digest,
        })
    }

    fn file_entry(rel: &str) -> Desired {
        Desired {
            rel: rel.to_owned(),
            dir: false,
            explicit: true,
            index: None,
        }
    }

    fn stage_directories(parent: &Path) -> Vec<PathBuf> {
        fs::read_dir(parent)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(".taba-"))
            })
            .collect()
    }

    #[test]
    fn verify_published_failure_keeps_overwrite_backup() {
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("dest");
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("a.txt"), b"old-a").unwrap();
        let c = Control::default();
        let desired = desired_tree(vec![
            file_entry("a.txt"),
            file_entry("b.txt"),
            file_entry("c.txt"),
        ])
        .unwrap();
        let target = DiskTarget::build(&dest, &desired, &c).unwrap();

        let error = Stage::write(&dest, |stage| {
            let mut prepared = BTreeMap::new();
            prepared.insert(
                "a.txt".to_owned(),
                stage_file(stage, "item-0", b"new-a", &c)?,
            );
            prepared.insert(
                "b.txt".to_owned(),
                stage_file(stage, "item-1", b"new-b", &c)?,
            );
            prepared.insert(
                "c.txt".to_owned(),
                stage_file(stage, "item-2", b"new-c", &c)?,
            );
            let mut report = Report::default();
            let published = target.publish(stage, &prepared, &c, &mut report)?;
            assert!(published.displaced);
            fs::write(dest.join("b.txt"), b"tampered").unwrap();
            fs::write(dest.join("c.txt"), b"tampered").unwrap();
            let error = target
                .verify_published(&published.identities, &prepared, &c, &mut report)
                .unwrap_err();
            assert_eq!(error.code, Code::Changed);
            assert_eq!(report.completed, ["a.txt"]);
            assert_eq!(report.failed, ["b.txt", "c.txt"]);
            if published.displaced {
                stage.keep_for_recovery();
            }
            Err(attach_partial(error, report))
        })
        .unwrap_err();

        assert_eq!(error.code, Code::Changed);
        let partial = error.partial.expect("published item must be reported");
        assert_eq!(partial.completed, ["a.txt"]);
        assert_eq!(partial.failed, ["b.txt", "c.txt"]);
        let stages = stage_directories(&dest);
        assert_eq!(stages.len(), 1);
        assert_eq!(fs::read(stages[0].join("saved-0")).unwrap(), b"old-a");
        assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"new-a");
        assert_eq!(fs::read(dest.join("b.txt")).unwrap(), b"tampered");
    }

    #[test]
    fn verify_published_failure_without_overwrite_cleans_stage() {
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("dest");
        fs::create_dir(&dest).unwrap();
        let c = Control::default();
        let desired = desired_tree(vec![file_entry("new.txt")]).unwrap();
        let target = DiskTarget::build(&dest, &desired, &c).unwrap();

        let error = Stage::write(&dest, |stage| {
            let mut prepared = BTreeMap::new();
            prepared.insert(
                "new.txt".to_owned(),
                stage_file(stage, "item-0", b"new", &c)?,
            );
            let mut report = Report::default();
            let published = target.publish(stage, &prepared, &c, &mut report)?;
            assert!(!published.displaced);
            fs::write(dest.join("new.txt"), b"tampered").unwrap();
            let error = target
                .verify_published(&published.identities, &prepared, &c, &mut report)
                .unwrap_err();
            assert_eq!(error.code, Code::Changed);
            assert!(report.completed.is_empty());
            assert_eq!(report.failed, ["new.txt"]);
            if published.displaced {
                stage.keep_for_recovery();
            }
            Err(attach_partial(error, report))
        })
        .unwrap_err();

        assert_eq!(error.code, Code::Changed);
        let partial = error.partial.expect("failed item must be reported");
        assert!(partial.completed.is_empty());
        assert_eq!(partial.failed, ["new.txt"]);
        assert!(stage_directories(&dest).is_empty());
        assert_eq!(fs::read(dest.join("new.txt")).unwrap(), b"tampered");
    }
}
