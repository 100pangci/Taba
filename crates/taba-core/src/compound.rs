//! 单流外层最多展开一次。用户操作始终绑定外层文件，SDK 读取受控的中间文件。
use crate::{
    engine::{FileItem, Mode, Run},
    *,
};
use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{Arc, mpsc},
};

thread_local! {
    // Only the presentation thread hands off final releases. A CLI operation
    // and workers retain synchronous cleanup, including error paths.
    static CLEANUP: RefCell<Option<mpsc::Sender<Stage>>> = const { RefCell::new(None) };
}

/// Run the UI with a scoped drop worker for nested and compound archives.
/// A released stage keeps its reservation, so the total (including queued
/// removals) is still bounded by the same 64 leases and 8 GiB ceiling.
pub fn with_archive_cleanup<T>(run: impl FnOnce() -> T) -> T {
    struct Restore(Option<mpsc::Sender<Stage>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CLEANUP.set(self.0.take());
        }
    }
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel::<Stage>();
        scope.spawn(move || {
            Stage::sweep_layers();
            for stage in rx {
                drop(stage);
            }
        });
        let _restore = Restore(CLEANUP.replace(Some(tx)));
        run()
    })
}

pub(crate) struct Backing {
    pub(crate) stage: Option<Stage>,
    pub(crate) part: PathBuf,
    pub(crate) stamp: Stamp,
}
impl Backing {
    pub(crate) fn open(&self) -> Result<std::fs::File> {
        self.stage
            .as_ref()
            .ok_or_else(|| Error::msg(Code::Changed, "compound.changed"))?
            .open_owned(&self.part, false)
    }
    pub(crate) fn pin(&mut self, member: &Entry) -> Result<()> {
        self.stage
            .as_mut()
            .ok_or_else(|| Error::msg(Code::Changed, "compound.changed"))?
            .pin_layer(Some(member.index), &self.stamp)
            .map_err(|e| e.at(&member.path))
    }
}
impl Drop for Backing {
    fn drop(&mut self) {
        let _ = CLEANUP.try_with(|queue| {
            if let Some(tx) = queue.borrow().as_ref()
                && let Some(stage) = self.stage.take()
            {
                // On disconnection the SendError itself drops the stage.
                let _ = tx.send(stage);
            }
        });
    }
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
            && (inner.open().is_err() || stamp(&inner.part).as_ref().ok() != Some(&inner.stamp))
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
        ".tbz2",
        ".txz",
        ".tzst",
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
    let mut stage = Stage::reading()?;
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
    stage.pin_layer(None, &info)?;
    outer.backing = Some(Arc::new(Backing {
        stage: Some(stage),
        part,
        stamp: info,
    }));
    outer.check_source_with(c)?;
    Ok(outer)
}
