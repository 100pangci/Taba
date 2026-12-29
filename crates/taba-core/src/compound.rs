//! 单流外层最多展开一次。用户操作始终绑定外层文件，SDK 读取受控的中间文件。
use crate::{
    engine::{FileItem, Mode, Run},
    *,
};
use std::{path::PathBuf, sync::Arc};

pub(crate) struct Backing {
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
    const LIMIT: u64 = 512 * 1024 * 1024;
    if entry.size.is_some_and(|n| n > LIMIT) {
        return Err(Error::new(Code::Limit, "复合归档中间层超过 512 MiB"));
    }
    let stage = Stage::open(&std::env::temp_dir())?;
    let size = entry.size.unwrap_or(LIMIT);
    check_space(stage.path(), size)?;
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
    if info.size > LIMIT || entry.size.is_some_and(|n| n != info.size) {
        return Err(Error::new(Code::Corrupt, "中间层大小与索引不符"));
    }
    // 只采用受写入上限约束的实际字节数，不用估计大小替代校验。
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
        part,
        stamp: info,
    }));
    outer.check_source()?;
    Ok(outer)
}
