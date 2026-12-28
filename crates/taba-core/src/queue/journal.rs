//! 单个执行线程拥有一个追加式交付日志。中断后不自动重放写入或覆盖授权。
use super::*;
use serde_json::json;
use std::{
    cell::RefCell,
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
};
thread_local! {
    static LOG: RefCell<Option<File>> = const { RefCell::new(None) };
}

pub(super) fn scoped<T>(file: File, work: impl FnOnce() -> T) -> T {
    LOG.set(Some(file));
    let result = work();
    LOG.set(None);
    result
}
pub(super) fn open(dir: &Path, job: &str, item: usize) -> Result<File> {
    let path = dir.join(format!("{job}-{item}.delivery"));
    let log = OpenOptions::new()
        .append(true)
        .create(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(path)?;
    let m = log.metadata()?;
    if !m.is_file() || m.nlink() != 1 || m.len() != 0 || m.mode() & 0o077 != 0 {
        return Err(Error::new(Code::Changed, "发现旧交付记录，禁止重放"));
    }
    File::open(dir)?.sync_all()?;
    Ok(log)
}
fn record(log: &mut File, event: &str, target: &Path, source: &Path) -> Result<()> {
    let m = source.symlink_metadata()?;
    let row = json!({"event":event,"target_sha256":name_id(target.to_str().ok_or_else(||Error::invalid("目标路径不是 UTF-8"))?),"device":m.dev(),"inode":m.ino(),"bytes":m.len(),"ctime":[m.ctime(),m.ctime_nsec()]});
    writeln!(log, "{row}")?;
    log.sync_data()?;
    Ok(())
}
/// 仅持久化目标路径摘要；目录索引和解密后的名称不落盘。
pub(crate) fn deliver(from: &Path, to: &Path, apply: impl FnOnce() -> Result<()>) -> Result<()> {
    LOG.with_borrow_mut(|slot| {
        let Some(log) = slot else { return apply() };
        record(log, "intent", to, from)?;
        apply()?;
        record(log, "published", to, to)
            .map_err(|_| Error::new(Code::Io, "成品已提交但无法登记，请核对输出").at(to))
    })
}
