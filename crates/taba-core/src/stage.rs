//! One flat, exclusively named scratch directory per transaction.
//! A random name alone does not authorize recursive deletion. Record each
//! file's identity on the handle that created it. Never follow foreign paths.
#[cfg(not(target_os = "linux"))]
use crate::extract::place_new;
use crate::{extract::replace, *};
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

mod reading;

const NOTICE: &str = "Taba 暂存说明.txt";

struct Member {
    id: u128,
    // Once verified, a file must stay unchanged through handoff.
    sealed: Option<Stamp>,
    // Originals moved by an overwrite require a final writer check.
    displaced: bool,
}

impl Member {
    fn unchanged(&self, path: &Path) -> bool {
        match &self.sealed {
            Some(expected) => stamp(path).as_ref().ok() == Some(expected),
            None => !self.displaced,
        }
    }
}

pub(crate) struct Stage {
    dir: PathBuf,
    id: u128,
    guard: Option<DirGuard>,
    members: Mutex<HashMap<OsString, Member>>,
    preserve: AtomicBool,
    lease: Mutex<Option<Reservation>>,
    reader: Option<File>,
}

/// A reservation is owned by its stage. An Arc clone of a nested archive,
/// a preview or a background reader never double-counts that stage.
const MAX_TEMP: u64 = 8 * 1024 * 1024 * 1024;
static RESERVED: Mutex<(u64, usize)> = Mutex::new((0, 0));
pub(crate) struct Reservation(u64);
impl Reservation {
    fn acquire(dir: &Path, known: Option<u64>, ceiling: u64) -> Result<Self> {
        let free = fs2::available_space(dir).map_err(|e| Error::io(e, dir))?;
        let mut used = RESERVED.lock().unwrap_or_else(|e| e.into_inner());
        let limit = MAX_TEMP.min(free / 2).saturating_sub(used.0).min(ceiling);
        let need = known.unwrap_or(limit);
        if limit == 0 || need > limit || used.1 >= 64 {
            return Err(Error::localized(
                Code::Limit,
                "error.compound",
                [("size", size(limit))],
            ));
        }
        used.0 += need;
        used.1 += 1;
        Ok(Self(need))
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        let mut used = RESERVED.lock().unwrap_or_else(|e| e.into_inner());
        used.0 -= self.0;
        used.1 -= 1;
    }
}
impl Stage {
    /// Call before handing the limit to the SDK. It enforces this for both
    /// streamed writes and SetSize, including entries without a known size.
    pub(crate) fn reserve(&self, known: Option<u64>) -> Result<u64> {
        self.reserve_within(known, MAX_TEMP)
    }
    pub(crate) fn retain_budget(&self) -> Option<Reservation> {
        self.lease.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
    pub(crate) fn reserve_within(&self, known: Option<u64>, ceiling: u64) -> Result<u64> {
        let mut lease = self.lease.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(active) = lease.as_ref() {
            return Ok(active.0);
        }
        let reservation = Reservation::acquire(&self.dir, known, ceiling)?;
        let limit = reservation.0;
        *lease = Some(reservation);
        Ok(limit)
    }
    pub(crate) fn measured(&self, bytes: u64) -> Result<()> {
        let mut lease = self.lease.lock().unwrap_or_else(|e| e.into_inner());
        let item = lease
            .as_mut()
            .ok_or_else(|| Error::msg(Code::Internal, "compound.size"))?;
        if bytes > item.0 {
            return Err(Error::msg(Code::Limit, "compound.size"));
        }
        RESERVED.lock().unwrap_or_else(|e| e.into_inner()).0 -= item.0 - bytes;
        item.0 = bytes;
        Ok(())
    }
}
fn changed(p: &Path) -> Error {
    Error::msg(Code::Changed, "stage.changed").at(p)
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
            return Err(Error::msg(Code::UnsafePath, "stage.source").at(path));
        }
        Ok(())
    }
    pub(crate) fn open(base: &Path) -> Result<Self> {
        let _parent = DirGuard::take(base, false)?;
        #[cfg(target_os = "linux")]
        let base_anchor = _parent.anchor();
        #[cfg(not(target_os = "linux"))]
        let base_anchor = base;
        let mut builder = tempfile::Builder::new();
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = builder
            .prefix(".taba-")
            .rand_bytes(16)
            .tempdir_in(base_anchor)
            .map_err(|e| Error::io(e.kind().into(), base))?
            .keep();
        #[cfg(target_os = "linux")]
        let dir = {
            _parent.verify(base)?;
            base.join(dir.file_name().unwrap())
        };
        let guard = DirGuard::take(&dir, false)?;
        let id = stamp(&dir)?.id;
        let stage = Self {
            dir,
            id,
            guard: Some(guard),
            members: Mutex::default(),
            preserve: AtomicBool::new(false),
            lease: Mutex::default(),
            reader: None,
        };
        // Fixed, non-sensitive instructions survive abrupt process termination.
        // No user-supplied paths, input names or secrets are stored here.
        let note = stage.dir.join(NOTICE);
        let mut file = stage.create(&note)?;
        static INSTRUCTIONS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            [
                Language::Chinese.text("stage.instructions"),
                Language::English.text("stage.instructions"),
            ]
            .concat()
        });
        file.write_all(INSTRUCTIONS.as_bytes())?;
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
        let mut stage =
            Self::open(base).map_err(|e| Error::msg(e.code, "dir.output").at(base).caused_by(e))?;
        let result = work(&stage);
        if stage.clean() {
            return result;
        }
        let args = [("path", stage.path().display().to_string())];
        match result {
            Ok(data) => {
                let mut error =
                    Error::localized(Code::Changed, "error.retained", args).at(stage.path());
                error.partial = report(data).map(Box::new);
                Err(error)
            }
            Err(mut cause) => {
                let mut error = Error::localized(cause.code, "error.retained_after", args);
                error.partial = cause.partial.take();
                error.path = cause.path.take();
                Err(error.caused_by(cause))
            }
        }
    }

    /// 将数字输出交给进程内 SDK 时，使用持有到回调结束的目录描述符。
    #[cfg(target_os = "linux")]
    pub(crate) fn engine_path(&self, path: &Path) -> Result<PathBuf> {
        let guard = self.guard.as_ref().ok_or_else(|| changed(path))?;
        guard.verify(&self.dir)?;
        Ok(guard.anchor().join(self.leaf(path)?))
    }
    #[cfg(target_os = "linux")]
    pub(crate) fn checked_dir(&self) -> Result<&DirGuard> {
        let guard = self.guard.as_ref().ok_or_else(|| changed(&self.dir))?;
        guard.verify(&self.dir)?;
        Ok(guard)
    }
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn checked_dir(&self) -> Result<&DirGuard> {
        let guard = self.guard.as_ref().ok_or_else(|| changed(&self.dir))?;
        if stamp(&self.dir)?.id != self.id {
            return Err(changed(&self.dir));
        }
        Ok(guard)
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
        files.insert(
            name.to_owned(),
            Member {
                id,
                sealed: None,
                displaced: false,
            },
        );
        Ok(())
    }
    pub(crate) fn create(&self, path: &Path) -> Result<File> {
        self.leaf(path)?;
        #[cfg(target_os = "linux")]
        let f = {
            use std::os::unix::fs::OpenOptionsExt;
            File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(self.engine_path(path)?)
                .map_err(|e| Error::io(e, path))?
        };
        #[cfg(not(target_os = "linux"))]
        let f = File::create_new(path).map_err(|e| Error::io(e, path))?;
        self.record(path, file_identity(&f, path)?)?;
        Ok(f)
    }
    /// Check the exact handle before changing a time or using bytes for publication.
    pub(crate) fn open_owned(&self, path: &Path, write: bool) -> Result<File> {
        let name = self.leaf(path)?;
        #[cfg(target_os = "linux")]
        let f = linux::open(
            path,
            libc::O_NONBLOCK | if write { libc::O_RDWR } else { libc::O_RDONLY },
        )?;
        #[cfg(not(target_os = "linux"))]
        let f = {
            let mut opts = File::options();
            opts.read(true).write(write);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                use windows_sys::Win32::Storage::FileSystem::*;
                opts.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
            }
            opts.open(path).map_err(|e| Error::io(e, path))?
        };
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
        self.publish_to(from, to, None)
    }
    pub(crate) fn publish_to(
        &self,
        from: &Path,
        to: &Path,
        expected: Option<&DirGuard>,
    ) -> Result<()> {
        let apply = || self.publish_inner(from, to, expected);
        #[cfg(any(windows, target_os = "linux"))]
        {
            crate::queue::journal::deliver(from, to, apply)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            apply()
        }
    }
    fn publish_inner(&self, from: &Path, to: &Path, expected: Option<&DirGuard>) -> Result<()> {
        self.seal(from)?;
        let verified = self.open_owned(from, false)?;
        #[cfg(target_os = "linux")]
        {
            linux::publish(from, to, &verified, None, expected).map(drop)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _verified = (verified, expected);
            place_new(from, to)
        }
    }
    pub(crate) fn swap(
        &self,
        from: &Path,
        to: &Path,
        before: &Stamp,
        saved: &Path,
        prior: Prior<'_>,
    ) -> Result<()> {
        let apply = || self.swap_inner(from, to, before, saved, prior);
        #[cfg(any(windows, target_os = "linux"))]
        {
            crate::queue::journal::deliver(from, to, apply)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            apply()
        }
    }
    fn swap_inner(
        &self,
        from: &Path,
        to: &Path,
        before: &Stamp,
        saved: &Path,
        prior: Prior<'_>,
    ) -> Result<()> {
        self.leaf(saved)?;
        if existing(saved)?.is_some() {
            return Err(changed(saved));
        }
        // ReplaceFileW opens its replacement exclusively. Close the staging
        // read handle before the call and verify the new file ID afterwards.
        self.seal(from)?;
        let expected = self.members.lock().unwrap()[self.leaf(from)?].id;
        #[cfg(target_os = "linux")]
        let verified = self.open_owned(from, false)?;
        #[cfg(target_os = "linux")]
        let mut rolled_back = None;
        match replace(
            from,
            to,
            before,
            saved,
            prior,
            #[cfg(target_os = "linux")]
            &verified,
            #[cfg(target_os = "linux")]
            &mut rolled_back,
        ) {
            Ok(backup)
                if backup.id == before.id && stamp(to).ok().is_some_and(|s| s.id == expected) =>
            {
                // Never discard a backup modified via a still-open descriptor
                // after verification, including during post-publication tests.
                self.record(saved, before.id)?;
                let mut members = self.members.lock().unwrap();
                let record = members.get_mut(self.leaf(saved)?).unwrap();
                record.sealed = Some(backup);
                record.displaced = true;
                Ok(())
            }
            Ok(_) => {
                self.preserve.store(true, Ordering::Release);
                Err(changed(to))
            }
            Err(e) => {
                // An exchange followed by a verified rollback changes ctime.
                // Only accept that exact returned stamp for normal cleanup.
                #[cfg(target_os = "linux")]
                if let Some(staged) = rolled_back
                    && let Some(member) = self.members.lock().unwrap().get_mut(self.leaf(from)?)
                    && let Some(sealed) = &mut member.sealed
                    && staged.id == member.id
                {
                    sealed.changed = staged.changed;
                }
                // Keep all possible recovery copies if Windows partially moved
                // the original or a different object appeared during replacement.
                if !matches!(existing(saved), Ok(None)) || !to.exists() {
                    self.preserve.store(true, Ordering::Release);
                }
                Err(e)
            }
        }
    }

    pub(crate) fn keep_for_recovery(&self) {
        self.preserve.store(true, Ordering::Release);
    }
    fn clean(&mut self) -> bool {
        let Some(mut guard) = self.guard.take() else {
            return true;
        };
        if stamp(self.path()).ok().is_none_or(|v| v.id != self.id) {
            // If the containing folder moved, name the verified recovery
            // directory in the diagnostic. Never use the discovered path
            // as new permission to clean or publish anything.
            #[cfg(target_os = "linux")]
            if let Ok(moved) = fs::read_link(guard.anchor())
                && moved.is_absolute()
                && guard.verify(&moved).is_ok()
                && stamp(&moved).is_ok_and(|s| s.id == self.id)
            {
                self.dir = moved;
            }
            return false;
        }
        if self.preserve.load(Ordering::Acquire) {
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
            if !remove_staged_file(&entry.path(), record) {
                ok = false;
            }
        }
        drop(self.reader.take());
        if !ok {
            return false;
        }
        let note = self.dir.join(NOTICE);
        if let Some(record) = members.get(std::ffi::OsStr::new(NOTICE))
            && (!record.unchanged(&note) || !remove_verified(&note, record.id, false))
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

#[cfg(not(windows))]
fn remove_staged_file(path: &Path, record: &Member) -> bool {
    // Publication and its independent read-back may be far apart. A new
    // writer can hold the previous inode by now, even with no visible
    // change yet. Keep the read lease through the final check and unlink.
    #[cfg(target_os = "linux")]
    let _lease = if record.displaced {
        let Some(sealed) = &record.sealed else {
            return false;
        };
        let Ok(lease) = FileLease::readers_only(path, sealed) else {
            return false;
        };
        if lease.check().is_err() {
            return false;
        }
        Some(lease)
    } else {
        None
    };
    record.unchanged(path) && remove_verified(path, record.id, false)
}

#[cfg(windows)]
fn remove_staged_file(path: &Path, record: &Member) -> bool {
    remove_windows(path, record.id, false, Some(record), None, false)
}

#[cfg(windows)]
pub(crate) fn remove_verified(path: &Path, expected: u128, dir: bool) -> bool {
    remove_windows(path, expected, dir, None, None, false)
}

#[cfg(windows)]
pub(crate) fn remove_document(path: &Path, version: &crate::Stamp, exclusive: bool) -> bool {
    remove_windows(path, version.id, false, None, Some(version), exclusive)
}

#[cfg(windows)]
fn remove_windows(
    path: &Path,
    expected: u128,
    dir: bool,
    stage: Option<&Member>,
    version: Option<&crate::Stamp>,
    exclusive: bool,
) -> bool {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    let Ok(file) = File::options()
        .access_mode(FILE_READ_ATTRIBUTES | DELETE)
        .share_mode(if exclusive { 0 } else { FILE_SHARE_READ })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
    else {
        return false;
    };
    if version.is_some_and(|v| crate::stamp(path).as_ref().ok() != Some(v))
        || file_identity(&file, path).ok() != Some(expected)
        || file
            .metadata()
            .ok()
            .is_none_or(|m| m.is_dir() != dir || reparse(&m))
    {
        return false;
    }
    // The same open handle is used for inspection and removal. No path
    // lookup follows the identity check. Directories must already be empty.
    if let Some(record) = stage {
        // Recheck the version after the open has excluded writers and renames.
        if !record.unchanged(path) {
            return false;
        }
        // ReplaceFileW may have moved a file that still has shared readers.
        // Classic disposition leaves the backup name pending, preventing the
        // stage from being removed until the last reader closes. Unlink only
        // our verified stage entry. Do not override read-only attributes.
        use windows_sys::Win32::Foundation::{
            ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
        };
        let info = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
        };
        // SAFETY: the checked handle and matching disposition buffer remain
        // valid for this synchronous call.
        if unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfoEx,
                std::ptr::from_ref(&info).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        } != 0
        {
            return true;
        }
        if !std::io::Error::last_os_error()
            .raw_os_error()
            .is_some_and(|e| {
                matches!(
                    e as u32,
                    ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED
                )
            })
        {
            return false;
        }
    }
    // windows-sys 0.101 起 DeleteFile 是 BOOL 的原始字节，不再是 bool。
    let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            std::mem::size_of_val(&info) as u32,
        ) != 0
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn remove_verified(path: &Path, expected: u128, dir: bool) -> bool {
    linux::remove(path, expected, dir).is_ok()
}
#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn remove_verified(_path: &Path, _expected: u128, _dir: bool) -> bool {
    // No publication or deletion before a platform adapter is implemented.
    false
}

#[cfg(all(any(windows, target_os = "linux"), test))]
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
            stage.swap(
                &owned,
                &dest,
                &before,
                &backup,
                Prior::File(crate::extract::hash(&dest, &Control::default())?),
            )?;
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
    fn idle_writer_on_a_displaced_original_keeps_the_backup_and_delivery_record() {
        let tmp = sandbox();
        let dest = tmp.path().join("destination");
        fs::write(&dest, b"first").unwrap();
        let before = stamp(&dest).unwrap();
        let mut writer = None;
        let result = Stage::write(tmp.path(), |stage| {
            let candidate = stage.path().join("next");
            let saved = stage.path().join("saved");
            stage.create(&candidate)?.write_all(b"published")?;
            let prior = Prior::File(crate::extract::hash(&dest, &Control::default())?);
            stage.swap(&candidate, &dest, &before, &saved, prior)?;
            // Acquired after post-exchange verification. There is no
            // change of size, timestamps or content to detect at cleanup.
            writer = Some(File::options().write(true).open(&saved)?);
            Ok(Report {
                completed: vec!["destination".into()],
                ..Report::default()
            })
        });
        let mut writer = writer.unwrap();
        writer.write_all(b"later").unwrap();
        writer.sync_all().unwrap();
        drop(writer);
        let err = result.unwrap_err();
        assert_eq!(err.code, Code::Changed);
        assert_eq!(err.partial.unwrap().completed, ["destination"]);
        assert_eq!(fs::read(&dest).unwrap(), b"published");
        let backup = PathBuf::from(err.path.unwrap()).join("saved");
        assert_eq!(stamp(&backup).unwrap().id, before.id);
        assert_eq!(fs::read(backup).unwrap(), b"later");
    }
    #[test]
    #[cfg(target_os = "linux")]
    fn late_write_on_displaced_handle_is_never_cleaned_up() {
        let tmp = sandbox();
        let dest = tmp.path().join("destination");
        fs::write(&dest, b"first").unwrap();
        let before = stamp(&dest).unwrap();
        let digest = crate::extract::hash(&dest, &Control::default()).unwrap();
        // A pre-existing writer must abort the swap. Keep a reader
        // pinned here and acquire write access to the very same inode
        // only after publication to exercise the cleanup boundary.
        use std::os::fd::AsRawFd;
        let prior = File::open(&dest).unwrap();
        let err = Stage::scratch(tmp.path(), |stage| {
            let candidate = stage.path().join("next");
            stage.create(&candidate)?.write_all(b"published")?;
            stage.swap(
                &candidate,
                &dest,
                &before,
                &stage.path().join("saved"),
                Prior::File(digest),
            )?;
            let mut other = File::options()
                .write(true)
                .open(format!("/proc/self/fd/{}", prior.as_raw_fd()))?;
            assert_eq!(file_identity(&other, &dest)?, before.id);
            other.write_all(b"late change")?;
            other.sync_all()?;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err.code, Code::Changed);
        assert_eq!(fs::read(&dest).unwrap(), b"published");
        assert_eq!(
            fs::read(PathBuf::from(err.path.unwrap()).join("saved")).unwrap(),
            b"late change"
        );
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

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;
    use std::{
        os::unix::fs::{PermissionsExt, symlink},
        sync::Barrier,
        thread,
    };

    #[test]
    fn private_stage_rejects_replaced_parent_and_socket() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("out");
        let outside = root.path().join("untouched");
        fs::create_dir(&outside).unwrap();
        fs::create_dir(&target).unwrap();
        let err = Stage::scratch(root.path(), |st| {
            assert_eq!(fs::metadata(st.path())?.permissions().mode() & 0o077, 0);
            let new = st.path().join("new");
            st.create(&new)?.write_all(b"data")?;
            st.seal(&new)?;
            fs::rename(&target, root.path().join("old"))?;
            symlink(&outside, &target)?;
            st.publish(&new, &target.join("payload"))
        })
        .unwrap_err();
        assert_eq!(err.code, Code::UnsafePath);
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        let sock = root.path().join("sock");
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        assert_eq!(stamp(&sock).unwrap_err().code, Code::UnsafePath);
    }

    #[test]
    fn competing_preflight_and_replacement_cannot_break_the_publishers_read_lease() {
        #[cfg(target_os = "linux")]
        if crate::lease_test_in_child() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("shared");
        fs::write(&path, b"original").unwrap();
        let before = stamp(&path).unwrap();
        // Pause a publisher after the exclusive lock and its idle-writer check.
        let owner = open_snapshot(&path, &before).unwrap();
        owner.try_lock().unwrap();
        let readers = FileLease::readers_only(&path, &before).unwrap();
        let probe = extract::read_for_replacement(&path, &before).unwrap();
        drop(probe);
        readers.check().unwrap();
        let err = save_sidecar(&path, Some(&before), b"contender").unwrap_err();
        assert_eq!(err.code, Code::Conflict);
        readers.check().unwrap();
        assert_eq!(stamp(&path).unwrap(), before);
        drop(readers);
        drop(owner);
        save_sidecar(&path, Some(&before), b"verified").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"verified");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn read_only_original_is_not_replaced_in_a_writable_directory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("只读.txt");
        fs::write(&path, b"keep").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        let before = stamp(&path).unwrap();
        let e = save_sidecar(&path, Some(&before), b"changed").unwrap_err();
        assert_eq!(e.code, Code::ReadOnly);
        assert_eq!(stamp(&path).unwrap(), before);
        assert_eq!(fs::read(&path).unwrap(), b"keep");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn never_replace_a_hard_link() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("source");
        let alias = root.path().join("alias");
        fs::write(&path, b"preserve").unwrap();
        fs::hard_link(&path, &alias).unwrap();
        let before = stamp(&alias).unwrap();
        let err = save_sidecar(&alias, Some(&before), b"replace").unwrap_err();
        assert_eq!(err.code, Code::Conflict);
        assert_eq!(fs::read(&path).unwrap(), b"preserve");
        assert_eq!(stamp(&alias).unwrap(), before);
    }

    #[test]
    fn competing_writers_publish_exactly_once() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("output");
        let gate = Barrier::new(2);
        let writer = |data: &[u8]| {
            Stage::scratch(root.path(), |st| {
                let temp = st.path().join("payload");
                st.create(&temp)?.write_all(data)?;
                st.seal(&temp)?;
                gate.wait();
                st.publish(&temp, &path)
            })
        };
        let (a, b) = thread::scope(|scope| {
            let a = scope.spawn(|| writer(b"left"));
            let b = writer(b"right");
            (a.join().unwrap(), b)
        });
        let winner = match (a, b) {
            (Ok(()), Err(e)) if e.code == Code::Conflict => b"left".to_vec(),
            (Err(e), Ok(())) if e.code == Code::Conflict => b"right".to_vec(),
            r => panic!("竞态结果异常：{r:?}"),
        };
        assert_eq!(fs::read(&path).unwrap(), winner);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn disk_backslash_is_not_a_separator() {
        let root = tempfile::tempdir().unwrap();
        let literal = new_folder(root.path(), r"中文\名称").unwrap();
        assert!(literal.is_dir());
        assert!(!root.path().join("中文").exists());
        save_sidecar(&literal.join("data"), None, b"safe").unwrap();
        assert_eq!(fs::read(literal.join("data")).unwrap(), b"safe");
    }
}
