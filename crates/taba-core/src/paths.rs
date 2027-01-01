#[cfg(target_os = "linux")]
pub(crate) mod directories;
use crate::*;
use std::{
    fs::{self, File, Metadata},
    io::Read,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub fn filetime_value(t: SystemTime) -> u64 {
    let n = filetime::FileTime::from_system_time(t);
    ((n.unix_seconds() + 11_644_473_600).max(0) as u64) * 10_000_000
        + u64::from(n.nanoseconds()) / 100
}
pub fn modified(m: &Metadata) -> Option<u64> {
    m.modified().ok().map(filetime_value)
}
pub fn reparse(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}
/// Normalize only after checking the spelling supplied by the caller. Win32
/// removes trailing spaces and dots during absolute path resolution.
pub fn normal(p: &Path) -> Result<PathBuf> {
    if p.as_os_str().is_empty() {
        return Err(Error::option("paths.empty"));
    }
    #[cfg(windows)]
    for part in p.components() {
        use std::path::{Component, Prefix};
        match part {
            Component::Prefix(pre)
                if matches!(pre.kind(), Prefix::DeviceNS(_) | Prefix::Verbatim(_)) =>
            {
                return Err(unsafe_name(p));
            }
            Component::Normal(s) => validate_component(s.to_str().ok_or_else(|| unsafe_name(p))?)
                .map_err(|_| unsafe_name(p))?,
            _ => (),
        }
    }
    let p = std::path::absolute(p).map_err(|e| Error::io(e, p))?;
    if p.to_str().is_none() {
        return Err(Error::msg(Code::UnsafePath, "paths.unicode").at(p));
    }
    Ok(p)
}
#[cfg(windows)]
pub(crate) fn win_path(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let s = p.as_os_str().to_string_lossy().replace('/', r"\");
    let path = if s.starts_with(r"\\?\") || !p.is_absolute() {
        s
    } else if let Some(tail) = s.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{tail}")
    } else {
        format!(r"\\?\{s}")
    };
    std::ffi::OsStr::new(&path)
        .encode_wide()
        .chain([0])
        .collect()
}
pub fn is_volume(p: &Path) -> bool {
    p.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.len() >= 3 && s.bytes().all(|b| b.is_ascii_digit()))
}
pub(crate) fn volumes(path: &Path, c: &Control) -> Result<Vec<PathBuf>> {
    if let Some(group) = crate::rar_group::group(path, c)? {
        return Ok(group);
    }
    if !is_volume(path) {
        return Ok(vec![path.to_owned()]);
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if !stem.to_lowercase().ends_with(".7z") {
        return Err(Error::msg(Code::Unsupported, "paths.numeric").at(path));
    }
    let mut max = 0;
    let mut indexed = std::collections::BTreeMap::new();
    let parent = path
        .parent()
        .ok_or_else(|| Error::option("paths.location"))?;
    for (n, f) in fs::read_dir(parent)
        .map_err(|e| Error::io(e, parent))?
        .enumerate()
    {
        if n % 128 == 0 {
            c.check()?;
        }
        let name = f?.file_name();
        let Some((base, n)) = name.to_str().and_then(|s| s.rsplit_once('.')) else {
            continue;
        };
        if key(base) != key(stem) || n.len() < 3 || !n.bytes().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let i = n.parse::<u32>().unwrap_or(u32::MAX);
        if i == 0 || i > 4096 || format!("{i:03}") != n {
            return Err(Error::msg(Code::Ambiguous, "paths.number").at(path));
        }
        if indexed.insert(i, parent.join(name)).is_some() {
            return Err(Error::msg(Code::Ambiguous, "paths.duplicate").at(path));
        }
        max = max.max(i);
    }
    let mut files = Vec::new();
    let mut bytes = 0u64;
    for i in 1..=max.max(1) {
        c.check()?;
        let name = indexed.remove(&i).ok_or_else(|| {
            Error::msg(Code::MissingVolume, "paths.missing")
                .at(path.with_extension(format!("{i:03}")))
        })?;
        let m = fs::symlink_metadata(&name).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Error::msg(Code::MissingVolume, "paths.group").at(&name)
            } else {
                Error::io(e, &name)
            }
        })?;
        if reparse(&m) || !m.is_file() {
            return Err(unsafe_name(&name));
        }
        bytes = bytes
            .checked_add(m.len())
            .ok_or_else(|| Error::msg(Code::Limit, "paths.large"))?;
        files.push(name);
    }
    let mut start = [0u8; 32];
    #[cfg(target_os = "linux")]
    let mut head = linux::open(&files[0], libc::O_RDONLY | libc::O_NONBLOCK)?;
    #[cfg(not(target_os = "linux"))]
    let mut head = File::open(&files[0])?;
    if head.read_exact(&mut start).is_ok() && start.starts_with(b"7z\xbc\xaf\x27\x1c") {
        let want = 32u64
            .saturating_add(u64::from_le_bytes(start[12..20].try_into().unwrap()))
            .saturating_add(u64::from_le_bytes(start[20..28].try_into().unwrap()));
        if want > bytes {
            return Err(Error::msg(Code::MissingVolume, "paths.incomplete")
                .at(path.with_extension(format!("{:03}", max + 1))));
        }
        if want != bytes {
            return Err(Error::msg(Code::Corrupt, "paths.total").at(path));
        }
    }
    Ok(files)
}
fn unsafe_name(p: impl AsRef<Path>) -> Error {
    Error::msg(Code::UnsafePath, "paths.unsafe").at(p)
}
pub fn validate_component(part: &str) -> Result<()> {
    let upper = part
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    let device = matches!(
        upper.as_str(),
        "CON" | "AUX" | "NUL" | "PRN" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || (upper.starts_with("COM") || upper.starts_with("LPT"))
        && matches!(
            &upper[3..],
            "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        );
    if part.is_empty()
        || part.ends_with([' ', '.'])
        || part
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        || part.encode_utf16().count() > 255
        || device
    {
        Err(unsafe_name(part))
    } else {
        Ok(())
    }
}
pub fn relative(s: &str) -> Result<String> {
    let normalized = s.replace('\\', "/");
    for part in normalized.split('/') {
        validate_component(part).map_err(|_| unsafe_name(s))?;
    }
    Ok(normalized)
}
pub fn key(s: &str) -> String {
    s.replace('\\', "/").to_uppercase()
}
pub fn is_below(path: &str, base: &str) -> bool {
    base.is_empty()
        || path
            .strip_prefix(base)
            .is_some_and(|tail| tail.starts_with('/'))
}
pub fn join_entry(base: &str, part: &str) -> String {
    if base.is_empty() {
        part.into()
    } else {
        format!("{base}/{part}")
    }
}
pub fn parent_entry(path: &str) -> &str {
    path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}
pub fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub modified: Option<u64>,
    pub created: Option<u64>,
    // Files can be saved in place by an editor that restores the last-write time.
    // Keep the filesystem's separate metadata change timestamp, when present.
    pub changed: Option<i64>,
    pub readonly: bool,
    pub id: u128,
}
#[cfg(windows)]
pub(crate) fn file_identity(file: &File, path: &Path) -> Result<u128> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(Error::io(std::io::Error::last_os_error(), path));
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(unsafe_name(path));
    }
    Ok(((info.dwVolumeSerialNumber as u128) << 64)
        | ((info.nFileIndexHigh as u128) << 32)
        | info.nFileIndexLow as u128)
}
#[cfg(target_os = "linux")]
pub(crate) fn file_identity(file: &File, path: &Path) -> Result<u128> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata().map_err(|e| Error::io(e, path))?;
    if !m.is_file() && !m.is_dir() {
        return Err(unsafe_name(path));
    }
    Ok((u128::from(m.dev()) << 64) | u128::from(m.ino()))
}
#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn file_identity(_file: &File, path: &Path) -> Result<u128> {
    Err(Error::msg(Code::Unsupported, "paths.platform").at(path))
}
pub fn stamp(path: &Path) -> Result<Stamp> {
    stamped_metadata(path).map(|(_, s)| s)
}
/// Obtain identity and metadata from the same open handle. The backend checks
/// this identity once more on the handle it actually feeds to 7-Zip.
pub(crate) fn stamped_metadata(path: &Path) -> Result<(Metadata, Stamp)> {
    #[cfg(windows)]
    let (m, id, changed) = {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::*;
        let f = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .map_err(|e| Error::io(e, path))?;
        let id = file_identity(&f, path)?;
        let mut basic = FILE_BASIC_INFO::default();
        // SAFETY: f stays open for the synchronous call. The output pointer
        // and byte count describe precisely one FILE_BASIC_INFO.
        let available = unsafe {
            GetFileInformationByHandleEx(
                f.as_raw_handle(),
                FileBasicInfo,
                (&raw mut basic).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            )
        };
        let changed = (available != 0 && basic.ChangeTime > 0).then_some(basic.ChangeTime);
        (f.metadata().map_err(|e| Error::io(e, path))?, id, changed)
    };
    #[cfg(target_os = "linux")]
    let (m, id, changed) = {
        use std::os::unix::fs::MetadataExt;
        let file = linux::open(path, libc::O_PATH)?;
        let id = file_identity(&file, path)?;
        let m = file.metadata()?;
        let changed = m
            .ctime()
            .checked_mul(1_000_000_000)
            .and_then(|n| n.checked_add(m.ctime_nsec()));
        (m, id, changed)
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let (m, id, changed) = (
        fs::symlink_metadata(path).map_err(|e| Error::io(e, path))?,
        0,
        None,
    );
    if reparse(&m) {
        return Err(unsafe_name(path));
    }
    let record = Stamp {
        size: m.len(),
        modified: modified(&m),
        created: m.created().ok().map(filetime_value),
        changed,
        readonly: m.permissions().readonly(),
        id,
    };
    Ok((m, record))
}
pub fn existing(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) if reparse(&m) => Err(unsafe_name(path)),
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(e, path)),
    }
}
/// Hold ancestor handles without FILE_SHARE_DELETE while committing on Windows.
#[derive(Default)]
pub(crate) struct DirGuard {
    locks: Vec<File>,
    pub(crate) created_leaf: bool,
}
impl DirGuard {
    pub(crate) fn release_leaf(&mut self) {
        self.locks.pop();
    }
    #[cfg(target_os = "linux")]
    pub fn take(dir: &Path, create: bool) -> Result<Self> {
        linux::guard(dir, create)
    }
    #[cfg(not(target_os = "linux"))]
    pub fn take(dir: &Path, create: bool) -> Result<Self> {
        let mut guard = Self::default();
        for ancestor in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if let Some(n) = ancestor.file_name() {
                validate_component(n.to_str().ok_or_else(|| unsafe_name(ancestor))?)?;
            }
            match existing(ancestor)? {
                Some(m) if !m.is_dir() => return Err(Error::conflict(ancestor)),
                None if create => {
                    fs::create_dir(ancestor).map_err(|e| Error::io(e, ancestor))?;
                    guard.created_leaf = ancestor == dir;
                }
                None => return Err(Error::msg(Code::NotFound, "paths.folder").at(ancestor)),
                _ => (),
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                use windows_sys::Win32::Storage::FileSystem::*;
                let f = File::options()
                    .access_mode(FILE_READ_ATTRIBUTES)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
                    .open(ancestor)
                    .map_err(|e| Error::io(e, ancestor))?;
                let meta = f.metadata()?;
                if reparse(&meta) || !meta.is_dir() {
                    return Err(unsafe_name(ancestor));
                }
                guard.locks.push(f);
            }
        }
        Ok(guard)
    }
}
pub(crate) fn nearest(path: &Path) -> Result<PathBuf> {
    for p in path.ancestors() {
        if let Some(m) = existing(p)? {
            if !m.is_dir() {
                return Err(Error::conflict(p));
            }
            return Ok(p.to_owned());
        }
    }
    Err(Error::msg(Code::NotFound, "paths.filesystem").at(path))
}
/// Probe the filesystem that would contain a new directory. The result
/// is advisory only. Check again at staging and publication time.
pub fn available_space(target: &Path) -> Result<u64> {
    let base = nearest(&normal(target)?)?;
    let _guard = DirGuard::take(&base, false)?;
    fs2::available_space(&base).map_err(|error| Error::io(error, base))
}
pub(crate) fn check_space(dir: &Path, need: u64) -> Result<()> {
    let free = fs2::available_space(dir).map_err(|e| Error::io(e, dir))?;
    if free < need {
        return Err(Error::localized(
            Code::Space,
            "error.space",
            [("need", size(need)), ("free", size(free))],
        )
        .at(dir));
    }
    Ok(())
}
pub fn suggest_dest(p: &Path) -> PathBuf {
    if let Some(dest) = crate::rar_group::destination(p) {
        return dest;
    }
    let p = if is_volume(p) {
        p.with_extension("")
    } else {
        p.to_owned()
    };
    p.with_extension("")
}

/// Read the drive mask without opening removable media or network shares.
pub fn logical_roots() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        (0..26)
            .filter(|&n| mask & (1 << n) != 0)
            .map(|n| PathBuf::from(format!("{}:\\", (b'A' + n) as char)))
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec![PathBuf::from("/")]
    }
}
pub fn new_folder(parent: &Path, name: &str) -> Result<PathBuf> {
    #[cfg(not(target_os = "linux"))]
    validate_component(name)?;
    #[cfg(target_os = "linux")]
    if name.is_empty()
        || matches!(name, "." | "..")
        || name.contains(['/', '\0'])
        || name.len() > 255
    {
        return Err(unsafe_name(name));
    }
    let dir = normal(parent)?;
    let _parents = DirGuard::take(&dir, false)?;
    let path = dir.join(name);
    #[cfg(target_os = "linux")]
    linux::mkdir(_parents.leaf(), &path)?;
    #[cfg(not(target_os = "linux"))]
    fs::create_dir(&path).map_err(|e| Error::io(e, &path))?;
    Ok(path)
}

/// Rename one file or directory without replacing an existing destination.
pub(crate) fn rename_no_replace(from: &Path, to: &Path, expected: u128) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        linux::rename_no_replace(from, to, expected)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};

        if stamp(from)?.id != expected {
            return Err(Error::msg(Code::Changed, "paths.identity").at(from));
        }
        if unsafe {
            MoveFileExW(
                win_path(from).as_ptr(),
                win_path(to).as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            let error = std::io::Error::last_os_error();
            if to.exists() {
                return Err(Error::conflict(to));
            }
            return Err(Error::io(error, to));
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (from, to, expected);
        Err(Error::msg(Code::Unsupported, "paths.platform").at(to))
    }
}

/// Open a regular file without following links or waiting on a FIFO.
/// Compare the identity on the actual read handle to the caller's snapshot.
pub fn open_snapshot(path: &Path, before: &Stamp) -> Result<File> {
    #[cfg(target_os = "linux")]
    let file = linux::open(path, libc::O_RDONLY | libc::O_NONBLOCK)?;
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        File::options()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|e| Error::io(e, path))?
    };
    #[cfg(not(any(target_os = "linux", windows)))]
    let file = File::open(path)?;
    if !file.metadata()?.is_file()
        || file_identity(&file, path)? != before.id
        || stamp(path)? != *before
    {
        return Err(Error::msg(Code::Changed, "engine.changed").at(path));
    }
    Ok(file)
}

/// Hash the selected version through a single checked handle. Before
/// replacement the same digest is checked on the displaced original.
pub(crate) fn source_digest(path: &Path, expected: &Stamp, c: &Control) -> Result<[u8; 32]> {
    let file = open_snapshot(path, expected)?;
    let digest = crate::extract::hash_open(&file, c)?;
    if stamp(path)? != *expected {
        return Err(Error::msg(Code::Changed, "engine.changed").at(path));
    }
    Ok(digest)
}

/// Serialize a read/merge/publish cycle between cooperating windows. A
/// separate inode stays locked across replacement. Do not unlink it at
/// unlock or another writer could acquire a different lock on the same name.
pub fn lock_sidecar(path: &Path, c: &Control) -> Result<File> {
    let path = normal(path)?;
    let dir = path.parent().ok_or_else(|| unsafe_name(&path))?;
    let _guard = DirGuard::take(dir, true).or_else(|e| {
        if e.code == Code::Conflict {
            DirGuard::take(dir, false)
        } else {
            Err(e)
        }
    })?;
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let lock = PathBuf::from(name);
    #[cfg(target_os = "linux")]
    let file = linux::child(
        _guard.leaf(),
        lock.file_name().unwrap(),
        &lock,
        libc::O_RDWR | libc::O_CREAT | libc::O_NONBLOCK,
    )?;
    #[cfg(not(target_os = "linux"))]
    let file = {
        let mut o = File::options();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            o.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        o.read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
            .map_err(|e| Error::io(e, &lock))?
    };
    if !file.metadata()?.is_file() {
        return Err(unsafe_name(&lock));
    }
    let start = std::time::Instant::now();
    loop {
        c.check()?;
        match file.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed().as_secs() < 5 => {
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(Error::msg(Code::Conflict, "settings.wait"));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(Error::io(e, &lock)),
        }
    }
    if stamp(&lock)?.id != file_identity(&file, &lock)? {
        return Err(Error::conflict(&lock));
    }
    Ok(file)
}

/// Persist a portable sidecar. The caller sampled the previous version before
/// merging its changes. The same commit rules apply as for extracted files.
pub fn save_sidecar(path: &Path, before: Option<&Stamp>, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let target = normal(path)?;
    let parent = target
        .parent()
        .ok_or_else(|| Error::option("paths.parent"))?;
    let _guard = DirGuard::take(parent, false)?;
    Stage::scratch(parent, |tmp| {
        let new = tmp.path().join("new");
        let mut f = tmp.create(&new)?;
        f.write_all(bytes)
            .and_then(|_| f.sync_all())
            .map_err(|e| Error::io(e, &new))?;
        drop(f);
        if let Some(before) = before {
            let saved = tmp.path().join("original");
            let digest = source_digest(&target, before, &Control::default()).map_err(|e| {
                if e.code == Code::Changed {
                    Error::conflict(&target)
                } else {
                    e
                }
            })?;
            tmp.swap(&new, &target, before, &saved, Prior::File(digest))?;
        } else {
            tmp.publish(&new, &target)?;
        }
        Ok(())
    })
}

/// Protect the last link to a file before discarding an edit, transfer or
/// displaced archive. An advisory flock alone cannot detect an open writer.
#[cfg(target_os = "linux")]
pub(crate) struct FileLease(fs::File, i32);

#[cfg(target_os = "linux")]
impl FileLease {
    pub(crate) fn idle(path: &Path, expected: &Stamp) -> Result<Self> {
        Self::take(path, expected, libc::F_WRLCK)
    }
    pub(crate) fn readers_only(path: &Path, expected: &Stamp) -> Result<Self> {
        Self::take(path, expected, libc::F_RDLCK)
    }
    fn take(path: &Path, expected: &Stamp, kind: i32) -> Result<Self> {
        use std::os::fd::AsRawFd;
        let file = open_snapshot(path, expected)?;
        let fd = file.as_raw_fd();
        // Use a normally ignored notification on this single descriptor.
        // Never modify process-wide signal handlers. Check lease breaks via
        // F_GETLEASE instead. A writable open descriptor prevents acquisition.
        // SAFETY: both commands take an integer argument and fd is live.
        if unsafe {
            libc::fcntl(fd, linux_raw_sys::general::F_SETSIG as i32, libc::SIGURG) != 0
                || libc::fcntl(fd, libc::F_SETLEASE, kind) != 0
        } {
            return Err(Error::msg(Code::Conflict, "edit.writer"));
        }
        Ok(Self(file, kind))
    }
    pub(crate) fn check(&self) -> Result<()> {
        use std::os::fd::AsRawFd;
        // SAFETY: F_GETLEASE has no argument and the wrapper owns this fd.
        if unsafe { libc::fcntl(self.0.as_raw_fd(), libc::F_GETLEASE) } != self.1 {
            return Err(Error::msg(Code::Conflict, "edit.writer"));
        }
        Ok(())
    }
}
#[cfg(target_os = "linux")]
impl Drop for FileLease {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // SAFETY: remove the lease while we still own its descriptor.
        unsafe { libc::fcntl(self.0.as_raw_fd(), libc::F_SETLEASE, libc::F_UNLCK) };
    }
}

// 所有目录逐层以 O_NOFOLLOW 打开。创建、提交与清理只使用目录描述符和单个文件名。
#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use super::*;
    use std::{
        ffi::{CString, OsStr},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
        path::Component,
    };
    fn name(v: &OsStr) -> Result<CString> {
        CString::new(v.as_bytes()).map_err(|_| unsafe_name(v))
    }
    fn err(path: &Path) -> Error {
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::ELOOP | libc::ENOTDIR) => unsafe_name(path),
            Some(libc::EEXIST) => Error::conflict(path),
            _ => Error::io(e, path),
        }
    }
    pub(crate) fn child(parent: &File, n: &OsStr, path: &Path, flags: i32) -> Result<File> {
        let n = name(n)?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                n.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600 as libc::mode_t,
            )
        };
        if fd < 0 {
            return Err(err(path));
        }
        // openat 返回一个新描述符，所有权唯一移交给 File。
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    fn leaf(path: &Path) -> Result<&OsStr> {
        path.file_name().ok_or_else(|| unsafe_name(path))
    }
    pub(crate) fn mkdir(parent: &File, path: &Path) -> Result<()> {
        let n = name(leaf(path)?)?;
        if unsafe { libc::mkdirat(parent.as_raw_fd(), n.as_ptr(), 0o700) } != 0 {
            return Err(err(path));
        }
        Ok(())
    }
    impl DirGuard {
        pub(crate) fn leaf(&self) -> &File {
            self.locks.last().expect("目录句柄不能为空")
        }
        pub(crate) fn verify(&self, path: &Path) -> Result<()> {
            let current = guard(path, false)?;
            if file_identity(current.leaf(), path)? != file_identity(self.leaf(), path)? {
                return Err(Error::msg(Code::Changed, "paths.identity").at(path));
            }
            Ok(())
        }
        pub(crate) fn anchor(&self) -> PathBuf {
            PathBuf::from(format!("/proc/self/fd/{}", self.leaf().as_raw_fd()))
        }
    }
    pub(super) fn guard(path: &Path, create: bool) -> Result<DirGuard> {
        walk(path, create, false)
    }

    // Only shared application storage may join a concurrent mkdir. An output
    // transaction still fails on EEXIST and never claims someone else's leaf.
    pub(super) fn shared_directory(path: &Path) -> Result<DirGuard> {
        walk(path, true, true)
    }

    fn walk(path: &Path, create: bool, shared: bool) -> Result<DirGuard> {
        let path = std::path::absolute(path)?;
        let mut dir = File::open("/")?;
        let mut current = PathBuf::from("/");
        let mut created_leaf = false;
        for part in path.components() {
            let part = match part {
                Component::RootDir | Component::CurDir => continue,
                Component::Normal(n) => n,
                Component::ParentDir => OsStr::new(".."),
                _ => return Err(unsafe_name(&path)),
            };
            current.push(part);
            let flags = libc::O_DIRECTORY | libc::O_PATH;
            dir = match child(&dir, part, &current, flags) {
                Ok(f) => f,
                Err(e) if create && e.code == Code::NotFound => {
                    match mkdir(&dir, &current) {
                        Ok(()) => created_leaf = current == path,
                        Err(e) if shared && e.code == Code::Conflict => (),
                        Err(e) => return Err(e),
                    }
                    child(&dir, part, &current, flags)?
                }
                Err(e) => return Err(e),
            };
        }
        Ok(DirGuard {
            locks: vec![dir],
            created_leaf,
        })
    }
    fn parent(path: &Path) -> Result<DirGuard> {
        guard(path.parent().ok_or_else(|| unsafe_name(path))?, false)
    }
    pub(crate) fn open(path: &Path, flags: i32) -> Result<File> {
        if path.file_name().is_none() {
            return guard(path, false)?.leaf().try_clone().map_err(Into::into);
        }
        let d = parent(path)?;
        child(d.leaf(), leaf(path)?, path, flags)
    }
    pub(crate) fn rename_no_replace(from: &Path, to: &Path, expected: u128) -> Result<()> {
        let source = parent(from)?;
        let destination = parent(to)?;
        let original = child(source.leaf(), leaf(from)?, from, libc::O_PATH)?;
        if file_identity(&original, from)? != expected {
            return Err(Error::msg(Code::Changed, "paths.identity").at(from));
        }
        move_at(&source, from, &destination, to, libc::RENAME_NOREPLACE)?;
        let moved = child(destination.leaf(), leaf(to)?, to, libc::O_PATH)?;
        if file_identity(&moved, to)? != expected {
            let _ = move_at(&destination, to, &source, from, libc::RENAME_NOREPLACE);
            return Err(Error::conflict(to));
        }
        Ok(())
    }
    pub(crate) fn remove(path: &Path, id: u128, dir: bool) -> Result<()> {
        let d = parent(path)?;
        let n = leaf(path)?;
        let file = child(d.leaf(), n, path, libc::O_PATH)?;
        if file_identity(&file, path)? != id || file.metadata()?.is_dir() != dir {
            return Err(unsafe_name(path));
        }
        if unsafe {
            libc::unlinkat(
                d.leaf().as_raw_fd(),
                name(n)?.as_ptr(),
                if dir { libc::AT_REMOVEDIR } else { 0 },
            )
        } != 0
        {
            return Err(err(path));
        }
        Ok(())
    }
    fn move_at(a: &DirGuard, from: &Path, b: &DirGuard, to: &Path, flags: u32) -> Result<()> {
        if unsafe {
            libc::renameat2(
                a.leaf().as_raw_fd(),
                name(leaf(from)?)?.as_ptr(),
                b.leaf().as_raw_fd(),
                name(leaf(to)?)?.as_ptr(),
                flags,
            )
        } != 0
        {
            return Err(err(to));
        }
        Ok(())
    }
    pub(crate) fn publish_tree(
        from: &Path,
        to: &Path,
        tree: &DirGuard,
        expected: &DirGuard,
    ) -> Result<()> {
        let source = parent(from)?;
        let dest = parent(to)?;
        let parent_path = to.parent().ok_or_else(|| unsafe_name(to))?;
        tree.verify(from)?;
        expected.verify(parent_path)?;
        if file_identity(dest.leaf(), to)? != file_identity(expected.leaf(), to)? {
            return Err(Error::msg(Code::Changed, "paths.delivery").at(to));
        }
        let durable = child(
            dest.leaf(),
            OsStr::new("."),
            to,
            libc::O_DIRECTORY | libc::O_RDONLY,
        )?;
        let actual = child(
            source.leaf(),
            leaf(from)?,
            from,
            libc::O_PATH | libc::O_DIRECTORY,
        )?;
        if file_identity(&actual, from)? != file_identity(tree.leaf(), from)? {
            return Err(Error::msg(Code::Changed, "paths.identity").at(from));
        }
        move_at(&source, from, &dest, to, libc::RENAME_NOREPLACE)?;
        durable.sync_all()?;
        tree.verify(to)?;
        expected.verify(parent_path)
    }
    pub(crate) fn publish(
        from: &Path,
        to: &Path,
        verified: &File,
        before: Option<Swap<'_>>,
        expected: Option<&DirGuard>,
    ) -> Result<Option<Stamp>> {
        use std::os::unix::fs::MetadataExt;
        let a = parent(from)?;
        let b = parent(to)?;
        if let Some(guard) = expected
            && file_identity(guard.leaf(), to)? != file_identity(b.leaf(), to)?
        {
            return Err(Error::msg(Code::Changed, "paths.delivery").at(to));
        }
        let origin = child(
            a.leaf(),
            leaf(from)?,
            from,
            libc::O_RDONLY | libc::O_NONBLOCK,
        )?;
        if file_identity(&origin, from)? != file_identity(verified, from)?
            || origin.metadata()?.nlink() != 1
            || !origin.metadata()?.is_file()
        {
            return Err(unsafe_name(from));
        }
        let target_dir = child(
            b.leaf(),
            OsStr::new("."),
            to,
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?;
        // 创建分卷时上层已经持有目录锁。单文件靠 NOREPLACE 仲裁，覆盖靠原件锁。
        if before.is_some() {
            target_dir.try_lock().map_err(|_| Error::conflict(to))?;
        }
        origin.sync_all()?;
        b.verify(to.parent().ok_or_else(|| unsafe_name(to))?)?;
        if let Some(old) = before {
            return old
                .exchange(&a, from, &b, to, &origin, &target_dir)
                .map(Some);
        }
        move_at(&a, from, &b, to, libc::RENAME_NOREPLACE)?;
        target_dir.sync_all()?;
        let current = child(b.leaf(), leaf(to)?, to, libc::O_PATH)?;
        if file_identity(&current, to)? != file_identity(&origin, from)? {
            return Err(Error::conflict(to));
        }
        Ok(None)
    }

    pub(crate) struct Swap<'a> {
        pub before: &'a Stamp,
        pub saved: &'a Path,
        pub rolled_back: &'a mut Option<Stamp>,
        pub prior: Prior<'a>,
        pub lease: &'a File,
    }

    impl Swap<'_> {
        // Both renames change ctime. Compare the rest of the version and
        // inspect the contents using the handle locked before EXCHANGE.
        fn checked_original(
            &self,
            path: &Path,
            prior: &Metadata,
            candidate: &File,
        ) -> Result<Stamp> {
            use std::os::unix::fs::MetadataExt;
            let current = stamp(path)?;
            let mut version = current.clone();
            version.changed = self.before.changed;
            let meta = self.lease.metadata()?;
            if version != *self.before
                || meta.nlink() != 1
                || meta.uid() != prior.uid()
                || meta.gid() != prior.gid()
                || meta.mode() != prior.mode()
                || crate::extract::hash_open(self.lease, &Control::default())?
                    != self.prior.digest()
                || stamp(path)? != current
            {
                return Err(Error::conflict(path));
            }
            if matches!(self.prior, Prior::Archive(_)) {
                update::check_permissions(self.lease, candidate, path)?;
            }
            Ok(current)
        }

        fn exchange(
            self,
            a: &DirGuard,
            from: &Path,
            b: &DirGuard,
            to: &Path,
            origin: &File,
            target_dir: &File,
        ) -> Result<Stamp> {
            use std::os::unix::fs::MetadataExt;
            let expected = self.before;
            let prior = self.lease.metadata()?;
            let staged = stamp(from)?;
            if self.saved.parent() != from.parent()
                || stamp(to)? != *expected
                || file_identity(self.lease, to)? != expected.id
                || prior.nlink() != 1
                || file_identity(origin, from)? != staged.id
            {
                return Err(Error::conflict(to));
            }
            // An existing writer may be idle, with no size, timestamp or
            // digest change yet. Detect it before making any name visible.
            // Do not hold a lease on a public name across EXCHANGE: a new
            // writer should not be stalled by our durability checks.
            let busy = || Error::msg(Code::Conflict, "paths.writer").at(to);
            {
                let probe = FileLease::readers_only(to, expected)
                    .map_err(|e| if e.code == Code::Conflict { busy() } else { e })?;
                probe.check().map_err(|_| busy())?;
            }
            let destination = to.parent().ok_or_else(|| unsafe_name(to))?;
            let staging = from.parent().ok_or_else(|| unsafe_name(from))?;
            let directories = || {
                b.verify(destination)
                    .and_then(|_| a.verify(staging))
                    .map_err(|_| Error::msg(Code::Changed, "paths.delivery").at(destination))
            };
            directories()?;
            move_at(a, from, b, to, libc::RENAME_EXCHANGE)?;
            let installed = origin.metadata()?;
            let swapped = child(a.leaf(), leaf(from)?, from, libc::O_PATH)?;
            let swapped_meta = swapped.metadata()?;
            let mut displaced = from;
            let result = (|| {
                if file_identity(&swapped, from)? != expected.id {
                    return Err(Error::conflict(to));
                }
                move_at(a, from, a, self.saved, libc::RENAME_NOREPLACE)?;
                displaced = self.saved;
                target_dir.sync_all()?;

                // Close the race with a writer which opened the original
                // between the probe and EXCHANGE. This applies to every
                // displaced file, including extractions and settings.
                directories()?;
                let backup = stamp(displaced)?;
                let readers = FileLease::readers_only(displaced, &backup).map_err(|_| busy())?;
                let backup = self
                    .checked_original(displaced, &prior, origin)
                    .map_err(|e| {
                        if matches!(e.code, Code::ReadOnly | Code::Conflict) {
                            Error::conflict(to)
                        } else {
                            e.at(to)
                        }
                    })?;
                directories()?;
                let mut current = stamp(to)?;
                current.changed = staged.changed;
                if current != staged {
                    return Err(Error::conflict(to));
                }
                readers.check().map_err(|_| busy())?;
                Ok(backup)
            })();
            if result.is_err() {
                // Only reverse the exact pair still in the pinned directories.
                // Do not replace a subsequent writer's file. Leave both copies
                // for recovery if either name or the candidate has changed.
                let current = child(b.leaf(), leaf(to)?, to, libc::O_PATH)?;
                let now = current.metadata()?;
                let old = child(a.leaf(), leaf(displaced)?, displaced, libc::O_PATH)?.metadata()?;
                if file_identity(&current, to)? == staged.id
                    && (now.ctime(), now.ctime_nsec())
                        == (installed.ctime(), installed.ctime_nsec())
                    && now.nlink() == 1
                    && modified(&now) == staged.modified
                    && now.len() == staged.size
                    && (old.dev(), old.ino()) == (swapped_meta.dev(), swapped_meta.ino())
                {
                    move_at(a, displaced, b, to, libc::RENAME_EXCHANGE)?;
                    if displaced != from {
                        move_at(a, displaced, a, from, libc::RENAME_NOREPLACE)?;
                    }
                    target_dir.sync_all()?;
                    // After a parent rename only the descriptors still
                    // identify our pair. Never rebind retries to a new
                    // tree installed under the previous absolute name.
                    directories()?;
                    if let Ok(returned) = stamp(from)
                        && returned.id == staged.id
                    {
                        *self.rolled_back = Some(returned);
                        if let Prior::Archive(swap) = self.prior {
                            // Preserve the original error if proof fails. A
                            // retry always reopens and rechecks this stamp.
                            let proof = self.checked_original(to, &prior, origin);
                            swap.restored.set(proof.ok());
                        }
                    }
                }
            }
            result
        }
    }
}
