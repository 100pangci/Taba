//! 单流外层最多展开一次。用户操作始终绑定外层文件，SDK 读取受控的中间文件。
use crate::{
    engine::{FileItem, Mode, Run},
    *,
};
use std::{path::PathBuf, sync::Arc};

pub(crate) struct Backing {
    pub(crate) _stage: Stage,
    pub(crate) part: PathBuf,
    pub(crate) stamp: Stamp,
}
impl std::fmt::Debug for Backing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Backing")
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
        if let Some(parent) = &self.parent {
            parent.check_backing()?;
        }
        if let Some(inner) = &self.backing
            && (inner._stage.open_owned(&inner.part, false).is_err()
                || stamp(&inner.part).as_ref().ok() != Some(&inner.stamp))
        {
            return Err(Error::msg(Code::Changed, "compound.changed"));
        }
        Ok(())
    }
}

pub(crate) fn open(mut outer: Archive, hint: &std::path::Path, c: &Control) -> Result<Archive> {
    if !matches!(
        outer.format,
        Format::Gzip | Format::Bzip2 | Format::Xz | Format::Zstd
    ) {
        return Ok(outer);
    }
    let name = hint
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
    let size = stage.reserve(entry.size)?;
    c.begin("stage.stream", entry.size)?;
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
    outer.check_source_with(c)?;
    stage.seal(&part)?;
    let info = stamp(&part)?;
    if info.size > size || entry.size.is_some_and(|n| n != info.size) {
        return Err(Error::msg(Code::Corrupt, "compound.size"));
    }
    // 只采用受写入上限约束的实际字节数，不用估计大小替代校验。
    stage.measured(info.size)?;
    outer.entries[0].size = Some(info.size);
    if !try_tar {
        return Ok(outer);
    }
    c.begin("stage.tar", None)?;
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
    outer.check_source_with(c)?;
    Ok(outer)
}
