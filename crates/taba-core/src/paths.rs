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
        return Err(Error::invalid("路径不能为空"));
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
        return Err(Error::new(Code::UnsafePath, "不支持无效 Unicode 路径").at(p));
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
    if !is_volume(path) {
        return Ok(vec![path.to_owned()]);
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if !stem.to_lowercase().ends_with(".7z") {
        return Err(Error::new(Code::Unsupported, "只支持 7z 数字分卷").at(path));
    }
    let mut max = 0;
    let parent = path
        .parent()
        .ok_or_else(|| Error::invalid("请给出完整的分卷位置"))?;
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
            return Err(Error::new(Code::Ambiguous, "分卷编号无效或超出 4096 卷限制").at(path));
        }
        max = max.max(i);
    }
    let mut files = Vec::new();
    let mut bytes = 0u64;
    for i in 1..=max.max(1) {
        c.check()?;
        let name = path.with_extension(format!("{i:03}"));
        let m = fs::symlink_metadata(&name).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Error::new(Code::MissingVolume, "缺少分卷，请将整组分卷放在同一目录").at(&name)
            } else {
                Error::io(e, &name)
            }
        })?;
        if reparse(&m) || !m.is_file() {
            return Err(unsafe_name(&name));
        }
        bytes = bytes
            .checked_add(m.len())
            .ok_or_else(|| Error::new(Code::Limit, "分卷组过大"))?;
        files.push(name);
    }
    let mut start = [0u8; 32];
    let mut head = File::open(&files[0])?;
    if head.read_exact(&mut start).is_ok() && start.starts_with(b"7z\xbc\xaf\x27\x1c") {
        let want = 32u64
            .saturating_add(u64::from_le_bytes(start[12..20].try_into().unwrap()))
            .saturating_add(u64::from_le_bytes(start[20..28].try_into().unwrap()));
        if want > bytes {
            return Err(
                Error::new(Code::MissingVolume, "分卷数据不完整，请检查末卷或后续卷")
                    .at(path.with_extension(format!("{:03}", max + 1))),
            );
        }
        if want != bytes {
            return Err(Error::new(Code::Corrupt, "分卷总大小与包头不符，请检查多余的卷").at(path));
        }
    }
    Ok(files)
}
fn unsafe_name(p: impl AsRef<Path>) -> Error {
    Error::new(Code::UnsafePath, "路径不安全，含链接、保留名称或越界分量").at(p)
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

#[derive(Debug, Clone, PartialEq, Eq)]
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
#[cfg(not(windows))]
pub(crate) fn file_identity(_file: &File, path: &Path) -> Result<u128> {
    Err(Error::new(Code::Unsupported, "此系统尚未支持安全提交").at(path))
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
    #[cfg(not(windows))]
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
                None => return Err(Error::new(Code::NotFound, "目录不存在").at(ancestor)),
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
    Err(Error::new(Code::NotFound, "找不到目标所在的盘符").at(path))
}
pub(crate) fn check_space(dir: &Path, need: u64) -> Result<()> {
    let free = fs2::available_space(dir).map_err(|e| Error::io(e, dir))?;
    if free < need {
        return Err(Error::new(
            Code::Space,
            format!("空间不足，至少需要 {}，可用 {}", size(need), size(free)),
        )
        .at(dir));
    }
    Ok(())
}
pub fn suggest_dest(p: &Path) -> PathBuf {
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
    validate_component(name)?;
    let dir = normal(parent)?;
    let _parents = DirGuard::take(&dir, false)?;
    let path = dir.join(name);
    fs::create_dir(&path).map_err(|e| Error::io(e, &path))?;
    Ok(path)
}

/// Persist a portable sidecar. The caller sampled the previous version before
/// merging its changes. The same commit rules apply as for extracted files.
pub fn save_sidecar(path: &Path, before: Option<&Stamp>, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let target = normal(path)?;
    let parent = target
        .parent()
        .ok_or_else(|| Error::invalid("保存位置缺少父目录"))?;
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
            tmp.swap(&new, &target, before, &saved)?;
        } else {
            tmp.publish(&new, &target)?;
        }
        Ok(())
    })
}
