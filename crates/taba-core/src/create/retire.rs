use crate::{manage::Plan, *};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RetirementItem {
    pub source: PathBuf,
    pub archive_path: String,
    pub directory: bool,
    pub size: u64,
}

#[derive(Clone)]
pub struct RetirementPreview {
    generation: Arc<()>,
    items: Vec<RetirementItem>,
}

impl RetirementPreview {
    pub fn items(&self) -> &[RetirementItem] {
        &self.items
    }
}

type Part = (PathBuf, Stamp, [u8; 32]);
type RemovalGroups = BTreeMap<String, (PathBuf, Vec<String>, Vec<(PathBuf, Stamp)>)>;

pub struct RetirementProof {
    generation: Arc<()>,
    archive: Archive,
    parts: Vec<Part>,
    sdk_parts: Vec<Part>,
    report: Report,
}

struct SourceRoot {
    path: PathBuf,
    base: PathBuf,
    entry: String,
}

struct SourceItem {
    root: usize,
    disk: PathBuf,
    archive_path: String,
    directory: bool,
    size: u64,
    stamp: Stamp,
    digest: Option<[u8; 32]>,
}

pub struct RetirementPlan {
    generation: Arc<()>,
    roots: Vec<SourceRoot>,
    items: Vec<SourceItem>,
    selected: BTreeSet<String>,
    filtered: bool,
    guards: Vec<Plan>,
}

fn changed(path: &Path) -> Error {
    Error::msg(Code::Changed, "create.changed").at(path)
}

fn path_key(path: &Path) -> String {
    key(&path.to_string_lossy())
}

fn removal_groups(
    roots: &[SourceRoot],
    items: &[SourceItem],
    selected: Option<&BTreeSet<String>>,
) -> RemovalGroups {
    let mut groups = RemovalGroups::new();
    for item in items {
        if selected.is_some_and(|paths| item.directory || !paths.contains(&item.archive_path)) {
            continue;
        }
        let root = &roots[item.root];
        let group = groups
            .entry(path_key(&root.base))
            .or_insert_with(|| (root.base.clone(), Vec::new(), Vec::new()));
        // Covered descendants are evidence, not additional removal roots.
        if selected.is_some() || item.archive_path == root.entry {
            group.1.push(item.archive_path.clone());
        }
        group.2.push((item.disk.clone(), item.stamp.clone()));
    }
    for (_, entries, expected) in groups.values_mut() {
        entries.sort();
        expected.sort_by(|left, right| left.0.cmp(&right.0));
    }
    groups
}

fn attach_report(mut error: Error, report: &Report) -> Error {
    if report.has_output() {
        let mut partial = report.clone();
        if let Some(extra) = error.partial.take() {
            merge_report(&mut partial, *extra);
        }
        error.partial = Some(Box::new(partial));
    }
    error
}

fn merge_report(target: &mut Report, mut extra: Report) {
    target.completed.append(&mut extra.completed);
    target.failed.append(&mut extra.failed);
    target.skipped.append(&mut extra.skipped);
    target.created_parents.append(&mut extra.created_parents);
    target.renamed.append(&mut extra.renamed);
    target.warnings = target.warnings.saturating_add(extra.warnings);
}

fn merge_commit_error(mut error: Error, report: &mut Report) -> Error {
    if let Some(partial) = error.partial.take() {
        merge_report(report, *partial);
    }
    error
}

fn verify_parts(archive: &Archive, parts: &[Part], sdk_parts: &[Part], c: &Control) -> Result<()> {
    archive.check_source_with(c)?;
    if archive.parts.len() != parts.len() || archive.stamps.len() != parts.len() {
        return Err(changed(&archive.path));
    }
    for (index, (path, expected, digest)) in parts.iter().enumerate() {
        c.check()?;
        if archive.parts[index] != *path
            || archive.stamps[index] != *expected
            || stamp(path)? != *expected
            || source_digest(path, expected, c)? != *digest
        {
            return Err(changed(path));
        }
    }
    let (current_paths, current_stamps) = archive.sdk_parts();
    if current_paths == archive.parts && current_stamps == archive.stamps && sdk_parts.is_empty() {
        return archive.check_source_with(c);
    }
    if current_paths.len() != sdk_parts.len() || current_stamps.len() != sdk_parts.len() {
        return Err(changed(&archive.path));
    }
    for (index, (path, expected, digest)) in sdk_parts.iter().enumerate() {
        c.check()?;
        if current_paths[index] != *path
            || current_stamps[index] != *expected
            || stamp(path)? != *expected
            || source_digest(path, expected, c)? != *digest
        {
            return Err(changed(path));
        }
    }
    archive.check_source_with(c)
}

impl RetirementPlan {
    pub fn new(sources: &[PathBuf], c: &Control) -> Result<Self> {
        if sources.is_empty() {
            return Err(Error::option("create.source"));
        }
        let mut roots = Vec::with_capacity(sources.len());
        for source in sources {
            c.check()?;
            let path = normal(source)?;
            let base = path
                .parent()
                .ok_or_else(|| Error::option("create.source").at(&path))?
                .to_owned();
            let entry = path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
                .ok_or_else(|| Error::option("create.source").at(&path))?
                .to_owned();
            relative(&entry)?;
            roots.push(SourceRoot { path, base, entry });
        }
        let mut by_path = HashMap::with_capacity(roots.len());
        for (index, root) in roots.iter().enumerate() {
            c.check()?;
            if by_path.insert(path_key(&root.path), index).is_some() {
                return Err(Error::msg(Code::Ambiguous, "transfer.overlap").at(&root.path));
            }
        }
        for root in &roots {
            c.check()?;
            if root
                .base
                .ancestors()
                .any(|p| by_path.contains_key(&path_key(p)))
            {
                return Err(Error::msg(Code::Ambiguous, "transfer.overlap").at(&root.path));
            }
        }

        let inventory = create::inventory(sources, None, None, c)?;
        create::confirm_sources(&inventory, c)?;
        let mut items = Vec::with_capacity(inventory.len());
        for file in &inventory {
            c.check()?;
            let root = file
                .disk
                .ancestors()
                .find_map(|p| by_path.get(&path_key(p)).copied())
                .ok_or_else(|| changed(&file.disk))?;
            let root_entry = &roots[root].entry;
            if file.path != *root_entry && !file.path.starts_with(&format!("{root_entry}/")) {
                return Err(changed(&file.disk));
            }
            let current = stamp(&file.disk)?;
            if current.id != file.source_id
                || current.changed != file.source_change
                || current.modified.unwrap_or(0) != file.mtime
                || (!file.dir && current.size != file.size)
            {
                return Err(changed(&file.disk));
            }
            let digest = if file.dir {
                None
            } else {
                Some(source_digest(&file.disk, &current, c)?)
            };
            items.push(SourceItem {
                root,
                disk: file.disk.clone(),
                archive_path: file.path.clone(),
                directory: file.dir,
                size: file.size,
                stamp: current,
                digest,
            });
        }

        let groups = removal_groups(&roots, &items, None);
        let mut guards = Vec::with_capacity(groups.len());
        for (_, (base, entries, expected)) in groups {
            c.check()?;
            let plan = Plan::delete_disk_checked(base, entries, &expected, c)?;
            guards.push(plan);
        }
        let selected = items.iter().map(|item| item.archive_path.clone()).collect();
        Ok(Self {
            generation: Arc::new(()),
            roots,
            items,
            selected,
            filtered: false,
            guards,
        })
    }

    pub fn set_filter(
        &mut self,
        include: &[String],
        exclude: &[String],
        c: &Control,
    ) -> Result<()> {
        let filter = NameFilter::new(include, exclude)?;
        if filter.is_empty() {
            self.selected = self
                .items
                .iter()
                .map(|item| item.archive_path.clone())
                .collect();
            self.filtered = false;
            self.generation = Arc::new(());
            return Ok(());
        }
        let mut selected = BTreeSet::new();
        for item in &self.items {
            c.check()?;
            if filter.matches(&item.archive_path) {
                let mut path = item.archive_path.as_str();
                while !path.is_empty() && selected.insert(path.to_owned()) {
                    path = parent_entry(path);
                }
            }
        }
        if selected.is_empty() {
            return Err(Error::msg(Code::MissingEntry, "create.filter_empty"));
        }
        self.selected = selected;
        self.filtered = true;
        self.generation = Arc::new(());
        Ok(())
    }

    pub fn preview(&self) -> RetirementPreview {
        let items = self
            .items
            .iter()
            .filter(|item| {
                if !self.selected.contains(&item.archive_path) {
                    return false;
                }
                !self.filtered || !item.directory
            })
            .map(|item| RetirementItem {
                source: item.disk.clone(),
                archive_path: item.archive_path.clone(),
                directory: item.directory,
                size: item.size,
            })
            .collect();
        RetirementPreview {
            generation: self.generation.clone(),
            items,
        }
    }

    pub fn confirmation_id(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(b"Taba source retirement v1");
        digest.update([u8::from(self.filtered)]);
        for root in &self.roots {
            hash_field(&mut digest, root.path.as_os_str().as_encoded_bytes());
            hash_field(&mut digest, root.entry.as_bytes());
        }
        for item in &self.items {
            hash_field(&mut digest, item.disk.as_os_str().as_encoded_bytes());
            hash_field(&mut digest, item.archive_path.as_bytes());
            digest.update([u8::from(item.directory)]);
            digest.update(item.size.to_le_bytes());
            hash_stamp(&mut digest, &item.stamp);
            if let Some(content) = item.digest {
                digest.update([1]);
                digest.update(content);
            } else {
                digest.update([0]);
            }
        }
        for path in &self.selected {
            hash_field(&mut digest, path.as_bytes());
        }
        digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn verify_sources(&self, c: &Control) -> Result<()> {
        for guard in &self.guards {
            guard.verify_disk_delete_snapshot(c)?;
        }
        for item in &self.items {
            c.check()?;
            if stamp(&item.disk)? != item.stamp {
                return Err(changed(&item.disk));
            }
            if let Some(digest) = item.digest
                && source_digest(&item.disk, &item.stamp, c)? != digest
            {
                return Err(changed(&item.disk));
            }
        }
        Ok(())
    }

    fn verify_archive_inner(
        &self,
        output: &Path,
        password: Option<&str>,
        c: &Control,
    ) -> Result<(Archive, Vec<Part>, Vec<Part>)> {
        self.verify_sources(c)?;
        let archive = list(output, password, c)?;
        if !matches!(
            archive.format,
            Format::Zip | Format::Seven | Format::Rar | Format::Rar5 | Format::Tar
        ) || archive.warnings != 0
        {
            return Err(Error::msg(Code::Unsupported, "model.create").at(output));
        }
        if archive.format == Format::Tar && archive.encrypted() {
            return Err(Error::msg(Code::Unsupported, "create.encryption").at(output));
        }
        let expected = self
            .items
            .iter()
            .filter(|item| self.selected.contains(&item.archive_path))
            .map(|item| (item.archive_path.as_str(), item))
            .collect::<HashMap<_, _>>();
        if archive.entries.len() != expected.len() {
            return Err(Error::msg(Code::Corrupt, "create.mismatch").at(output));
        }
        let mut seen = BTreeSet::new();
        let mut file_ids = Vec::new();
        for entry in &archive.entries {
            c.check()?;
            if !seen.insert(entry.path.as_str()) {
                return Err(Error::msg(Code::Corrupt, "create.mismatch").at(&entry.path));
            }
            let source = expected
                .get(entry.path.as_str())
                .copied()
                .ok_or_else(|| Error::msg(Code::Corrupt, "create.mismatch").at(&entry.path))?;
            if entry.link
                || entry.dir() != source.directory
                || entry.size.unwrap_or(0) != source.size
            {
                return Err(Error::msg(Code::Corrupt, "create.mismatch").at(&entry.path));
            }
            if !entry.dir() {
                file_ids.push(entry.index);
            }
        }
        test(&archive, password, c)?;
        let mut parts = Vec::with_capacity(archive.parts.len());
        if archive.parts.len() != archive.stamps.len() {
            return Err(changed(output));
        }
        for (path, expected) in archive.parts.iter().zip(&archive.stamps) {
            c.check()?;
            let version = stamp(path)?;
            if version != *expected {
                return Err(changed(path));
            }
            let digest = source_digest(path, &version, c)?;
            parts.push((path.clone(), version, digest));
        }
        let (sdk_paths, sdk_stamps) = archive.sdk_parts();
        if sdk_paths.len() != sdk_stamps.len() {
            return Err(changed(output));
        }
        let mut sdk_parts = Vec::new();
        if sdk_paths != archive.parts || sdk_stamps != archive.stamps {
            for (path, expected) in sdk_paths.iter().zip(sdk_stamps) {
                c.check()?;
                let version = stamp(path)?;
                if version != *expected {
                    return Err(changed(path));
                }
                let digest = source_digest(path, &version, c)?;
                sdk_parts.push((path.clone(), version, digest));
            }
        }
        let parent = archive
            .path
            .parent()
            .ok_or_else(|| Error::option("create.target"))?;
        Stage::scratch(parent, |stage| {
            extract::unpack(&archive, &file_ids, stage, password, c)?;
            let by_path = archive
                .entries
                .iter()
                .map(|entry| (entry.path.as_str(), entry.index))
                .collect::<HashMap<_, _>>();
            for item in self
                .items
                .iter()
                .filter(|item| self.selected.contains(&item.archive_path) && !item.directory)
            {
                c.check()?;
                let index = *by_path
                    .get(item.archive_path.as_str())
                    .ok_or_else(|| Error::msg(Code::Corrupt, "create.mismatch"))?;
                let extracted = stage.open_owned(&stage.path().join(index.to_string()), false)?;
                if extract::hash_open(&extracted, c)? != item.digest.unwrap() {
                    return Err(Error::msg(Code::Corrupt, "create.mismatch").at(&item.archive_path));
                }
            }
            Ok(())
        })?;
        self.verify_sources(c)?;
        verify_parts(&archive, &parts, &sdk_parts, c)?;
        Ok((archive, parts, sdk_parts))
    }

    pub fn verify(
        &self,
        output: &Path,
        password: Option<&str>,
        delivered: &Report,
        c: &Control,
    ) -> Result<RetirementProof> {
        let result = (|| {
            if delivered.is_partial()
                || delivered.completed.first().map(Path::new) != Some(normal(output)?.as_path())
            {
                return Err(Error::msg(Code::Changed, "create.mismatch").at(output));
            }
            c.after_publication()?;
            let (archive, parts, sdk_parts) = self.verify_archive_inner(output, password, c)?;
            if !delivered
                .completed
                .iter()
                .map(Path::new)
                .take(parts.len())
                .eq(parts.iter().map(|p| p.0.as_path()))
            {
                return Err(Error::msg(Code::Changed, "create.mismatch").at(output));
            }
            Ok(RetirementProof {
                generation: self.generation.clone(),
                archive,
                parts,
                sdk_parts,
                report: delivered.clone(),
            })
        })();
        result.map_err(|error| attach_report(error, delivered))
    }

    pub fn finish(
        self,
        preview: RetirementPreview,
        proof: RetirementProof,
        enabled: bool,
        c: &Control,
    ) -> Result<Report> {
        if !enabled {
            return Ok(proof.report);
        }
        let mut report = proof.report.clone();
        let result = (|| {
            if !Arc::ptr_eq(&self.generation, &preview.generation)
                || !Arc::ptr_eq(&self.generation, &proof.generation)
                || preview.items != self.preview().items
            {
                return Err(changed(&proof.archive.path));
            }
            verify_parts(&proof.archive, &proof.parts, &proof.sdk_parts, c)?;
            self.verify_sources(c)?;
            if preview.items.is_empty() {
                return Ok(report.clone());
            }
            c.after_publication()?;

            let plans = if self.filtered {
                removal_groups(&self.roots, &self.items, Some(&self.selected))
                    .into_values()
                    .map(|(base, entries, expected)| {
                        Plan::delete_disk_checked(base, entries, &expected, c)
                    })
                    .collect::<Result<Vec<_>>>()?
            } else {
                self.guards
            };
            for plan in plans {
                match plan.commit_disk_delete(c, || proof.archive.check_source_with(c)) {
                    Ok(removed) => merge_report(&mut report, removed),
                    Err(error) => return Err(merge_commit_error(error, &mut report)),
                }
                c.after_publication()?;
            }
            Ok(report.clone())
        })();
        result.map_err(|error| attach_report(error, &report))
    }
}

fn hash_field(digest: &mut Sha256, value: &[u8]) {
    digest.update((value.len() as u64).to_le_bytes());
    digest.update(value);
}

fn hash_stamp(digest: &mut Sha256, stamp: &Stamp) {
    digest.update(stamp.size.to_le_bytes());
    digest.update(stamp.id.to_le_bytes());
    digest.update([u8::from(stamp.readonly)]);
    for value in [stamp.modified, stamp.created] {
        match value {
            Some(value) => {
                digest.update([1]);
                digest.update(value.to_le_bytes());
            }
            None => digest.update([0]),
        }
    }
    match stamp.changed {
        Some(value) => {
            digest.update([1]);
            digest.update(value.to_le_bytes());
        }
        None => digest.update([0]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_delete_keeps_delivered_and_removed_paths_in_partial_report() {
        let mut report = Report {
            completed: vec!["bundle.zip".into()],
            ..Report::default()
        };
        let mut error = Error::msg(Code::Changed, "create.changed");
        error.partial = Some(Box::new(Report {
            completed: vec!["source/removed.txt".into()],
            failed: vec!["source/remaining.txt".into()],
            ..Report::default()
        }));

        let error = attach_report(merge_commit_error(error, &mut report), &report);
        let partial = error.partial.expect("delivered output report is retained");
        assert_eq!(partial.completed, ["bundle.zip", "source/removed.txt"]);
        assert_eq!(partial.failed, ["source/remaining.txt"]);
    }
}
