//! 单个执行线程拥有一个追加式交付日志。中断后不自动重放写入或覆盖授权。
use super::*;
use serde_json::json;
use std::{
    cell::RefCell,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    os::unix::fs::OpenOptionsExt,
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
pub(super) fn open(dir: &Path, job: &str, item: usize) -> Result<File> {
    let log = OpenOptions::new()
        .append(true)
        .create(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(path(dir, job, item))?;
    let m = log.metadata()?;
    if !m.is_file() || m.nlink() != 1 || m.len() != 0 || m.mode() & 0o077 != 0 {
        return Err(Error::msg(Code::Changed, "journal.replay"));
    }
    File::open(dir)?.sync_all()?;
    Ok(log)
}
pub(super) fn content(path: &Path, control: &Control, expected: Option<&Row>) -> Result<String> {
    let file = linux::open(path, libc::O_RDONLY | libc::O_NONBLOCK)?;
    let before = file.metadata()?;
    if !before.is_file() {
        return Err(Error::option("journal.regular"));
    }
    if let Some(row) = expected
        && (before.dev() != row.device
            || before.ino() != row.inode
            || before.len() != row.bytes
            || [before.ctime(), before.ctime_nsec()] != row.ctime)
    {
        return Err(Error::msg(Code::Changed, "journal.changed"));
    }
    let hash = crate::extract::hash_open(&file, control)?;
    let after = path.symlink_metadata()?;
    let identity = |m: &fs::Metadata| (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec());
    if identity(&before) != identity(&after) {
        return Err(Error::msg(Code::Changed, "journal.output"));
    }
    Ok(hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .concat())
}
fn record(
    log: &mut File,
    event: &str,
    target: &Path,
    source: &Path,
    digest: Option<&str>,
) -> Result<()> {
    let m = source.symlink_metadata()?;
    let row = json!({"content_sha256":digest,"event":event,"target_sha256":name_id(target.to_str().ok_or_else(||Error::option("journal.encoding"))?),"device":m.dev(),"inode":m.ino(),"bytes":m.len(),"ctime":[m.ctime(),m.ctime_nsec()]});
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
/// 读取按尝试记录的交付清单。中断可能截断最后一行，只采用此前完整可解析的记录。
pub(super) fn load(dir: &Path, job: &str, item: usize) -> Vec<Row> {
    let mut rows = Vec::new();
    let Ok(file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path(dir, job, item))
    else {
        return rows;
    };
    let Ok(m) = file.metadata() else {
        return rows;
    };
    if !m.is_file() || m.nlink() != 1 || m.mode() & 0o077 != 0 || m.len() > MAX_LOG {
        return rows;
    }
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { break };
        match serde_json::from_str::<Row>(&line) {
            Ok(row) => rows.push(row),
            Err(_) => break,
        }
    }
    rows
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
