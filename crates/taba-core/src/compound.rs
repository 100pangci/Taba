//! 单流外层最多展开一次。用户操作始终绑定外层文件，SDK 读取受控的中间文件。
use crate::{
    engine::{FileItem, Mode, Run},
    *,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

// 预留量跟随暂存文件生命周期，克隆 Archive 不重复记账。
static RESERVED: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
struct Reservation(u64);
impl Reservation {
    fn acquire(dir: &Path, known: Option<u64>) -> Result<Self> {
        let free = fs2::available_space(dir).map_err(|e| Error::io(e, dir))?;
        let mut used = RESERVED.lock().unwrap_or_else(|e| e.into_inner());
        let available = (free / 2).saturating_sub(*used);
        // 限制异常展开，未知大小流也必须经过 SDK 的实际写入计数。
        let limit = available.min(8 * 1024 * 1024 * 1024);
        let need = known.unwrap_or(limit);
        if limit == 0 || need > limit {
            return Err(Error::new(
                Code::Limit,
                format!(
                    "复合归档暂存预算为 {}（单层最多 8 GiB），请关闭其他归档或更换临时目录",
                    size(limit)
                ),
            ));
        }
        *used += need;
        Ok(Self(need))
    }
    fn shrink(&mut self, actual: u64) {
        *RESERVED.lock().unwrap_or_else(|e| e.into_inner()) -= self.0 - actual;
        self.0 = actual;
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        self.shrink(0);
    }
}

pub(crate) struct Backing {
    _reservation: Reservation,
    _stage: Stage,
    part: PathBuf,
    stamp: Stamp,
}
impl std::fmt::Debug for Backing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TAR 暂存层")
    }
}
impl Archive {
    pub(crate) fn sdk_parts(&self) -> (&[PathBuf], &[Stamp]) {
        match self.backing.as_deref() {
            Some(inner) => (
                std::slice::from_ref(&inner.part),
                std::slice::from_ref(&inner.stamp),
            ),
            None => (&self.parts, &self.stamps),
        }
    }
    pub(crate) fn check_backing(&self) -> Result<()> {
        if let Some(inner) = &self.backing
            && stamp(&inner.part)? != inner.stamp
        {
            return Err(Error::new(Code::Changed, "中间层文件已变化，请重新打开"));
        }
        Ok(())
    }
}

pub(crate) fn open(mut outer: Archive, c: &Control) -> Result<Archive> {
    if !matches!(
        outer.format,
        Format::Gzip | Format::Bzip2 | Format::Xz | Format::Zstd
    ) {
        return Ok(outer);
    }
    let name = outer
        .path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let suffix = [
        ".tgz",
        ".tar.gz",
        ".tar.bz2",
        ".tar.xz",
        ".tar.zst",
        ".tar.zstd",
    ]
    .iter()
    .any(|ext| name.ends_with(ext));
    let [entry] = outer.entries.as_slice() else {
        return Ok(outer);
    };
    let try_tar = suffix || entry.path.to_ascii_lowercase().ends_with(".tar");
    if !try_tar && entry.size.is_some() {
        return Ok(outer);
    }
    let stage = Stage::open(&std::env::temp_dir())?;
    let mut reservation = Reservation::acquire(stage.path(), entry.size)?;
    let size = reservation.0;
    c.stage("限量展开单流", entry.size)?;
    let part = stage.path().join("inner.tar");
    let item = FileItem {
        disk: part.clone(),
        path: entry.path.clone(),
        size,
        index: entry.index,
        ..Default::default()
    };
    Run {
        mode: Mode::Extract,
        format: outer.format,
        parts: &outer.parts,
        stamps: &outer.stamps,
        test_entries: &[],
        items: &[item],
        password: None,
        output: None,
        stage: Some(&stage),
        settings: None,
    }
    .execute(c)?;
    outer.check_source()?;
    stage.seal(&part)?;
    let info = stamp(&part)?;
    if info.size > size || entry.size.is_some_and(|n| n != info.size) {
        return Err(Error::new(Code::Corrupt, "中间层大小与索引不符"));
    }
    // 只采用受写入上限约束的实际字节数，不用估计大小替代校验。
    reservation.shrink(info.size);
    outer.entries[0].size = Some(info.size);
    if !try_tar {
        return Ok(outer);
    }
    c.stage("读取 TAR 目录", None)?;
    let inner = Run {
        mode: Mode::List,
        format: Format::Tar,
        parts: std::slice::from_ref(&part),
        stamps: std::slice::from_ref(&info),
        test_entries: &[],
        items: &[],
        password: None,
        output: None,
        stage: None,
        settings: None,
    }
    .execute(c);
    let index = match inner {
        Ok(index) => index,
        // 错误的复合后缀不能使一个正常的单流无法读取。
        Err(err) if matches!(err.code, Code::Unsupported | Code::Corrupt) => return Ok(outer),
        Err(err) => return Err(err),
    };
    outer.format = Format::Tar;
    outer.entries = index.entries;
    outer.warnings += index.warnings;
    outer.metadata_lock = true;
    outer.backing = Some(Arc::new(Backing {
        _stage: stage,
        _reservation: reservation,
        part,
        stamp: info,
    }));
    outer.check_source()?;
    Ok(outer)
}
