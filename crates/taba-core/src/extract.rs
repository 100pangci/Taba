mod members;
mod smart;
use crate::{
    engine::{FileItem, Mode, Run},
    *,
};
pub use members::{MemberPlan, MemberPolicy};
use sha2::{Digest, Sha256};
pub use smart::SmartPlan;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Selection {
    pub base: String,
    pub entries: Vec<String>,
}
impl Selection {
    pub fn all() -> Self {
        Self {
            base: String::new(),
            entries: Vec::new(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Mapping {
    pub index: u32,
    pub output: String,
}
pub fn validate_index(archive: &Archive) -> Result<()> {
    check_index(archive, None)
}
pub fn validate_index_with_control(archive: &Archive, c: &Control) -> Result<()> {
    check_index(archive, Some(c))
}
pub(crate) fn check_index(archive: &Archive, control: Option<&Control>) -> Result<()> {
    check_paths(
        archive.entries.iter().map(|e| (e, e.path.as_str())),
        control,
    )
}
fn check_paths<'a>(
    entries: impl Iterator<Item = (&'a Entry, &'a str)>,
    control: Option<&Control>,
) -> Result<()> {
    let mut budget = IndexBudget::default();
    use std::hash::{BuildHasher, RandomState};
    // Keep the original spelling borrowed. Hash collisions must still
    // compare the full canonical key before applying ambiguity rules.
    let hashes = RandomState::new();
    let mut paths =
        hashbrown::HashTable::<(&str, bool, bool)>::with_capacity(entries.size_hint().0);
    for (e, output) in entries {
        if e.index.is_multiple_of(256)
            && let Some(c) = control
        {
            c.check()?;
        }
        IndexBudget::path_depth(output)?;
        if e.link {
            return Err(Error::msg(Code::UnsafePath, "extract.link").at(output));
        }
        relative(output)?;
        let mut name = output;
        let mut exact = true;
        while !name.is_empty() {
            let dir = !exact || e.dir();
            let k = key(name);
            let hash = hashes.hash_one(&k);
            if let Some((previous, was_dir, explicit)) =
                paths.find_mut(hash, |&(prior, _, _)| prior == name || key(prior) == k)
            {
                if *previous != name || *was_dir != dir || (exact && *explicit) {
                    return Err(Error::msg(Code::Ambiguous, "extract.ambiguity").at(name));
                }
                *explicit |= exact;
                break;
            }
            budget.charge(k.len())?;
            paths.insert_unique(hash, (name, dir, exact), |&(prior, _, _)| {
                hashes.hash_one(key(prior))
            });
            name = parent_entry(name);
            exact = false;
        }
    }
    Ok(())
}
pub(crate) fn ambiguous_names(a: &Archive, c: &Control) -> Result<HashSet<String>> {
    let mut names = HashMap::new();
    let mut bad = HashSet::new();
    let mut budget = IndexBudget::default();
    for entry in &a.entries {
        c.check()?;
        if entry.link {
            bad.insert(key(&entry.path));
        }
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

/// A safe file can be requested explicitly from an installer that also
/// contains links or repeated private resources. Never relax a whole-tree
/// request, or silently filter a problematic member out of a selection.
fn check_scope(a: &Archive, s: &Selection, c: Option<&Control>) -> Result<()> {
    let Err(original) = check_index(a, c) else {
        return Ok(());
    };
    if s.entries.is_empty() || !matches!(original.code, Code::Ambiguous | Code::UnsafePath) {
        return Err(original);
    }
    let local = Control::default();
    let ambiguous = ambiguous_names(a, c.unwrap_or(&local))?;
    let mut problem = None;
    visit_selection(a, s, c, |id, _| {
        if problem.is_some() {
            return;
        }
        let entry = &a.entries[id as usize];
        if entry.link || relative(&entry.path).is_err() {
            problem = Some(Error::msg(Code::UnsafePath, "extract.link").at(&entry.path));
            return;
        }
        let mut path = entry.path.as_str();
        while !path.is_empty() {
            if ambiguous.contains(&key(path)) {
                problem = Some(Error::msg(Code::Ambiguous, "extract.ambiguity").at(path));
                return;
            }
            path = parent_entry(path);
        }
    })?;
    problem.map_or(Ok(()), Err)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MappingSummary {
    pub count: usize,
    pub examples: Vec<String>,
}
impl MappingSummary {
    pub(crate) fn all(a: &Archive) -> Self {
        Self {
            count: a.entries.len(),
            examples: a.entries.iter().take(3).map(|e| e.path.clone()).collect(),
        }
    }
}
/// The catalog is validated when opened. Re-use that validation for this
/// read-only preview and repeat all checks immediately before extraction.
pub fn mapping_summary(archive: &Archive, selection: &Selection) -> Result<MappingSummary> {
    summarize(archive, selection, None)
}
pub fn mapping_summary_with_control(
    archive: &Archive,
    selection: &Selection,
    c: &Control,
) -> Result<MappingSummary> {
    summarize(archive, selection, Some(c))
}
fn summarize(
    archive: &Archive,
    selection: &Selection,
    control: Option<&Control>,
) -> Result<MappingSummary> {
    if let Some(c) = control {
        c.check()?;
    }
    if selection.entries.is_empty() && selection.base.is_empty() {
        return Ok(MappingSummary::all(archive));
    }
    check_scope(archive, selection, control)?;
    let mut summary = MappingSummary::default();
    visit_selection(archive, selection, control, |_, path| {
        summary.count += 1;
        if summary.examples.len() < 3 {
            summary.examples.push(path.to_owned())
        }
    })?;
    Ok(summary)
}
pub fn mapping(archive: &Archive, selection: &Selection) -> Result<Vec<Mapping>> {
    map_with_control(archive, selection, None)
}
pub(crate) fn map_with_control(
    archive: &Archive,
    selection: &Selection,
    c: Option<&Control>,
) -> Result<Vec<Mapping>> {
    check_scope(archive, selection, c)?;
    let mut mapped = Vec::new();
    visit_selection(archive, selection, c, |index, path| {
        mapped.push(Mapping {
            index,
            output: path.to_owned(),
        })
    })?;
    Ok(mapped)
}
pub(crate) fn visit_selection(
    archive: &Archive,
    selection: &Selection,
    control: Option<&Control>,
    mut visit: impl FnMut(u32, &str),
) -> Result<()> {
    let base = if selection.base.is_empty() {
        String::new()
    } else {
        relative(&selection.base)?
    };
    let mut selected = HashSet::with_capacity(selection.entries.len());
    for (index, path) in selection.entries.iter().enumerate() {
        if index % 256 == 0
            && let Some(c) = control
        {
            c.check()?;
        }
        selected.insert(relative(path)?);
    }
    let mut found = HashSet::new();
    let mut valid_base = base.is_empty();
    for e in &archive.entries {
        if e.index.is_multiple_of(256)
            && let Some(c) = control
        {
            c.check()?;
        }
        if e.path == base && e.dir() {
            valid_base = true;
            continue;
        }
        if !is_below(&e.path, &base) {
            continue;
        }
        valid_base = true;
        let rel = if base.is_empty() {
            e.path.as_str()
        } else {
            &e.path[base.len() + 1..]
        };
        let mut path = rel;
        let mut chosen = selected.is_empty();
        while !path.is_empty() && !selected.is_empty() {
            if selected.contains(path) {
                found.insert(path);
                chosen = true;
            }
            path = parent_entry(path);
        }
        if chosen {
            visit(e.index, rel)
        }
    }
    if !valid_base {
        return Err(Error::msg(Code::MissingEntry, "extract.base").at(base));
    }
    if let Some(missing) = selected.iter().find(|p| !found.contains(p.as_str())) {
        return Err(Error::msg(Code::MissingEntry, "extract.relative").at(missing));
    }
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ExtractRequest {
    pub selection: Selection,
    pub dest: PathBuf,
    pub conflict: Conflict,
}
pub(crate) fn hash(path: &Path, c: &Control) -> Result<[u8; 32]> {
    let file = File::open(path).map_err(|e| Error::io(e, path))?;
    hash_open(&file, c)
}
pub(crate) fn hash_open(mut file: &File, c: &Control) -> Result<[u8; 32]> {
    let mut h = Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    loop {
        c.check()?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().into())
}
#[cfg(not(target_os = "linux"))]
pub(crate) fn place_new(from: &Path, to: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use crate::paths::win_path as wide;
        use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};

        if unsafe {
            MoveFileExW(
                wide(from).as_ptr(),
                wide(to).as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            let err = std::io::Error::last_os_error();
            if to.exists() {
                return Err(Error::conflict(to));
            }
            return Err(Error::io(err, to));
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        fs::hard_link(from, to).map_err(|e| Error::io(e, to))?;
    }
    Ok(())
}
/// Pin the original without becoming a writer. On Windows deny in-place
/// writes while allowing ReplaceFileW to detach the named file.
pub(crate) fn read_for_replacement(to: &Path, before: &Stamp) -> Result<File> {
    #[cfg(target_os = "linux")]
    let file = {
        use std::os::fd::AsRawFd;
        if before.readonly {
            return Err(Error::msg(Code::ReadOnly, "extract.readonly").at(to));
        }
        let file = linux::open(to, libc::O_RDONLY | libc::O_NONBLOCK)?;
        if file.metadata()?.permissions().readonly() {
            return Err(Error::msg(Code::ReadOnly, "extract.readonly").at(to));
        }
        // Opening for write, even momentarily, can break the read lease
        // of a different Taba process publishing this same inode. Check
        // effective access on the pinned file before taking the lock.
        // SAFETY: file owns a live fd and the empty path is NUL-terminated.
        if unsafe {
            libc::faccessat(
                file.as_raw_fd(),
                c"".as_ptr(),
                libc::W_OK,
                libc::AT_EMPTY_PATH | libc::AT_EACCESS,
            )
        } != 0
        {
            let err = std::io::Error::last_os_error();
            if !matches!(err.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS)) {
                return Err(Error::io(err, to));
            }
            // Older kernels without AT_EMPTY_PATH still support access
            // through the same pinned descriptor, never a second pathname.
            let fd = std::ffi::CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))
                .expect("numeric descriptor");
            // SAFETY: both the descriptor and pathname remain live.
            if unsafe { libc::faccessat(libc::AT_FDCWD, fd.as_ptr(), libc::W_OK, libc::AT_EACCESS) }
                != 0
            {
                return Err(Error::io(std::io::Error::last_os_error(), to));
            }
        }
        file
    };
    #[cfg(not(target_os = "linux"))]
    let file = {
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::*;
            options
                .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        options.open(to).map_err(|e| Error::io(e, to))?
    };
    if file_identity(&file, to)? != before.id {
        return Err(Error::conflict(to));
    }
    Ok(file)
}
/// A verified rollback can change ctime even when it returns the exact
/// original. Only the exchange that proved this may authorize a retry.
pub(crate) struct ArchiveSwap {
    digest: [u8; 32],
    pub restored: std::cell::Cell<Option<Stamp>>,
}

impl ArchiveSwap {
    pub(crate) fn new(digest: [u8; 32]) -> Self {
        Self {
            digest,
            restored: Default::default(),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Prior<'a> {
    File([u8; 32]),
    Archive(&'a ArchiveSwap),
}

impl Prior<'_> {
    pub(crate) fn digest(self) -> [u8; 32] {
        match self {
            Self::File(digest) => digest,
            Self::Archive(swap) => swap.digest,
        }
    }
}
pub(crate) fn replace(
    from: &Path,
    to: &Path,
    before: &Stamp,
    saved: &Path,
    prior: Prior<'_>,
    #[cfg(target_os = "linux")] verified: &File,
    #[cfg(target_os = "linux")] rolled_back: &mut Option<Stamp>,
) -> Result<Stamp> {
    // Cooperating writers acquire this lock before the final stamp check.
    let lease = read_for_replacement(to, before)?;
    lease.try_lock().map_err(|_| Error::conflict(to))?;
    if stamp(to)? != *before {
        return Err(Error::conflict(to));
    }
    #[cfg(windows)]
    {
        use crate::paths::win_path as wide;
        use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

        if hash_open(&lease, &Control::default())? != prior.digest() || stamp(to)? != *before {
            return Err(Error::conflict(to));
        }
        if unsafe {
            ReplaceFileW(
                wide(to).as_ptr(),
                wide(from).as_ptr(),
                wide(saved).as_ptr(),
                0,
                std::ptr::null(),
                std::ptr::null(),
            )
        } == 0
        {
            let e = std::io::Error::last_os_error();
            if saved.exists() && !to.exists() {
                place_new(saved, to)?;
            }
            return Err(Error::io(e, to));
        }
        let backup = stamp(saved)?;
        if backup.id != before.id {
            return Err(Error::msg(Code::Changed, "extract.recovery").at(to));
        }
        Ok(backup)
    }
    #[cfg(target_os = "linux")]
    {
        // Only the elected writer probes actual write access. Rename
        // checks the parent, not the permissions on the original itself.
        // Close the writable handle before checking for other writers.
        {
            let probe = linux::open(to, libc::O_RDWR | libc::O_NONBLOCK)?;
            if file_identity(&probe, to)? != before.id {
                return Err(Error::conflict(to));
            }
        }
        let old = linux::Swap {
            before,
            saved,
            rolled_back,
            prior,
            lease: &lease,
        };
        linux::publish(from, to, verified, Some(old), None)?.ok_or_else(|| Error::conflict(to))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    Err(Error::msg(Code::Unsupported, "extract.platform"))
}
fn conflict_detail(
    path: &Path,
    archive: &Archive,
    rel: &str,
    e: Option<&Entry>,
    m: &fs::Metadata,
    dir: bool,
) -> Collision {
    let describe = |is_dir: bool, n: Option<u64>, t: Option<u64>| {
        let time = t.map(timestamp).unwrap_or_else(|| "–".into());
        if is_dir {
            CollisionInfo::Folder(time)
        } else {
            let bytes = n.map(size).unwrap_or_else(|| "–".into());
            CollisionInfo::Text(format!("{bytes}  {time}"))
        }
    };
    Collision {
        path: path.display().to_string(),
        source: format!(
            "{} » /{}",
            archive.logical_name(),
            e.map_or(rel, |e| e.path.as_str())
        ),
        incoming: describe(dir, e.and_then(|v| v.size), e.and_then(|v| v.modified)),
        existing: describe(m.is_dir(), Some(m.len()), modified(m)),
        type_mismatch: dir != m.is_dir(),
    }
}
/// A manual rename is always relative to the conflicting file's directory.
pub fn rename_destination(path: &Path, name: &str, c: &Control) -> Result<PathBuf> {
    validate_component(name)?;
    let target = path.with_file_name(name);
    c.check()?;
    if existing(&target)?.is_some() || casefold_sibling(&target, c)?.is_some() {
        return Err(Error::conflict(target));
    }
    Ok(target)
}
fn unique(path: &Path, used: &HashSet<String>, c: &Control) -> Result<PathBuf> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    for n in 1..=100000 {
        if n % 32 == 0 {
            c.check()?;
        }
        let p = path.with_file_name(format!("{stem} ({n}){ext}"));
        if !used.contains(&key(&p.to_string_lossy()))
            && existing(&p)?.is_none()
            && casefold_sibling(&p, c)?.is_none()
        {
            return Ok(p);
        }
    }
    Err(Error::conflict(path))
}
struct Delivery {
    id: Option<u32>,
    out: PathBuf,
    relative: String,
    old: Option<Stamp>,
    dir: bool,
    rename: Option<String>,
    #[cfg(target_os = "linux")]
    directory_id: Option<u128>,
}
impl Delivery {
    // A later prompt or a long staging pass can invalidate earlier decisions.
    // Check the full set before publishing anything, then check per operation
    // again at the point of the actual no-replace move or authorized swap.
    fn recheck(&self) -> Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(id) = self.directory_id
            && stamp(&self.out)?.id != id
        {
            return Err(Error::msg(Code::Changed, "extract.directory").at(&self.out));
        }
        let compatible = match (&self.old, existing(&self.out)?) {
            (None, None) => true,
            (None, Some(meta)) => self.dir && meta.is_dir(),
            (Some(before), Some(meta)) if meta.is_file() => stamp(&self.out)? == *before,
            _ => false,
        };
        if !compatible {
            return Err(Error::conflict(&self.out));
        }
        Ok(())
    }
}
fn resolve(
    archive: &Archive,
    root: &Path,
    mapped: &[Mapping],
    policy: Conflict,
    c: &Control,
    report: &mut Report,
) -> Result<Vec<Delivery>> {
    let mut paths = BTreeMap::<String, Option<u32>>::new();
    for (i, m) in mapped.iter().enumerate() {
        if i % 256 == 0 {
            c.check()?;
        }
        let mut parent = parent_entry(&m.output);
        while !parent.is_empty() {
            if paths.contains_key(parent) {
                break;
            }
            paths.insert(parent.into(), None);
            parent = parent_entry(parent);
        }
        paths.insert(m.output.clone(), Some(m.index));
    }
    let mut used = HashSet::with_capacity(paths.len());
    for (i, v) in paths.keys().enumerate() {
        if i % 256 == 0 {
            c.check()?;
        }
        used.insert(key(&root.join(v).to_string_lossy()));
    }
    let mut folders = HashMap::<String, Option<PathBuf>>::new();
    folders.insert(String::new(), Some(root.to_owned()));
    let mut policies = [policy; 2];
    let mut result = Vec::new();
    for (rel, id) in paths {
        c.check()?;
        let e = id.map(|i| &archive.entries[i as usize]);
        let dir = e.is_none_or(Entry::dir);
        let Some(parent) = folders.get(parent_entry(&rel)).and_then(|v| v.as_ref()) else {
            if id.is_some() {
                report.skipped.push(rel)
            }
            continue;
        };
        let mut out = parent.join(leaf(&rel));
        let mut old = None;
        if let Some(m) = existing(&out)?
            && !(dir && m.is_dir())
        {
            let mixed = dir != m.is_dir();
            let group = usize::from(mixed);
            // The decision applies only to the object shown to the user, even
            // if another process changes it while the question is open.
            let (m, observed) = if mixed {
                (m, None)
            } else {
                let (current, identity) = crate::paths::stamped_metadata(&out)?;
                if !current.is_file() {
                    return Err(Error::conflict(&out));
                }
                (current, Some(identity))
            };
            let mut action = policies[group];
            let mut manual = None;
            if action == Conflict::Ask {
                let (p, all, name) =
                    c.ask_file(conflict_detail(&out, archive, &rel, e, &m, dir))?;
                action = p;
                manual = name;
                if all {
                    policies[group] = p;
                }
            }
            if action == Conflict::Newer {
                let incoming = e.and_then(|entry| entry.modified);
                let current = observed.as_ref().and_then(|s| s.modified);
                action = if !mixed && incoming.zip(current).is_some_and(|(a, b)| a > b) {
                    Conflict::Overwrite
                } else {
                    Conflict::Skip
                };
            }
            match action {
                Conflict::Skip => {
                    if id.is_some() {
                        report.skipped.push(rel);
                    }
                    continue;
                }
                Conflict::Rename => {
                    out = if let Some(name) = manual {
                        let target = rename_destination(&out, &name, c)?;
                        if used.contains(&key(&target.to_string_lossy())) {
                            return Err(Error::conflict(target));
                        }
                        target
                    } else {
                        unique(&out, &used, c)?
                    };
                }
                Conflict::Overwrite if !mixed => {
                    let s = observed.ok_or_else(|| Error::conflict(&out))?;
                    if stamp(&out)? != s {
                        return Err(Error::conflict(&out));
                    }
                    if archive.stamps.iter().any(|v| v.id == s.id && v.id != 0) {
                        return Err(Error::msg(Code::UnsafePath, "extract.self").at(out));
                    }
                    if s.readonly {
                        return Err(Error::msg(Code::ReadOnly, "extract.rename").at(out));
                    }
                    old = Some(s);
                }
                _ => return Err(Error::conflict(out)),
            }
        }
        if dir {
            folders.insert(rel.clone(), Some(out.clone()));
        }
        used.insert(key(&out.to_string_lossy()));
        let relative = out
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let rename = (relative != rel).then_some(rel);
        result.push(Delivery {
            #[cfg(target_os = "linux")]
            directory_id: if dir && existing(&out)?.is_some() {
                Some(stamp(&out)?.id)
            } else {
                None
            },
            id,
            out,
            relative,
            old,
            dir,
            rename,
        });
    }
    Ok(result)
}
pub(crate) fn unpack(
    archive: &Archive,
    ids: &[u32],
    stage: &Stage,
    password: Option<&str>,
    c: &Control,
) -> Result<()> {
    unpack_with(archive, ids, stage, password, c, false)
}
pub(crate) fn unpack_with(
    archive: &Archive,
    ids: &[u32],
    stage: &Stage,
    password: Option<&str>,
    c: &Control,
    salvage: bool,
) -> Result<()> {
    let mut items = Vec::new();
    let mut unknown = Vec::new();
    let mut total = 0_u64;
    for (i, &id) in ids.iter().enumerate() {
        if i % 256 == 0 {
            c.check()?;
        }
        let e = &archive.entries[id as usize];
        if e.dir() {
            continue;
        }
        let bytes = match e.size {
            Some(bytes) => bytes,
            None if archive.format == Format::Nsis && !salvage => {
                unknown.push(items.len());
                0
            }
            None => return Err(Error::msg(Code::Limit, "extract.unknown").at(&e.path)),
        };
        total = total
            .checked_add(bytes)
            .filter(|v| *v <= 1_u64 << 40)
            .ok_or_else(|| Error::msg(Code::Limit, "extract.limit").at(&archive.path))?;
        items.push(FileItem {
            index: id,
            dir: false,
            path: e.path.clone(),
            size: bytes,
            disk: stage.path().join(id.to_string()),
            mtime: e.modified.unwrap_or(0),
            source_id: 0,
            source_change: None,
        });
    }
    if items.is_empty() {
        return Ok(());
    }
    check_space(stage.path(), total)?;
    if !unknown.is_empty() {
        let available = stage.reserve(None)?;
        let limit = available.saturating_sub(total) / unknown.len() as u64;
        if limit == 0 {
            return Err(Error::msg(Code::Limit, "extract.unknown"));
        }
        for &index in &unknown {
            items[index].size = limit;
        }
    }
    items.sort_unstable_by_key(|v| v.index);
    archive.check_source_with(c)?;
    c.begin("stage.extract", unknown.is_empty().then_some(total))?;
    Run {
        mode: if salvage {
            Mode::SalvageExtract
        } else {
            Mode::Extract
        },
        format: archive.format,
        parts: archive.sdk_parts().0,
        stamps: archive.sdk_parts().1,
        test_entries: &archive.entries,
        items: &items,
        password,
        output: None,
        stage: Some(stage),
        settings: None,
    }
    .execute(c)?;
    for it in &items {
        c.check()?;
        let owned = stage.open_owned(&it.disk, it.mtime > 0)?;
        let m = owned.metadata().map_err(|e| Error::io(e, &it.disk))?;
        let known = archive.entries[it.index as usize].size;
        if !m.is_file() || m.len() > it.size || known.is_some_and(|len| len != m.len()) {
            return Err(Error::msg(Code::Corrupt, "extract.length").at(&it.path));
        }
        if known.is_none() {
            total = total
                .checked_add(m.len())
                .ok_or_else(|| Error::msg(Code::Limit, "extract.limit"))?;
        }
        if it.mtime > 0 {
            let time = filetime::FileTime::from_unix_time(
                (it.mtime / 10000000) as i64 - 11644473600,
                ((it.mtime % 10000000) * 100) as u32,
            );
            owned.set_modified(time.into())?;
        }
        drop(owned);
        stage.seal(&it.disk)?;
    }
    if !unknown.is_empty() {
        stage.measured(total)?;
    }
    archive.check_source_with(c)
}
pub fn extract(
    archive: &Archive,
    req: &ExtractRequest,
    password: Option<&str>,
    c: &Control,
) -> Result<Report> {
    extract_with_policy(archive, req, None, password, c)
}
pub fn extract_with_policy(
    archive: &Archive,
    req: &ExtractRequest,
    policy: Option<MemberPolicy>,
    password: Option<&str>,
    c: &Control,
) -> Result<Report> {
    c.begin("stage.mapping", None)?;
    let mut report = Report {
        warnings: archive.warnings,
        ..Default::default()
    };
    let mapped = if let Some(policy) = policy {
        if req.selection != Selection::all() {
            return Err(Error::option("extract.policy_scope"));
        }
        let plan = policy.plan(archive, c)?;
        report.skipped = plan
            .skipped
            .into_iter()
            .map(|e| format!("#{} {}", e.index, e.path))
            .collect();
        plan.mapped
    } else {
        map_with_control(archive, &req.selection, Some(c))?
    };
    extract_mapped(
        archive,
        req,
        Extraction {
            mapped: &mapped,
            policy,
            report,
            require_new_root: false,
        },
        password,
        c,
    )
}

fn casefold_sibling(root: &Path, c: &Control) -> Result<Option<PathBuf>> {
    let parent = root.parent().ok_or_else(|| Error::option("paths.parent"))?;
    let name = root
        .file_name()
        .ok_or_else(|| Error::option("paths.parent"))?;
    let folded = key(&name.to_string_lossy());
    for (index, entry) in fs::read_dir(parent)
        .map_err(|error| Error::io(error, parent))?
        .enumerate()
    {
        if index % 128 == 0 {
            c.check()?;
        }
        let entry = entry.map_err(|error| Error::io(error, parent))?;
        let candidate = entry.path();
        if candidate != root && key(&entry.file_name().to_string_lossy()) == folded {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

#[cfg(target_os = "linux")]
fn remove_new_root(root: &Path, guard: &DirGuard) -> Result<()> {
    let id = file_identity(guard.leaf(), root)?;
    crate::paths::linux::remove(root, id, true)
}

#[cfg(target_os = "linux")]
fn verify_smart_root(root: &Path, guard: &DirGuard, c: &Control) -> Result<()> {
    if !guard.created_leaf {
        return Err(Error::conflict(root));
    }
    match casefold_sibling(root, c) {
        Ok(Some(sibling)) => {
            remove_new_root(root, guard)?;
            Err(Error::conflict(sibling))
        }
        Ok(None) => Ok(()),
        Err(error) => {
            remove_new_root(root, guard)?;
            Err(error)
        }
    }
}

struct Extraction<'a> {
    mapped: &'a [Mapping],
    policy: Option<MemberPolicy>,
    report: Report,
    require_new_root: bool,
}

fn extract_mapped(
    archive: &Archive,
    req: &ExtractRequest,
    extraction: Extraction<'_>,
    password: Option<&str>,
    c: &Control,
) -> Result<Report> {
    let Extraction {
        mapped,
        policy,
        mut report,
        require_new_root,
    } = extraction;
    check_paths(
        mapped
            .iter()
            .map(|m| (&archive.entries[m.index as usize], m.output.as_str())),
        Some(c),
    )?;
    if password.is_none()
        && (archive.header_encrypted
            || mapped
                .iter()
                .any(|m| archive.entries[m.index as usize].encrypted))
    {
        return Err(Error::msg(Code::PasswordRequired, "extract.password").at(&archive.path));
    }
    let root = normal(&req.dest)?;
    #[cfg(any(windows, target_os = "linux"))]
    let _reservation = crate::queue::reserve(&root, c)?;
    archive.check_source_with(c)?;
    let base = nearest(&root)?;
    let _guard = DirGuard::take(&base, false)?;
    // A pending decision may follow successful skips. Carry those decisions
    // into all later error paths, including preflight and staging cancellation.
    let prior_skips = report.skipped.len();
    let mut planned = None;
    let result = (|| {
        let output = resolve(archive, &root, mapped, req.conflict, c, &mut report)?;
        let output = planned.insert(output);
        let ids = output.iter().filter_map(|v| v.id).collect::<Vec<_>>();
        #[cfg(target_os = "linux")]
        _guard.verify(&base)?;
        Stage::write(&base, |stage| {
            unpack(archive, &ids, stage, password, c)?;
            c.begin("stage.recheck", Some(output.len() as u64))?;
            for (pos, d) in output.iter().enumerate() {
                c.update(|p| {
                    p.item.clone_from(&d.relative);
                    p.done = pos as u64;
                    p.items = pos as u64;
                })?;
                if let Err(e) = d.recheck() {
                    report.failed.push(d.relative.clone());
                    return Err(e);
                }
            }
            c.begin("stage.file", Some(output.len() as u64))?;
            c.check()?;
            archive.check_source_with(c)?;
            #[cfg(target_os = "linux")]
            _guard.verify(&base)?;
            let _root_guard = DirGuard::take(&root, true)?;
            if require_new_root {
                if !_root_guard.created_leaf {
                    return Err(Error::conflict(&root));
                }
                #[cfg(target_os = "linux")]
                verify_smart_root(&root, &_root_guard, c)?;
            }
            for (pos, d) in output.iter().enumerate() {
                let backup = stage.path().join(format!("saved-{pos}"));
                let mut action = || -> Result<()> {
                    c.update(|p| {
                        p.item = d.relative.clone();
                        p.done = pos as u64;
                        p.items = pos as u64;
                    })?;
                    #[cfg(target_os = "linux")]
                    _root_guard.verify(&root)?;
                    if d.dir {
                        let directory = DirGuard::take(&d.out, true)?;
                        if d.id.is_none() && directory.created_leaf {
                            report.created_parents.push(d.relative.clone());
                        }
                    } else {
                        let _parents = DirGuard::take(d.out.parent().unwrap(), false)?;
                        let temp = stage.path().join(d.id.unwrap().to_string());
                        if let Some(old) = &d.old {
                            let digest = source_digest(&d.out, old, c)?;
                            stage.swap(&temp, &d.out, old, &backup, Prior::File(digest))?;
                        } else {
                            stage.publish_to(&temp, &d.out, Some(&_parents))?;
                        }
                    }
                    Ok(())
                };
                if let Err(err) = action() {
                    if err.code != Code::Cancelled {
                        report.failed.push(d.relative.clone());
                    }
                    return Err(err);
                }
                if d.id.is_some() {
                    report.completed.push(d.relative.clone());
                    if let Some(id) = d.id
                        && policy.is_some()
                        && archive.entries[id as usize].path != d.relative
                    {
                        report.renamed.push((
                            format!("#{id} {}", archive.entries[id as usize].path),
                            d.relative.clone(),
                        ));
                    } else if let Some(from) = &d.rename {
                        report.renamed.push((from.clone(), d.relative.clone()));
                    }
                }
            }
            Ok(std::mem::take(&mut report))
        })
    })();
    result.map_err(|mut err| {
        if err.code == Code::Cancelled {
            // Delivery is ordered. Implicit parent creation does not consume
            // an archive member, and a renamed output still consumes one.
            err.unprocessed = if let Some(output) = planned {
                output
                    .into_iter()
                    .filter(|d| d.id.is_some())
                    .skip(report.completed.len())
                    .map(|d| d.relative)
                    .collect()
            } else {
                let skipped = report.skipped[prior_skips..].iter().collect::<HashSet<_>>();
                mapped
                    .iter()
                    .filter(|m| !skipped.contains(&m.output))
                    .map(|m| m.output.clone())
                    .collect()
            };
        }
        if err.partial.is_none()
            && (report.has_output() || !report.skipped.is_empty() || !report.failed.is_empty())
        {
            err.partial = Some(Box::new(report));
        }
        err.space_at(&root)
    })
}

#[cfg(all(test, target_os = "linux"))]
mod smart_root_tests {
    use super::*;

    #[test]
    fn casefolded_sibling_removes_the_new_root_before_delivery() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path();
        let root = parent.join("game");
        let guard = DirGuard::take(&root, true).unwrap();
        assert!(guard.created_leaf);
        fs::create_dir(parent.join("Game")).unwrap();

        assert_eq!(
            verify_smart_root(&root, &guard, &Control::default())
                .unwrap_err()
                .code,
            Code::Conflict
        );
        assert!(!root.exists());
        assert!(parent.join("Game").is_dir());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod progress_tests {
    use super::*;

    #[test]
    fn real_zip_callbacks_report_compressed_and_extracted_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("sample.bin");
        let archive_path = temp.path().join("sample.zip");
        let destination = temp.path().join("out");
        let contents = (0..1_048_576)
            .map(|index| (index * 31) as u8)
            .collect::<Vec<_>>();
        fs::write(&source, &contents).unwrap();

        let create_control = Control::default();
        create(
            &archive_path,
            std::slice::from_ref(&source),
            &CreateOptions {
                format: Format::Zip,
                level: Level::Store,
                ..Default::default()
            },
            &create_control,
        )
        .unwrap();
        let created = create_control.snapshot();
        let archive_size = fs::metadata(&archive_path).unwrap().len();
        assert_eq!(created.output_bytes, Some(archive_size));
        assert!(
            created
                .input_bytes
                .is_some_and(|bytes| bytes >= contents.len() as u64)
        );
        let ratio = created.compression_ratio.unwrap();
        let expected_ratio = archive_size as f64 / created.input_bytes.unwrap() as f64 * 100.0;
        assert!(
            (ratio - expected_ratio).abs() < 0.0001,
            "ratio {ratio}, expected {expected_ratio} from input {:?} and output {:?}",
            created.input_bytes,
            created.output_bytes
        );

        let archive = list(&archive_path, None, &Control::default()).unwrap();
        let extract_control = Control::default();
        extract(
            &archive,
            &ExtractRequest {
                selection: Selection::all(),
                dest: destination.clone(),
                conflict: Conflict::Fail,
            },
            None,
            &extract_control,
        )
        .unwrap();

        let extracted = extract_control.snapshot();
        assert_eq!(extracted.output_bytes, Some(contents.len() as u64));
        assert!(extracted.input_bytes.is_some_and(|bytes| bytes > 0));
        assert_eq!(fs::read(destination.join("sample.bin")).unwrap(), contents);
    }
}
