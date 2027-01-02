//! A plan authorizes exact member replacements at one version of an archive.
//! All callers share the same preparation, verification and publication path.
use crate::{
    engine::{FileItem, Mode, Run},
    extract::{hash_open, read_for_replacement, unpack},
    *,
};
use std::{
    collections::HashMap,
    fs::File,
    path::{Path, PathBuf},
};
mod verify;
#[cfg(windows)]
pub(crate) use verify::permissions;
#[cfg(target_os = "linux")]
pub(crate) use verify::{check_permissions, preserve_mode};
mod manage;
pub use manage::ArchiveChange;
use manage::Manage;
mod zip;
pub use zip::ZIP_ENCODINGS;
pub(crate) use zip::recover_names;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateMode {
    Add,
    Replace,
    Update,
    Sync,
}

#[derive(Clone, Debug)]
struct Change {
    file: FileItem,
    index: Option<u32>,
    digest: Option<[u8; 32]>,
    source_modified: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct UpdateTarget {
    pub path: String,
    pub directory: bool,
    pub size: u64,
    pub replace_index: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct UpdatePreview {
    pub changes: Vec<UpdateTarget>,
    pub deletions: Vec<String>,
}

#[derive(Debug)]
pub struct UpdatePlan {
    source: PathBuf,
    stamp: Stamp,
    directory_id: u128,
    digest: [u8; 32],
    mapping: [u8; 32],
    chain: Vec<Member>,
    encodings: Vec<String>,
    mode: Option<UpdateMode>,
    changes: Vec<Change>,
    observed: Vec<Change>,
    manage: Option<Manage>,
    merged_dirs: Vec<FileItem>,
    targets: Vec<UpdateTarget>,
    deletions: Vec<String>,
    fingerprint: [u8; 32],
    delete_confirmation_required: bool,
    required: u64,
}

// The outer digest binds archive bytes. Also bind the precise decoded
// mapping used by the caller to select those bytes at preview time. The
// reopened working copy is independently checked against the commit view.
fn member_mapping(archive: &Archive, c: &Control) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut mapping = Sha256::new();
    for (position, entry) in archive.entries.iter().enumerate() {
        if position.is_multiple_of(256) {
            c.check()?;
        }
        mapping.update(entry.index.to_le_bytes());
        mapping.update([u8::from(entry.dir()), u8::from(entry.link)]);
        for name in [entry.path.as_str(), entry.raw_path()] {
            mapping.update((name.len() as u64).to_le_bytes());
            mapping.update(name.as_bytes());
        }
    }
    Ok(mapping.finalize().into())
}

fn changed(path: &Path) -> Error {
    Error::msg(Code::Changed, "update.changed").at(path)
}

fn hash_field(hash: &mut sha2::Sha256, value: &[u8]) {
    use sha2::Digest;
    hash.update((value.len() as u64).to_le_bytes());
    hash.update(value);
}

fn hash_path(hash: &mut sha2::Sha256, path: &Path) {
    #[cfg(windows)]
    use sha2::Digest;
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        hash_field(hash, path.as_os_str().as_bytes());
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
        hash.update(((wide.len() * 2) as u64).to_le_bytes());
        for unit in wide {
            hash.update(unit.to_le_bytes());
        }
    }
    #[cfg(not(any(unix, windows)))]
    hash_field(hash, path.to_string_lossy().as_bytes());
}

fn hash_source(hash: &mut sha2::Sha256, source: &Change) {
    use sha2::Digest;
    hash.update([0x53]);
    hash_path(hash, &source.file.disk);
    hash_field(hash, source.file.path.as_bytes());
    hash.update([u8::from(source.file.dir)]);
    hash.update(source.file.size.to_le_bytes());
    hash.update(source.file.mtime.to_le_bytes());
    hash.update(source.file.source_id.to_le_bytes());
    hash.update(source.file.source_change.unwrap_or_default().to_le_bytes());
    hash.update([u8::from(source.file.source_change.is_some())]);
    hash.update(source.source_modified.unwrap_or_default().to_le_bytes());
    hash.update([u8::from(source.source_modified.is_some())]);
    if let Some(digest) = source.digest {
        hash.update([1]);
        hash.update(digest);
    } else {
        hash.update([0]);
    }
}

struct FingerprintInput<'a> {
    archive_digest: [u8; 32],
    mapping: [u8; 32],
    mode: Option<UpdateMode>,
    targets: &'a [UpdateTarget],
    deletions: &'a [String],
    changes: &'a [Change],
    observed: &'a [Change],
    merged_dirs: &'a [FileItem],
}

struct PrepareInput {
    changes: Vec<Change>,
    merged_dirs: Vec<FileItem>,
    manage: Option<Manage>,
    mode: Option<UpdateMode>,
    observed: Vec<Change>,
    delete_confirmation_required: bool,
}

fn plan_fingerprint(input: FingerprintInput<'_>) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"taba-update-plan-v1");
    hash.update(input.archive_digest);
    hash.update(input.mapping);
    hash.update([match input.mode {
        Some(UpdateMode::Add) => 1,
        Some(UpdateMode::Replace) => 2,
        Some(UpdateMode::Update) => 3,
        Some(UpdateMode::Sync) => 4,
        None => 0,
    }]);
    hash.update((input.targets.len() as u64).to_le_bytes());
    for target in input.targets {
        hash.update([0x54]);
        hash_field(&mut hash, target.path.as_bytes());
        hash.update([u8::from(target.directory)]);
        hash.update(target.size.to_le_bytes());
        hash.update(target.replace_index.unwrap_or_default().to_le_bytes());
        hash.update([u8::from(target.replace_index.is_some())]);
    }
    hash.update((input.deletions.len() as u64).to_le_bytes());
    for path in input.deletions {
        hash.update([0x44]);
        hash_field(&mut hash, path.as_bytes());
    }
    hash.update((input.changes.len() as u64).to_le_bytes());
    for source in input.changes {
        hash_source(&mut hash, source);
    }
    hash.update((input.observed.len() as u64).to_le_bytes());
    for source in input.observed {
        hash_source(&mut hash, source);
    }
    hash.update((input.merged_dirs.len() as u64).to_le_bytes());
    for directory in input.merged_dirs {
        hash.update([0x4d]);
        hash_path(&mut hash, &directory.disk);
        hash_field(&mut hash, directory.path.as_bytes());
        hash.update(directory.source_id.to_le_bytes());
        hash.update(directory.source_change.unwrap_or_default().to_le_bytes());
        hash.update([u8::from(directory.source_change.is_some())]);
        hash.update(directory.mtime.to_le_bytes());
    }
    hash.finalize().into()
}

impl Archive {
    /// Inspect on a worker. Catalogs cache this answer for menu and toolbar use.
    pub fn update_block(&self) -> Option<&'static str> {
        if let Some(parent) = &self.parent
            && let Some(reason) = parent.update_block()
        {
            return Some(reason);
        }
        if !matches!(self.format, Format::Zip | Format::Seven) {
            Some("update.format")
        } else if self.encrypted() {
            Some("update.encrypted")
        } else if self.solid {
            Some("update.solid")
        } else if self.parts.len() != 1 || is_volume(&self.path) {
            Some("update.split")
        } else if self.warnings != 0 {
            Some("model.warning")
        } else if self.protected {
            Some("update.protected")
        } else if self.format == Format::Zip
            && (self.entries.len() >= usize::from(u16::MAX)
                || self.layer_size().is_none_or(|s| s >= u64::from(u32::MAX)))
        {
            Some("update.zip")
        } else if self.entries.iter().any(|e| e.link) {
            Some("model.links")
        } else if self.stamps.iter().any(|s| s.readonly) {
            Some("model.readonly")
        } else {
            None
        }
    }

    /// The leaf index has already been checked by the catalog or caller.
    /// Both nested edits and entry removal must understand the old layout.
    pub(crate) fn check_layout(&self, c: &Control) -> Result<()> {
        let mut a = self;
        loop {
            c.check()?;
            if !engine_support().can_create(a.format) {
                return Err(Error::msg(Code::ReadOnly, "update.format").at(a.logical_name()));
            }
            if a.format == Format::Zip {
                zip::check(a, c).map_err(|e| e.at(a.logical_name()))?;
            }
            let Some(parent) = a.parent.as_deref() else {
                return Ok(());
            };
            extract::check_index(parent, Some(c))?;
            a = parent;
        }
    }

    /// Only the listing worker calls this. Do not open for write, take
    /// leases or create a test file just because someone is browsing.
    pub(crate) fn catalog_restriction(&self, c: &Control) -> Result<Option<&'static str>> {
        let inspect = || -> Result<()> {
            self.check_source_with(c)?;
            let _guard = self.checked_directory()?;
            let file = open_snapshot(&self.path, &self.stamps[0])?;
            #[cfg(any(target_os = "linux", windows))]
            verify::permissions(&file, &self.path)?;
            drop(file);
            #[cfg(target_os = "linux")]
            {
                use std::os::fd::AsRawFd;
                // SAFETY: the directory is pinned and the path is a C literal.
                if unsafe {
                    libc::faccessat(
                        _guard.leaf().as_raw_fd(),
                        c".".as_ptr(),
                        libc::W_OK | libc::X_OK,
                        libc::AT_EACCESS,
                    )
                } != 0
                {
                    return Err(Error::msg(Code::ReadOnly, "update.permissions"));
                }
            }
            self.check_layout(c)?;
            self.check_source_with(c)
        };
        match inspect() {
            Ok(()) => Ok(None),
            Err(err) => match err.code {
                Code::Cancelled | Code::Changed => Err(err),
                Code::Ambiguous | Code::UnsafePath => Ok(Some("extract.ambiguity")),
                Code::ReadOnly => Ok(Some(err.diagnostic.map_or("model.readonly", |d| d.id))),
                _ => Ok(Some("model.readonly")),
            },
        }
    }

    pub(crate) fn writable(&self, c: &Control) -> Result<()> {
        if let Some(reason) = self.update_block() {
            return Err(Error::msg(Code::ReadOnly, reason).at(self.logical_name()));
        }
        self.check_source_with(c)?;
        extract::check_index(self, Some(c))?;
        self.check_layout(c)?;
        self.checked_directory()?;
        let original = read_for_replacement(&self.path, &self.stamps[0])?;
        #[cfg(any(target_os = "linux", windows))]
        verify::permissions(&original, &self.path)?;
        drop(original);
        Ok(())
    }

    fn checked_directory(&self) -> Result<DirGuard> {
        let dir = self
            .path
            .parent()
            .ok_or_else(|| Error::option("modify.source"))?;
        let guard = DirGuard::take(dir, false)?;
        if stamp(dir)?.id != self.directory_id {
            return Err(changed(&self.path));
        }
        Ok(guard)
    }
}

impl Change {
    fn read(file: FileItem, index: Option<u32>, c: &Control) -> Result<Self> {
        let (digest, source_modified) = if file.dir {
            (None, None)
        } else {
            let expected = stamp(&file.disk)?;
            if file.source_id != expected.id
                || file.source_change != expected.changed
                || file.size != expected.size
                || file.mtime != expected.modified.unwrap_or_default()
            {
                return Err(changed(&file.disk));
            }
            (
                Some(source_digest(&file.disk, &expected, c)?),
                expected.modified,
            )
        };
        Ok(Self {
            file,
            index,
            digest,
            source_modified,
        })
    }
    fn from_member(e: &Entry, disk: &Path, c: &Control) -> Result<Self> {
        let (meta, s) = stamped_metadata(disk)?;
        if e.link || e.dir() || !meta.is_file() {
            return Err(Error::msg(Code::UnsafePath, "nested.single").at(disk));
        }
        Self::read(
            FileItem {
                disk: disk.to_owned(),
                path: e.path.clone(),
                size: s.size,
                mtime: s.modified.unwrap_or_default(),
                source_id: s.id,
                source_change: s.changed,
                index: e.index,
                dir: false,
            },
            Some(e.index),
            c,
        )
    }
}

// Roots are looked up using the same spelling and identity checks as the
// inventory, including roots with no matching children. Never widen a sync
// to the common parent of multiple, separately chosen inputs.
type SourceScopes = HashMap<String, (String, bool)>;

fn source_scopes(
    paths: &[PathBuf],
    labels: Option<&[String]>,
    files: &[FileItem],
    c: &Control,
) -> Result<SourceScopes> {
    let mut roots = HashMap::with_capacity(paths.len());
    for (i, input) in paths.iter().enumerate() {
        c.check()?;
        let input = normal(input)?;
        let name = match labels {
            Some(items) => &items[i],
            None => input
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| Error::option("create.drive").at(&input))?,
        };
        roots.insert(relative(name)?, input);
    }
    let mut scopes = HashMap::with_capacity(roots.len());
    for file in files {
        c.check()?;
        if roots.get(&file.path) == Some(&file.disk) {
            scopes.insert(key(&file.path), (file.path.clone(), file.dir));
        }
    }
    if scopes.len() != paths.len() {
        return Err(Error::option("create.source"));
    }
    Ok(scopes)
}

fn relative_to_base<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    if base.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(base)?.strip_prefix('/')
    }
}

fn in_scope(path: &str, scopes: &SourceScopes) -> Result<bool> {
    let mut candidate = path;
    while !candidate.is_empty() {
        if let Some((spelling, directory)) = scopes.get(&key(candidate))
            && (*directory || candidate == path)
        {
            if candidate != spelling {
                return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(path));
            }
            return Ok(true);
        }
        candidate = parent_entry(candidate);
    }
    Ok(false)
}

fn sync_names(
    a: &Archive,
    base: &str,
    scopes: &SourceScopes,
    filter: &NameFilter,
    desired: &HashMap<String, String>,
    c: &Control,
) -> Result<(Vec<Option<String>>, Vec<String>)> {
    let mut keep = Vec::with_capacity(a.entries.len());
    for entry in &a.entries {
        c.check()?;
        let Some(path) = relative_to_base(&entry.path, base) else {
            keep.push(true);
            continue;
        };
        if let Some(expected) = desired.get(&key(&entry.path))
            && expected != &entry.path
        {
            return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(&entry.path));
        }
        let selected = in_scope(path, scopes)? && filter.matches(path);
        keep.push(!selected || desired.contains_key(&key(&entry.path)));
    }
    let mut protected = std::collections::HashSet::new();
    for name in desired.values().map(String::as_str).chain(
        a.entries
            .iter()
            .zip(&keep)
            .filter(|(_, retained)| **retained)
            .map(|(entry, _)| entry.path.as_str()),
    ) {
        c.check()?;
        let mut parent = parent_entry(name);
        while !parent.is_empty() && protected.insert(key(parent)) {
            parent = parent_entry(parent);
        }
    }
    let mut names = Vec::with_capacity(a.entries.len());
    let mut deletions = Vec::new();
    for (entry, retained) in a.entries.iter().zip(keep) {
        c.check()?;
        if retained || entry.dir() && protected.contains(&key(&entry.path)) {
            names.push(Some(entry.path.clone()));
        } else {
            names.push(None);
            deletions.push(entry.path.clone());
        }
    }
    Ok((names, deletions))
}

impl UpdatePlan {
    pub fn append(a: &Archive, base: &str, paths: &[PathBuf], c: &Control) -> Result<Self> {
        Self::append_named(a, base, paths, None, c)
    }
    pub fn append_mode(
        a: &Archive,
        mode: UpdateMode,
        base: &str,
        paths: &[PathBuf],
        filter: &NameFilter,
        c: &Control,
    ) -> Result<Self> {
        Self::append_named_mode(a, base, paths, None, mode, filter, c)
    }
    pub(crate) fn append_named(
        a: &Archive,
        base: &str,
        paths: &[PathBuf],
        labels: Option<&[String]>,
        c: &Control,
    ) -> Result<Self> {
        Self::append_named_mode(
            a,
            base,
            paths,
            labels,
            UpdateMode::Add,
            &NameFilter::default(),
            c,
        )
    }
    pub(crate) fn append_named_mode(
        a: &Archive,
        base: &str,
        paths: &[PathBuf],
        labels: Option<&[String]>,
        mode: UpdateMode,
        filter: &NameFilter,
        c: &Control,
    ) -> Result<Self> {
        a.writable(c)?;
        let base = if base.is_empty() {
            String::new()
        } else {
            relative(base)?
        };
        let mut names = HashMap::new();
        let mut budget = IndexBudget::default();
        for e in &a.entries {
            c.check()?;
            let mut name = e.path.as_str();
            let mut actual = true;
            while !name.is_empty() {
                let k = key(name);
                if !actual && names.contains_key(&k) {
                    break;
                }
                budget.charge(name.len())?;
                names.insert(
                    k,
                    (
                        name,
                        !actual || e.dir(),
                        actual.then_some(e.index),
                        actual.then_some(e.modified).flatten(),
                    ),
                );
                name = parent_entry(name);
                actual = false;
            }
        }
        if !base.is_empty()
            && !names
                .get(&key(&base))
                .is_some_and(|(old, dir, _, _)| *dir && *old == base)
        {
            return Err(Error::msg(Code::MissingEntry, "extract.base").at(base));
        }
        c.begin("stage.prepare", None)?;
        let files = create::gather_named(paths, labels, &a.path, c)?;
        let scopes = if mode == UpdateMode::Sync {
            source_scopes(paths, labels, &files, c)?
        } else {
            SourceScopes::new()
        };
        let selected = create::selected_paths(&files, filter, c)?;
        let mut changes = Vec::new();
        let mut observed = Vec::new();
        let mut merged_dirs = Vec::new();
        let mut desired = HashMap::new();
        for mut file in files {
            c.check()?;
            if selected
                .as_ref()
                .is_some_and(|paths| !paths.contains(&file.path))
            {
                // A newly matching file in a filtered-out directory invalidates
                // the evidence for deleting the old member from the archive.
                if mode == UpdateMode::Sync && file.dir {
                    merged_dirs.push(file);
                }
                continue;
            }
            file.path = join_entry(&base, &file.path);
            IndexBudget::path_depth(&file.path)?;
            budget.charge(file.path.len())?;
            let mut prefix = parent_entry(&file.path);
            while !prefix.is_empty() {
                if let Some(&(old, dir, _, _)) = names.get(&key(prefix))
                    && (!dir || old != prefix)
                {
                    return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(prefix));
                }
                prefix = parent_entry(prefix);
            }
            let existing = names.get(&key(&file.path)).copied();
            if let Some((old, dir, _, _)) = existing
                && (dir != file.dir || old != file.path)
            {
                return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(&file.path));
            }
            let index = existing.and_then(|(_, _, index, _)| index);
            if mode == UpdateMode::Sync {
                desired.insert(key(&file.path), file.path.clone());
            }
            if file.dir && index.is_some() {
                merged_dirs.push(file);
                continue;
            }
            let source = Change::read(file, index, c)?;
            let replace = match mode {
                UpdateMode::Add | UpdateMode::Sync => true,
                UpdateMode::Replace => {
                    existing.is_some_and(|(_, dir, index, _)| !dir && index.is_some())
                }
                UpdateMode::Update => match existing {
                    Some((_, false, Some(_), old_modified)) => source
                        .source_modified
                        .zip(old_modified)
                        .is_some_and(|(newer, older)| newer > older),
                    Some((_, true, None, _)) | None => true,
                    _ => false,
                },
            };
            if replace {
                changes.push(source);
            } else {
                observed.push(source);
            }
        }
        let (manage, deletions) = if mode == UpdateMode::Sync {
            let (managed_names, removed) = sync_names(a, &base, &scopes, filter, &desired, c)?;
            if changes.is_empty() && removed.is_empty() {
                return Err(Error::option("update.empty"));
            }
            let mut paths = changes
                .iter()
                .map(|change| change.file.path.clone())
                .collect::<Vec<_>>();
            paths.extend(removed.iter().cloned());
            (
                Some(Manage {
                    names: managed_names,
                    paths,
                    renamed: Vec::new(),
                }),
                removed,
            )
        } else if changes.is_empty() {
            return Err(Error::option("update.empty"));
        } else {
            (None, Vec::new())
        };
        let input = PrepareInput {
            changes,
            merged_dirs,
            manage,
            mode: Some(mode),
            observed,
            delete_confirmation_required: mode == UpdateMode::Sync && !deletions.is_empty(),
        };
        Self::prepare(a, input, c)
    }

    pub fn replace_member(a: &Archive, member: &Member, disk: &Path, c: &Control) -> Result<Self> {
        a.writable(c)?;
        let e = a.member(&member.path, c)?;
        if e.index != member.index {
            return Err(changed(&a.path));
        }
        Self::new(
            a,
            vec![Change::from_member(e, &normal(disk)?, c)?],
            Vec::new(),
            c,
        )
    }

    fn new(
        a: &Archive,
        changes: Vec<Change>,
        merged_dirs: Vec<FileItem>,
        c: &Control,
    ) -> Result<Self> {
        if changes.is_empty() {
            return Err(Error::option("update.empty"));
        }
        let input = PrepareInput {
            changes,
            merged_dirs,
            manage: None,
            mode: None,
            observed: Vec::new(),
            delete_confirmation_required: false,
        };
        Self::prepare(a, input, c)
    }

    fn new_manage(a: &Archive, manage: Manage, c: &Control) -> Result<Self> {
        let input = PrepareInput {
            changes: Vec::new(),
            merged_dirs: Vec::new(),
            manage: Some(manage),
            mode: None,
            observed: Vec::new(),
            delete_confirmation_required: false,
        };
        Self::prepare(a, input, c)
    }

    fn prepare(a: &Archive, input: PrepareInput, c: &Control) -> Result<Self> {
        let targets: Vec<UpdateTarget> = input
            .changes
            .iter()
            .map(|ch| UpdateTarget {
                path: ch.file.path.clone(),
                directory: ch.file.dir,
                size: ch.file.size,
                replace_index: ch.index,
            })
            .collect();
        c.begin("stage.original", None)?;
        let digest = source_digest(&a.path, &a.stamps[0], c)?;
        let mapping = member_mapping(a, c)?;
        let PrepareInput {
            changes,
            merged_dirs,
            manage,
            mode,
            observed,
            delete_confirmation_required,
        } = input;
        let deletions = if let Some(manage) = &manage {
            if manage.names.len() != a.entries.len() {
                return Err(Error::msg(Code::Internal, "update.verify"));
            }
            a.entries
                .iter()
                .zip(&manage.names)
                .filter(|&(_, name)| name.is_none())
                .map(|(entry, _)| entry.path.clone())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let fingerprint = plan_fingerprint(FingerprintInput {
            archive_digest: digest,
            mapping,
            mode,
            targets: &targets,
            deletions: &deletions,
            changes: &changes,
            observed: &observed,
            merged_dirs: &merged_dirs,
        });
        let mut required = verify::space(a, &changes, c)?;
        if manage.is_some() && !changes.is_empty() {
            required = required.saturating_add(
                a.layer_size()
                    .ok_or_else(|| Error::msg(Code::Limit, "extract.limit"))?,
            );
        }
        let plan = Self {
            source: a.path.clone(),
            stamp: a.stamps[0].clone(),
            directory_id: a.directory_id,
            chain: a.chain.clone(),
            encodings: a.encoding_chain(),
            digest,
            mapping,
            mode,
            changes,
            observed,
            manage,
            merged_dirs,
            targets,
            deletions,
            fingerprint,
            delete_confirmation_required,
            required,
        };
        plan.check(a, c)?;
        Ok(plan)
    }

    pub fn mode(&self) -> Option<UpdateMode> {
        self.mode
    }
    pub fn targets(&self) -> &[UpdateTarget] {
        &self.targets
    }
    pub fn deletions(&self) -> &[String] {
        &self.deletions
    }
    pub fn preview(&self) -> UpdatePreview {
        UpdatePreview {
            changes: self.targets.clone(),
            deletions: self.deletions.clone(),
        }
    }
    pub fn confirmation_id(&self) -> String {
        hex_lower(&self.fingerprint)
    }
    pub fn required(&self) -> u64 {
        self.required
    }
    pub fn replacements(&self) -> usize {
        self.targets
            .iter()
            .filter(|t| t.replace_index.is_some())
            .count()
    }
    pub fn source_digest(&self) -> [u8; 32] {
        self.digest
    }

    fn check(&self, a: &Archive, c: &Control) -> Result<()> {
        if a.path != self.source
            || a.chain != self.chain
            || a.encoding_chain() != self.encodings
            || a.directory_id != self.directory_id
            || a.stamps.first() != Some(&self.stamp)
            || member_mapping(a, c)? != self.mapping
        {
            return Err(changed(&self.source));
        }
        a.check_source_with(c)?;
        a.checked_directory()?;
        create::confirm_sources(&self.merged_dirs, c)?;
        for change in self.changes.iter().chain(&self.observed) {
            c.check()?;
            let file = &change.file;
            create::confirm_sources(std::slice::from_ref(file), c)?;
            if let Some(digest) = change.digest {
                let before = stamp(&file.disk)?;
                if before.id != file.source_id || source_digest(&file.disk, &before, c)? != digest {
                    return Err(changed(&file.disk));
                }
            }
        }
        Ok(())
    }

    pub fn commit(&self, a: &Archive, replace: bool, c: &Control) -> Result<Report> {
        self.commit_confirmed(a, replace, None, c)
    }
    pub fn commit_confirmed(
        &self,
        a: &Archive,
        replace: bool,
        confirmation_id: Option<&str>,
        c: &Control,
    ) -> Result<Report> {
        let expected = self.confirmation_id();
        if self.delete_confirmation_required {
            if confirmation_id != Some(expected.as_str()) {
                return Err(Error::msg(Code::Cancelled, "update.delete_confirmation"));
            }
        } else if confirmation_id.is_some_and(|item| item != expected) {
            return Err(changed(&self.source));
        }
        self.commit_checked_inner(a, replace, c, || Ok(()), |_, _| {})
    }
    pub(crate) fn commit_checked(
        &self,
        a: &Archive,
        replace: bool,
        c: &Control,
        check: impl Fn() -> Result<()>,
        record: impl FnMut(&Stamp, Option<[u8; 32]>),
    ) -> Result<Report> {
        if self.delete_confirmation_required {
            return Err(Error::msg(Code::Cancelled, "update.delete_confirmation"));
        }
        self.commit_checked_inner(a, replace, c, check, record)
    }
    fn commit_checked_inner(
        &self,
        a: &Archive,
        replace: bool,
        c: &Control,
        check: impl Fn() -> Result<()>,
        mut record: impl FnMut(&Stamp, Option<[u8; 32]>),
    ) -> Result<Report> {
        if !replace && let Some(t) = self.targets.iter().find(|t| t.replace_index.is_some()) {
            return Err(Error::conflict(&t.path));
        }
        let source = &self.source;
        #[cfg(any(windows, target_os = "linux"))]
        let _reservation = crate::queue::reserve(source, c)?;
        self.check(a, c)?;
        a.writable(c)?;
        let dir = source
            .parent()
            .ok_or_else(|| Error::option("modify.source"))?;
        let _guard = a.checked_directory()?;
        check_space(dir, self.required).map_err(|e| e.space_at(source))?;
        check()?;
        Stage::write(dir, |tmp| {
            let mut current = a;
            let mut next;
            let mut changes = self.changes.as_slice();
            let mut manage = self.manage.as_ref();
            let (candidate, expected) = loop {
                c.check()?;
                let (new, updated) = build_layer(tmp, current, changes, manage.take(), c)?;
                if let Some(parent) = &current.parent {
                    let instance = current.chain.last().ok_or_else(|| changed(source))?;
                    let entry = parent.member(&instance.path, c)?;
                    if entry.index != instance.index {
                        return Err(changed(source));
                    }
                    next = [Change::from_member(entry, &new, c)?];
                    current = parent;
                    changes = &next;
                } else {
                    break (new, updated);
                }
            };
            c.begin("stage.original", None)?;
            let wanted = hash_open(&tmp.open_owned(&candidate, false)?, c)?;
            let original = read_for_replacement(source, &self.stamp)?;
            #[cfg(windows)]
            verify::permissions(&original, source)?;
            if hash_open(&original, c)? != self.digest {
                return Err(changed(source));
            }
            check()?;
            self.check(a, c)?;
            #[cfg(target_os = "linux")]
            _guard.verify(dir)?;
            c.commit()?;
            let backup = tmp.path().join("restore.archive");
            let swap = ArchiveSwap::new(self.digest);
            if let Err(error) = tmp.swap(
                &candidate,
                source,
                &self.stamp,
                &backup,
                Prior::Archive(&swap),
            ) {
                if let Some(restored) = swap.restored.take() {
                    record(&restored, None);
                }
                return Err(error);
            }
            drop(original);
            let mut report = match &self.manage {
                Some(manage) => Report {
                    completed: manage.paths.clone(),
                    renamed: manage.renamed.clone(),
                    ..Report::default()
                },
                None => Report {
                    completed: self.targets.iter().map(|t| t.path.clone()).collect(),
                    ..Report::default()
                },
            };
            // Verify the published name as well as the candidate. If another
            // program wins a subsequent race, preserve both the old backup and
            // the editor's data; never blindly roll back over the new writer.
            let confirmed = (|| -> Result<()> {
                let published = list(source, None, c)?.decoded(current.zip_encoding(), c)?;
                if published.entries != expected.entries
                    || published.stamps[0].id != expected.stamps[0].id
                    || source_digest(source, &published.stamps[0], c)? != wanted
                {
                    return Err(changed(source));
                }
                report.publications.push(ArchivePublication {
                    path: source.clone(),
                    before: self.stamp.clone(),
                    version: published.stamps[0].clone(),
                    digest: wanted,
                });
                record(&published.stamps[0], Some(wanted));
                Ok(())
            })();
            if let Err(mut e) = confirmed {
                tmp.keep_for_recovery();
                e.partial = Some(Box::new(report));
                return Err(e);
            }
            Ok(report)
        })
        .map_err(|e| e.space_at(source))
    }
}

fn rebind_changes(a: &Archive, changes: &[Change], c: &Control) -> Result<Vec<Change>> {
    let mut entries = HashMap::new();
    for entry in &a.entries {
        c.check()?;
        if entries.insert(key(&entry.path), entry).is_some() {
            return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(&entry.path));
        }
    }
    changes
        .iter()
        .map(|change| {
            let mut rebound = change.clone();
            match entries.get(&key(&change.file.path)) {
                Some(entry) if entry.path == change.file.path && entry.dir() == change.file.dir => {
                    if change.index.is_none() {
                        return Err(
                            Error::msg(Code::Ambiguous, "extract.ambiguity").at(&change.file.path)
                        );
                    }
                    rebound.index = Some(entry.index);
                }
                Some(_) => {
                    return Err(
                        Error::msg(Code::Ambiguous, "extract.ambiguity").at(&change.file.path)
                    );
                }
                None if change.index.is_some() => return Err(changed(&a.path)),
                None => rebound.index = None,
            }
            Ok(rebound)
        })
        .collect()
}

fn build_layer(
    tmp: &Stage,
    a: &Archive,
    changes: &[Change],
    manage: Option<&Manage>,
    c: &Control,
) -> Result<(PathBuf, Archive)> {
    let suffix = a.format.extension();
    let depth = a.chain.len();
    let copy = tmp.path().join(format!("original-{depth}.{suffix}"));
    let new = tmp.path().join(format!("updated-{depth}.{suffix}"));
    a.check_source_with(c)?;
    modify::duplicate(tmp, &a.sdk_parts().0[0], &copy, c)?;
    a.check_source_with(c)?;
    let cloned = list(&copy, None, c)?.decoded(a.zip_encoding(), c)?;
    if cloned.entries != a.entries || cloned.format != a.format {
        return Err(changed(&a.path));
    }
    test(&cloned, None, c)?;
    c.begin("update.build", None)?;
    let working = if let Some(plan) = manage {
        let working_path = tmp
            .path()
            .join(format!("managed-{depth}.{}", a.format.extension()));
        match a.format {
            Format::Zip => zip::manage(tmp, &cloned, plan, &working_path, c)?,
            Format::Seven => seven_managed(tmp, &cloned, plan, &working_path, c)?,
            _ => return Err(Error::msg(Code::ReadOnly, "update.format")),
        }
        let working = list(&working_path, None, c)?.decoded(a.zip_encoding(), c)?;
        test(&working, None, c)?;
        verify::managed_contents(&cloned, &working, plan, tmp.path(), c)?;
        if changes.is_empty() {
            #[cfg(target_os = "linux")]
            if a.parent.is_none() {
                verify::preserve_mode(a, &tmp.open_owned(&working_path, false)?)?;
            }
            tmp.seal(&working_path)?;
            return Ok((working_path, working));
        }
        tmp.seal(&working_path)?;
        working
    } else {
        cloned
    };
    let rebound = if manage.is_some() {
        rebind_changes(&working, changes, c)?
    } else {
        Vec::new()
    };
    let effective_changes = if manage.is_some() {
        rebound.as_slice()
    } else {
        changes
    };
    match a.format {
        Format::Zip => zip::build(tmp, &working, effective_changes, &new, c)?,
        Format::Seven => seven(tmp, &working, effective_changes, &new, c)?,
        _ => return Err(Error::msg(Code::ReadOnly, "update.format")),
    }
    #[cfg(target_os = "linux")]
    if a.parent.is_none() {
        verify::preserve_mode(a, &tmp.open_owned(&new, false)?)?;
    }
    tmp.seal(&new)?;
    let updated = list(&new, None, c)?.decoded(a.zip_encoding(), c)?;
    test(&updated, None, c)?;
    verify::contents(&working, &updated, effective_changes, tmp.path(), c)?;
    Ok((new, updated))
}

fn seven(tmp: &Stage, a: &Archive, changes: &[Change], out: &Path, c: &Control) -> Result<()> {
    let replacing = changes
        .iter()
        .filter_map(|ch| ch.index.map(|i| (i, &ch.file)))
        .collect::<HashMap<_, _>>();
    let mut files = Vec::new();
    for e in &a.entries {
        c.check()?;
        let mut item = replacing
            .get(&e.index)
            .map(|f| (*f).clone())
            .unwrap_or_else(|| FileItem {
                path: e.path.clone(),
                size: e.size.unwrap_or(0),
                dir: e.dir(),
                ..FileItem::default()
            });
        item.index = e.index;
        files.push(item);
    }
    for change in changes.iter().filter(|ch| ch.index.is_none()) {
        let mut file = change.file.clone();
        file.index = u32::MAX;
        files.push(file);
    }
    Run {
        mode: Mode::Update,
        format: a.format,
        parts: &a.parts,
        stamps: &a.stamps,
        items: &files,
        test_entries: &[],
        output: Some(out),
        stage: Some(tmp),
        password: None,
        settings: Some(&CreateOptions {
            format: Format::Seven,
            ..CreateOptions::default()
        }),
    }
    .execute(c)?;
    Ok(())
}

fn seven_managed(tmp: &Stage, a: &Archive, manage: &Manage, out: &Path, c: &Control) -> Result<()> {
    if manage.names.len() != a.entries.len() {
        return Err(Error::msg(Code::Internal, "update.verify"));
    }
    let mut files = Vec::with_capacity(a.entries.len());
    for (entry, name) in a.entries.iter().zip(&manage.names) {
        c.check()?;
        let Some(path) = name else {
            continue;
        };
        files.push(FileItem {
            path: path.clone(),
            size: entry.size.unwrap_or(0),
            dir: entry.dir(),
            index: entry.index,
            ..FileItem::default()
        });
    }
    Run {
        mode: Mode::Retain,
        format: a.format,
        parts: &a.parts,
        stamps: &a.stamps,
        items: &files,
        test_entries: &[],
        output: Some(out),
        stage: Some(tmp),
        password: None,
        settings: None,
    }
    .execute(c)?;
    Ok(())
}
