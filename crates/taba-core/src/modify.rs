use crate::{
    engine::{FileItem, Mode, Run},
    extract::{hash, hash_open, read_for_replacement, unpack},
    *,
};
#[cfg(not(target_os = "linux"))]
use std::fs::File;
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::Path,
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct DeleteRequest {
    pub selection: Selection,
    pub indices: Vec<u32>,
}
impl DeleteRequest {
    pub fn prepare(a: &Archive, selection: Selection) -> Result<Self> {
        Self::prepare_with_control(a, selection, &Control::default())
    }
    pub fn prepare_with_control(a: &Archive, selection: Selection, c: &Control) -> Result<Self> {
        c.begin("stage.delete", None)?;
        if let Some(reason) = a.delete_block() {
            return Err(Error::msg(Code::ReadOnly, reason).at(&a.path));
        }
        if selection.entries.is_empty() {
            return Err(Error::option("modify.selection"));
        }
        extract::check_index(a, Some(c))?;
        a.check_layout(c)?;
        let mut indices = Vec::new();
        extract::visit_selection(a, &selection, Some(c), |index, _| indices.push(index))?;
        if indices.is_empty() || indices.len() >= a.entries.len() {
            return Err(Error::option("modify.empty"));
        }
        Ok(Self { selection, indices })
    }
}
pub(crate) fn duplicate(tmp: &Stage, source: &Path, copy: &Path, c: &Control) -> Result<()> {
    #[cfg(target_os = "linux")]
    let mut file = linux::open(source, libc::O_RDONLY | libc::O_NONBLOCK)?;
    #[cfg(not(target_os = "linux"))]
    let mut file = File::open(source).map_err(|e| Error::io(e, source))?;
    let mut dest = tmp.create(copy)?;
    c.begin("stage.copy", Some(file.metadata()?.len()))?;
    let mut buf = vec![0; 256 * 1024];
    loop {
        c.check()?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        dest.write_all(&buf[..n])?;
        c.update(|p| {
            p.bytes += n as u64;
            p.done += n as u64
        })?;
    }
    dest.sync_all()?;
    drop(dest);
    tmp.seal(copy)
}
fn verify_retained(
    before: &Archive,
    after: &Archive,
    keep: &[FileItem],
    dir: &Path,
    c: &Control,
) -> Result<()> {
    let fail = || Error::msg(Code::Corrupt, "modify.retained").at(&before.path);
    if after.entries.len() != keep.len() || before.format != after.format || after.warnings != 0 {
        return Err(fail());
    }
    extract::check_index(after, Some(c))?;
    let by_name = after
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e))
        .collect::<HashMap<_, _>>();
    let mut bytes = 0u64;
    for file in keep {
        let old = &before.entries[file.index as usize];
        let new = by_name.get(old.path.as_str()).ok_or_else(fail)?;
        if old.raw_path() != new.raw_path()
            || old.kind != new.kind
            || old.size != new.size
            || old.crc != new.crc
            || old.created != new.created
            || old.accessed != new.accessed
            || old.modified != new.modified
            || old.attributes != new.attributes
            || old.encrypted != new.encrypted
            || old.link != new.link
        {
            return Err(fail());
        }
        bytes = bytes.saturating_add(old.size.unwrap_or(0));
    }
    check_space(dir, bytes.saturating_mul(2))?;
    Stage::scratch(dir, |original| {
        Stage::scratch(dir, |updated| {
            unpack(
                before,
                &keep.iter().map(|f| f.index).collect::<Vec<_>>(),
                original,
                None,
                c,
            )?;
            unpack(
                after,
                &after.entries.iter().map(|e| e.index).collect::<Vec<_>>(),
                updated,
                None,
                c,
            )?;
            c.begin("stage.verify", Some(keep.len() as u64))?;
            for (i, file) in keep.iter().enumerate() {
                let e = &before.entries[file.index as usize];
                c.update(|p| {
                    p.done = i as u64;
                    p.item = e.path.clone();
                    p.items = i as u64;
                })?;
                if !e.dir() {
                    let new = by_name[e.path.as_str()];
                    let left = original.path().join(e.index.to_string());
                    let right = updated.path().join(new.index.to_string());
                    let _old = original.open_owned(&left, false)?;
                    let _new = updated.open_owned(&right, false)?;
                    if hash(&left, c)? != hash(&right, c)? {
                        return Err(fail());
                    }
                }
            }
            Ok(())
        })
    })
}
pub fn delete(a: &Archive, req: &DeleteRequest, c: &Control) -> Result<Report> {
    let source = &a.path;
    #[cfg(any(windows, target_os = "linux"))]
    let _reservation = crate::queue::reserve(source, c)?;
    let dir = source
        .parent()
        .ok_or_else(|| Error::option("modify.source"))?;
    let _guard = DirGuard::take(dir, false)?;
    a.check_source()?;
    if DeleteRequest::prepare_with_control(a, req.selection.clone(), c)? != *req {
        return Err(Error::msg(Code::Changed, "modify.changed").at(source));
    }
    let remove = req.indices.iter().copied().collect::<HashSet<_>>();
    let keep = a
        .entries
        .iter()
        .filter(|e| !remove.contains(&e.index))
        .map(|e| FileItem {
            index: e.index,
            path: e.path.clone(),
            dir: e.dir(),
            size: e.size.unwrap_or(0),
            ..FileItem::default()
        })
        .collect::<Vec<_>>();
    let stamps = &a.stamps[0];
    check_space(dir, stamps.size.saturating_mul(2)).map_err(|e| e.space_at(source))?;
    Stage::write(dir, |tmp| {
        let suffix = a.format.extension();
        let copy = tmp.path().join(format!("original.{suffix}"));
        let new = tmp.path().join(format!("updated.{suffix}"));
        duplicate(tmp, source, &copy, c)?;
        let digest = hash(&copy, c)?;
        a.check_source()?;
        let cloned = list(&copy, None, c)?;
        if cloned.entries != a.entries {
            return Err(Error::msg(Code::Changed, "modify.directory").at(source));
        }
        test(&cloned, None, c)?;
        c.begin("stage.keep", None)?;
        Run {
            mode: Mode::Retain,
            format: a.format,
            parts: &cloned.parts,
            stamps: &cloned.stamps,
            test_entries: &[],
            items: &keep,
            password: None,
            output: Some(&new),
            stage: Some(tmp),
            settings: None,
        }
        .execute(c)?;
        #[cfg(target_os = "linux")]
        update::preserve_mode(a, &tmp.open_owned(&new, false)?)?;
        tmp.seal(&new)?;
        let updated = list(&new, None, c)?;
        test(&updated, None, c)?;
        verify_retained(&cloned, &updated, &keep, tmp.path(), c)?;
        c.begin("stage.original", None)?;
        a.check_source()?;
        // Keep the verified object open through publication. On Linux the
        // exchange rechecks bytes and writers on the displaced inode.
        let original = read_for_replacement(source, stamps)?;
        #[cfg(windows)]
        update::permissions(&original, source)?;
        if hash_open(&original, c)? != digest {
            return Err(Error::msg(Code::Changed, "modify.checksum").at(source));
        }
        #[cfg(target_os = "linux")]
        _guard.verify(dir)?;
        c.commit()?;
        let saved = tmp.path().join(format!("restore.{suffix}"));
        tmp.swap(
            &new,
            source,
            stamps,
            &saved,
            Prior::Archive(&ArchiveSwap::new(digest)),
        )?;
        drop(original);
        Ok(Report {
            completed: req
                .indices
                .iter()
                .map(|&i| a.entries[i as usize].path.clone())
                .collect(),
            ..Report::default()
        })
    })
    .map_err(|e| e.space_at(source))
}
