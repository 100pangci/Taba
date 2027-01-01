//! 单个执行线程拥有一个追加式交付日志。中断后不自动重放写入或覆盖授权。
use super::*;
use serde_json::json;
use std::{
    cell::RefCell,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
};
thread_local! {
    static LOG: RefCell<Option<(File,Control)>> = const { RefCell::new(None) };
}
/// 单个交付清单的最大体积，超出即视为不可信记录。
const MAX_LOG: u64 = 64 * 1024 * 1024;

pub(super) fn path(dir: &Path, job: &str, item: usize) -> PathBuf {
    dir.join(format!("{job}-{item}.delivery"))
}
pub(super) fn scoped<T>(file: File, control: &Control, work: impl FnOnce() -> T) -> T {
    LOG.set(Some((file, control.clone())));
    let result = work();
    LOG.set(None);
    result
}
// Delivery rows retain the original Linux dev, ino and timespec layout.
// Windows stamps combine the volume serial and file index in the same order.
pub(super) fn identity(stamp: &Stamp) -> (u64, u64, [i64; 2]) {
    let change = stamp.changed.unwrap_or_default();
    (
        (stamp.id >> 64) as u64,
        stamp.id as u64,
        [
            change.div_euclid(1_000_000_000),
            change.rem_euclid(1_000_000_000),
        ],
    )
}

pub(super) fn sync_directory(_dir: &Path) -> Result<()> {
    // Windows does not expose a directory fsync to an ordinary user. Each
    // file is flushed through its own handle before atomic replacement.
    #[cfg(target_os = "linux")]
    File::open(_dir)?.sync_all()?;
    Ok(())
}

pub(crate) fn open_private(path: &Path, append: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).append(append).create(append);
    open_checked(path, options)
}

pub(crate) fn open_lock(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    open_checked(path, options)
}

fn open_checked(path: &Path, mut options: OpenOptions) -> Result<File> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(|e| Error::io(e, path))?;
    let m = file.metadata()?;
    if !m.is_file() || reparse(&m) || file_identity(&file, path)? != stamp(path)?.id {
        return Err(Error::msg(Code::Changed, "journal.replay"));
    }
    #[cfg(target_os = "linux")]
    if m.nlink() != 1 || m.mode() & 0o077 != 0 || m.uid() != unsafe { libc::geteuid() } {
        return Err(Error::msg(Code::Permission, "service.permissions").at(path));
    }
    #[cfg(windows)]
    crate::update::permissions(&file, path)?;
    Ok(file)
}

pub(super) fn open(dir: &Path, job: &str, item: usize) -> Result<File> {
    let log = open_private(&path(dir, job, item), true)?;
    if log.metadata()?.len() != 0 {
        return Err(Error::msg(Code::Changed, "journal.replay"));
    }
    sync_directory(dir)?;
    Ok(log)
}
pub(super) fn content(path: &Path, control: &Control, expected: Option<&Row>) -> Result<String> {
    let before = stamp(path)?;
    if let Some(row) = expected
        && (before.size != row.bytes || identity(&before) != (row.device, row.inode, row.ctime))
    {
        return Err(Error::msg(Code::Changed, "journal.changed"));
    }
    let file = open_snapshot(path, &before)?;
    let hash = crate::extract::hash_open(&file, control)?;
    if stamp(path)? != before {
        return Err(Error::msg(Code::Changed, "journal.output"));
    }
    Ok(hex_lower(&hash))
}
fn record(
    log: &mut File,
    event: &str,
    target: &Path,
    source: &Path,
    digest: Option<&str>,
) -> Result<()> {
    let version = stamp(source)?;
    let (device, inode, ctime) = identity(&version);
    let row = json!({
        "content_sha256":digest,"event":event,
        "target_sha256":name_id(target.to_str().ok_or_else(||Error::option("journal.encoding"))?),
        "device":device,"inode":inode,"bytes":version.size,"ctime":ctime
    });
    let line = format!("{row}\n");
    // 意图写入前为发布记录留出空间，加载器拒绝超限日志。
    let reserve = if event == "intent" { 512 } else { 0 };
    if log.metadata()?.len() + line.len() as u64 + reserve > MAX_LOG {
        return Err(Error::msg(Code::Limit, "journal.limit").at(target));
    }
    log.write_all(line.as_bytes())?;
    log.sync_data()?;
    Ok(())
}
/// 逐项交付清单中的一行。只保存目标路径及内容摘要和文件身份，不保存解密后的名称。
#[derive(Deserialize)]
pub(super) struct Row {
    pub event: String,
    #[serde(default)]
    pub content_sha256: Option<String>,
    pub target_sha256: String,
    pub device: u64,
    pub inode: u64,
    pub bytes: u64,
    pub ctime: [i64; 2],
}
pub(super) fn empty(dir: &Path, job: &str, item: usize) -> bool {
    open_private(&path(dir, job, item), false)
        .is_ok_and(|file| file.metadata().is_ok_and(|m| m.len() == 0))
}

/// A torn tail never invalidates an earlier complete row. Never consume
/// content after corruption or infer a safe retry from a damaged/oversize log.
pub(super) fn load(dir: &Path, job: &str, item: usize) -> (Vec<Row>, bool) {
    let mut rows = Vec::new();
    let Ok(file) = open_private(&path(dir, job, item), false) else {
        return (rows, true);
    };
    if !file.metadata().is_ok_and(|m| m.len() <= MAX_LOG) {
        return (rows, true);
    }
    let mut reader = BufReader::new(file.take(MAX_LOG + 1));
    let mut line = Vec::new();
    let valid_digest = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    loop {
        line.clear();
        match reader.by_ref().take(1024).read_until(b'\n', &mut line) {
            Ok(0) => return (rows, false),
            Ok(_) if line.last() == Some(&b'\n') => (),
            _ => return (rows, true),
        }
        let Ok(row) = serde_json::from_slice::<Row>(&line) else {
            return (rows, true);
        };
        if !valid_digest(&row.target_sha256)
            || !matches!(row.event.as_str(), "intent" | "published")
            || row
                .content_sha256
                .as_deref()
                .is_some_and(|s| !valid_digest(s))
        {
            return (rows, true);
        }
        rows.push(row);
    }
}
/// 持久化目标及内容摘要和文件身份；目录索引和解密后的名称不落盘。
pub(crate) fn deliver(from: &Path, to: &Path, apply: impl FnOnce() -> Result<()>) -> Result<()> {
    LOG.with_borrow_mut(|slot| {
        let Some((log, control)) = slot else {
            return apply();
        };
        let digest = content(from, control, None)?;
        record(log, "intent", to, from, None)?;
        apply()?;
        record(log, "published", to, to, Some(&digest))
            .map_err(|_| Error::msg(Code::Io, "journal.record").at(to))
    })
}
