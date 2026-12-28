//! One flat, exclusively named scratch directory per transaction.
//! A random name alone does not authorize recursive deletion. Record each
//! file's identity on the handle that created it. Never follow foreign paths.
use crate::{
    extract::{place_new, replace},
    *,
};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const NOTICE: &str = "Taba 暂存说明.txt";
const MESSAGE: &str = "Taba · 任务暂存区\r\n\r\n请先确认所有 Taba 进程的任务已经结束。任务仍可能在使用这里的文件。\r\n如果任务意外中断，请保留原件与本目录，在副本上测试压缩包并核对内容。\r\n数字文件可能是部分解压的数据。original、restore 和 saved 开头的文件可能是原件或备份。\r\n内容可能未加密。请勿直接执行、分享或把此目录加入新包。\r\nTaba 不会在下次启动时自动清理本目录。\r\n";

struct Member {
    id: u128,
    // Once verified, a file must stay unchanged through handoff.
    sealed: Option<Stamp>,
}

pub(crate) struct Stage {
    dir: PathBuf,
    id: u128,
    guard: Option<DirGuard>,
    members: Mutex<HashMap<OsString, Member>>,
    preserve: AtomicBool,
}
fn changed(p: &Path) -> Error {
    Error::new(Code::Changed, "暂存对象发生变化，已停止交付").at(p)
}
impl Stage {
    /// A hint for directory listings, never a grant to delete or overwrite.
    pub(crate) fn marked(path: &Path) -> bool {
        path.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
            s.len() == 22
                && s.as_bytes()[..6].eq_ignore_ascii_case(b".taba-")
                && s[6..].bytes().all(|b| b.is_ascii_alphanumeric())
        }) && fs::symlink_metadata(path.join(NOTICE)).is_ok_and(|m| m.is_file() && !reparse(&m))
    }

    pub(crate) fn reject_source(path: &Path) -> Result<()> {
        if Self::marked(path) {
            return Err(Error::new(
                Code::UnsafePath,
                "来源含任务暂存目录，可能有未加密数据。请先核对暂存说明并另选来源",
            )
            .at(path));
        }
        Ok(())
    }
    fn open(base: &Path) -> Result<Self> {
        let _parent = DirGuard::take(base, false)?;
        let dir = tempfile::Builder::new()
            .prefix(".taba-")
            .rand_bytes(16)
            .tempdir_in(base)
            .map_err(|e| Error::io(e, base))?
            .keep();
        let guard = DirGuard::take(&dir, false)?;
        let id = stamp(&dir)?.id;
        let stage = Self {
            dir,
            id,
            guard: Some(guard),
            members: Mutex::default(),
            preserve: AtomicBool::new(false),
        };
        // Fixed, non-sensitive instructions survive abrupt process termination.
        // No user-supplied paths, input names or secrets are stored here.
        let note = stage.dir.join(NOTICE);
        let mut file = stage.create(&note)?;
        file.write_all(MESSAGE.as_bytes())?;
        file.sync_all()?;
        drop(file);
        stage.seal(&note)?;
        Ok(stage)
    }

    pub(crate) fn write(
        base: &Path,
        work: impl FnOnce(&Stage) -> Result<Report>,
    ) -> Result<Report> {
        Self::with(base, work, Some)
    }
    pub(crate) fn scratch<T>(base: &Path, work: impl FnOnce(&Stage) -> Result<T>) -> Result<T> {
        Self::with(base, work, |_| None)
    }
    fn with<T>(
        base: &Path,
        work: impl FnOnce(&Stage) -> Result<T>,
        report: impl FnOnce(T) -> Option<Report>,
    ) -> Result<T> {
        let mut stage = Self::open(base)?;
        let result = work(&stage);
        if stage.clean() {
            return result;
        }
        let notice = format!("有待核对的暂存文件，已保留目录 {}", stage.path().display());
        match result {
            Ok(data) => {
                let mut error = Error::new(Code::Changed, notice).at(stage.path());
                error.partial = report(data).map(Box::new);
                Err(error)
            }
            Err(mut error) => {
                error.message.push_str(" · ");
                error.message.push_str(&notice);
                Err(error)
            }
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.dir
    }

    fn leaf<'a>(&self, path: &'a Path) -> Result<&'a std::ffi::OsStr> {
        path.file_name()
            .filter(|_| path.parent() == Some(self.path()))
            .ok_or_else(|| changed(path))
    }
    pub(crate) fn record(&self, path: &Path, id: u128) -> Result<()> {
        let name = self.leaf(path)?;
        let mut files = self.members.lock().unwrap();
        if id == 0 || files.contains_key(name) {
            return Err(changed(path));
        }
        files.insert(name.to_owned(), Member { id, sealed: None });
        Ok(())
    }
    pub(crate) fn create(&self, path: &Path) -> Result<File> {
        self.leaf(path)?;
        let f = File::create_new(path).map_err(|e| Error::io(e, path))?;
        self.record(path, file_identity(&f, path)?)?;
        Ok(f)
    }
    /// Check the exact handle before changing a time or using bytes for publication.
    pub(crate) fn open_owned(&self, path: &Path, write: bool) -> Result<File> {
        let name = self.leaf(path)?;
        let mut opts = File::options();
        opts.read(true).write(write);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::*;
            opts.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let f = opts.open(path).map_err(|e| Error::io(e, path))?;
        let id = file_identity(&f, path)?;
        let members = self.members.lock().unwrap();
        let m = members.get(name).ok_or_else(|| changed(path))?;
        if id != m.id
            || m.sealed
                .as_ref()
                .is_some_and(|s| stamp(path).as_ref().ok() != Some(s))
        {
            return Err(changed(path));
        }
        Ok(f)
    }
    pub(crate) fn seal(&self, path: &Path) -> Result<()> {
        let current = stamp(path)?;
        let mut members = self.members.lock().unwrap();
        let m = members
            .get_mut(self.leaf(path)?)
            .ok_or_else(|| changed(path))?;
        if m.id != current.id || m.sealed.as_ref().is_some_and(|s| *s != current) {
            return Err(changed(path));
        }
        m.sealed = Some(current);
        Ok(())
    }
    pub(crate) fn publish(&self, from: &Path, to: &Path) -> Result<()> {
        self.seal(from)?;
        let _verified = self.open_owned(from, false)?;
        place_new(from, to)
    }
    pub(crate) fn swap(&self, from: &Path, to: &Path, before: &Stamp, saved: &Path) -> Result<()> {
        self.leaf(saved)?;
        if existing(saved)?.is_some() {
            return Err(changed(saved));
        }
        // ReplaceFileW opens its replacement exclusively. Close the staging
        // read handle before the call and verify the new file ID afterwards.
        self.seal(from)?;
        let expected = self.members.lock().unwrap()[self.leaf(from)?].id;
        match replace(from, to, before, saved) {
            Ok(()) if stamp(to).ok().is_some_and(|s| s.id == expected) => {
                self.record(saved, before.id)
            }
            Ok(()) => {
                self.preserve.store(true, Ordering::Release);
                Err(changed(to))
            }
            Err(e) => {
                // Keep all possible recovery copies if Windows partially moved
                // the original or a different object appeared during replacement.
                if !matches!(existing(saved), Ok(None)) || !to.exists() {
                    self.preserve.store(true, Ordering::Release);
                }
                Err(e)
            }
        }
    }

    fn clean(&mut self) -> bool {
        let Some(mut guard) = self.guard.take() else {
            return true;
        };
        if self.preserve.load(Ordering::Acquire)
            || stamp(self.path()).ok().is_none_or(|v| v.id != self.id)
        {
            return false;
        }
        // Published items have already been moved out. Enumerate only what
        // remains, and leave unrecognized entries (including subtrees) alone.
        let Ok(list) = fs::read_dir(self.path()) else {
            return false;
        };
        let members = self.members.get_mut().unwrap_or_else(|v| v.into_inner());
        let mut ok = true;
        for entry in list {
            let Ok(entry) = entry else {
                ok = false;
                continue;
            };
            if entry.file_name() == NOTICE {
                continue;
            }
            let Some(record) = members.get(&entry.file_name()) else {
                ok = false;
                continue;
            };
            if record
                .sealed
                .as_ref()
                .is_some_and(|s| stamp(&entry.path()).as_ref().ok() != Some(s))
                || !remove_verified(&entry.path(), record.id, false)
            {
                ok = false;
            }
        }
        if !ok {
            return false;
        }
        let note = self.dir.join(NOTICE);
        if let Some(record) = members.get(std::ffi::OsStr::new(NOTICE))
            && (record
                .sealed
                .as_ref()
                .is_some_and(|s| stamp(&note).as_ref().ok() != Some(s))
                || !remove_verified(&note, record.id, false))
        {
            return false;
        }
        guard.release_leaf();
        remove_verified(&self.dir, self.id, true)
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        self.clean();
    }
}

#[cfg(windows)]
fn remove_verified(path: &Path, expected: u128, dir: bool) -> bool {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    let Ok(file) = File::options()
        .access_mode(FILE_READ_ATTRIBUTES | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
    else {
        return false;
    };
    if file_identity(&file, path).ok() != Some(expected)
        || file
            .metadata()
            .ok()
            .is_none_or(|m| m.is_dir() != dir || reparse(&m))
    {
        return false;
    }
    // The same open handle is used for inspection and removal. No path
    // lookup follows the identity check. Directories must already be empty.
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            std::mem::size_of_val(&info) as u32,
        ) != 0
    }
}

#[cfg(not(windows))]
fn remove_verified(_path: &Path, _expected: u128, _dir: bool) -> bool {
    // No publication or deletion before a platform adapter is implemented.
    false
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;
    fn sandbox() -> tempfile::TempDir {
        std::fs::create_dir_all("../../qa").unwrap();
        tempfile::tempdir_in(normal(Path::new("../../qa")).unwrap()).unwrap()
    }
    #[test]
    fn replaced_numeric_output_is_never_published_or_removed() {
        let tmp = sandbox();
        let dest = tmp.path().join("payload.txt");
        let stranger = tmp.path().join("stranger.txt");
        fs::write(&stranger, b"other").unwrap();
        let e = Stage::write(tmp.path(), |stage| {
            let owned = stage.path().join("11");
            stage.create(&owned)?.write_all(b"owned")?;
            stage.seal(&owned)?;
            fs::rename(&owned, tmp.path().join("moved"))?;
            fs::rename(&stranger, &owned)?;
            stage.publish(&owned, &dest)?;
            Ok(Report::default())
        })
        .unwrap_err();
        assert_eq!(e.code, Code::Changed);
        assert!(!dest.exists());
        let original = e.path.unwrap();
        assert!(e.message.contains("已保留目录"));
        assert_eq!(fs::read(original).unwrap(), b"other");
    }
    #[test]
    fn foreign_backup_cannot_be_replaced_even_on_authorized_overwrite() {
        let tmp = sandbox();
        let dest = tmp.path().join("destination");
        fs::write(&dest, b"keep").unwrap();
        let before = stamp(&dest).unwrap();
        let e = Stage::write(tmp.path(), |stage| {
            let owned = stage.path().join("new");
            let backup = stage.path().join("saved-4");
            stage.create(&owned)?.write_all(b"owned")?;
            stage.seal(&owned)?;
            fs::write(&backup, b"unrelated")?;
            stage.swap(&owned, &dest, &before, &backup)?;
            Ok(Report::default())
        })
        .unwrap_err();
        assert_eq!(e.code, Code::Changed);
        assert_eq!(fs::read(&dest).unwrap(), b"keep");
        let backup = PathBuf::from(e.path.unwrap());
        assert_eq!(fs::read(&backup).unwrap(), b"unrelated");
        assert!(!backup.with_file_name("new").exists());
    }
    #[test]
    fn recovery_keeps_completed_inventory_and_unrelated_subtree() {
        let tmp = sandbox();
        let dest = tmp.path().join("payload.txt");
        let error = Stage::write(tmp.path(), |stage| {
            let owned = stage.path().join("new");
            stage.create(&owned)?.write_all(b"owned")?;
            stage.seal(&owned)?;
            stage.publish(&owned, &dest)?;
            let folder = stage.path().join("unknown");
            fs::create_dir(&folder)?;
            fs::write(folder.join("data"), b"unrelated")?;
            Ok(Report {
                completed: vec!["payload.txt".into()],
                ..Default::default()
            })
        })
        .unwrap_err();
        assert_eq!(error.exit_code(), 4, "{error:?}");
        assert_eq!(error.partial.unwrap().completed, ["payload.txt"]);
        assert_eq!(fs::read(&dest).unwrap(), b"owned");
        let leftover = PathBuf::from(error.path.unwrap());
        assert_eq!(
            fs::read(leftover.join("unknown/data")).unwrap(),
            b"unrelated"
        );
    }
}
