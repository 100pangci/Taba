//! Cross-process exclusion for overlapping publication paths. A single empty
//! per-user file holds advisory byte-range locks, not paths or job data.
//! Each open description owns all its ranges until the last handle closes.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    fs::File,
    io,
    path::Component,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

#[derive(Default, Clone)]
pub(super) struct Batch(Arc<Mutex<HashMap<PathBuf, Weak<File>>>>);

thread_local! {
    static BATCH:RefCell<Option<Batch>> = const { RefCell::new(None) };
}

impl Batch {
    // The scheduler can prove two children of a single strict batch have
    // disjoint output families despite sharing one destination directory.
    // They share that directory's exclusive external reservation.
    pub(super) fn run<T>(self, work: impl FnOnce() -> T) -> T {
        let previous = BATCH.replace(Some(self));
        let result = work();
        BATCH.set(previous);
        result
    }
}

// The scheduler and the cross-process locks must agree before a worker slot
// is assigned. This key is only for exclusion. Never use it for file I/O,
// publication checks, journal identity or deciding if a member is the same.
pub(super) fn path_key(target: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in target.components() {
        match part {
            Component::CurDir => (),
            Component::ParentDir => {
                clean.pop();
            }
            _ => clean.push(part),
        }
    }
    let folded = key(&clean.to_string_lossy());
    #[cfg(windows)]
    if let Some(path) = folded.strip_prefix("//?/") {
        if let Some(share) = path.strip_prefix("UNC/") {
            return PathBuf::from(format!("//{share}"));
        }
        return PathBuf::from(path);
    }
    PathBuf::from(folded)
}

fn ranges(target: &Path) -> Result<Vec<(u64, bool)>> {
    let clean = path_key(&normal(target)?);
    let mut keys = Vec::new();
    for (n, part) in clean.ancestors().enumerate() {
        // Treat case variants as one family on either platform. A hash
        // collision only serializes unrelated writers.
        let hash = Sha256::digest(part.as_os_str().as_encoded_bytes());
        let offset = u64::from_le_bytes(hash[..8].try_into().unwrap()) & ((1u64 << 62) - 1);
        keys.push((offset, n == 0));
    }
    keys.reverse();
    Ok(keys)
}

#[cfg(target_os = "linux")]
fn region(offset: u64, exclusive: bool) -> libc::flock {
    // SAFETY: all fields are initialized before fcntl reads this flock.
    let mut region: libc::flock = unsafe { std::mem::zeroed() };
    region.l_type = if exclusive {
        libc::F_WRLCK
    } else {
        libc::F_RDLCK
    } as _;
    region.l_whence = libc::SEEK_SET as _;
    region.l_start = offset as _;
    region.l_len = 1;
    region
}

#[cfg(target_os = "linux")]
fn lock(file: &File, offset: u64, exclusive: bool) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    let region = region(offset, exclusive);
    // OFD locks also conflict across different handles in this process.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &region) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if matches!(error.raw_os_error(), Some(libc::EACCES | libc::EAGAIN)) {
        Ok(false)
    } else {
        Err(error)
    }
}

#[cfg(windows)]
fn lock(file: &File, offset: u64, exclusive: bool) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::ERROR_LOCK_VIOLATION,
        Storage::FileSystem::{LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx},
        System::IO::OVERLAPPED,
    };
    let mut region = OVERLAPPED::default();
    region.Anonymous.Anonymous.Offset = offset as u32;
    region.Anonymous.Anonymous.OffsetHigh = (offset >> 32) as u32;
    let mode = LOCKFILE_FAIL_IMMEDIATELY
        | if exclusive {
            LOCKFILE_EXCLUSIVE_LOCK
        } else {
            0
        };
    // SAFETY: synchronous file handle, non-blocking call, writable OVERLAPPED.
    if unsafe { LockFileEx(file.as_raw_handle(), mode, 0, 1, 0, &mut region) } != 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
        Ok(false)
    } else {
        Err(error)
    }
}

pub(super) fn lock_path() -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    let root = super::unix::runtime()?;
    #[cfg(windows)]
    let root = super::windows::private(super::windows::state()?.join("locks"))?;
    Ok(root.join("targets.lock"))
}

// Reserved outside the range of target hashes. Foreground work holds its
// announcement until the pending power action has been disarmed. The worker
// holds an exclusive announcement lock for the final check and dispatch.
const FOREGROUND: u64 = 1 << 62;
const POWER: u64 = FOREGROUND + 1;

pub fn foreground(c: &Control) -> Result<File> {
    #[cfg(target_os = "linux")]
    if let Some(root) = super::unix::runtime_root()?
        && let Some(guard) = before_first_lock(&root)?
    {
        return Ok(guard);
    }
    enter(&lock_path()?, c)
}

// An isolated, read-only client should leave no files behind. Before the
// per-user lock file exists, announce on the private runtime directory.
// Check again while holding the shared lock to close the first-creation race.
#[cfg(target_os = "linux")]
fn before_first_lock(root: &Path) -> Result<Option<File>> {
    let path = root.join("taba/targets.lock");
    if !path.try_exists()? {
        let file = File::open(root)?;
        if lock(&file, FOREGROUND, false)? && !path.try_exists()? {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

pub(super) fn enter(path: &Path, c: &Control) -> Result<File> {
    let file = journal::open_lock(path)?;
    for byte in [FOREGROUND, POWER] {
        while !lock(&file, byte, false).map_err(|e| Error::io(e, path))? {
            c.check()?;
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Ok(file)
}

pub(super) struct Power {
    path: PathBuf,
    gate: File,
}

impl Power {
    pub(super) fn take(path: &Path) -> Result<Self> {
        let gate = journal::open_lock(path)?;
        if !lock(&gate, POWER, true).map_err(|e| Error::io(e, path))? {
            return Err(Error::option("service.arm_unsafe"));
        }
        // Readers that started before targets.lock was created still hold
        // the directory lock. Later commands announce on the file itself.
        #[cfg(target_os = "linux")]
        if let Some(root) = path
            .parent()
            .filter(|dir| dir.ends_with("taba"))
            .and_then(Path::parent)
        {
            use std::os::fd::AsRawFd;
            let directory = File::open(root)?;
            // No new caller can finish before_first_lock now. Query the
            // reserved byte without interfering with publication's flock.
            let mut check = region(FOREGROUND, true);
            // SAFETY: check is a live, initialized flock for the entire call.
            if unsafe { libc::fcntl(directory.as_raw_fd(), libc::F_OFD_GETLK, &mut check) } < 0 {
                return Err(Error::io(io::Error::last_os_error(), root));
            }
            if check.l_type != libc::F_UNLCK as libc::c_short {
                return Err(Error::option("service.arm_unsafe"));
            }
        }
        let guard = Self {
            path: path.to_owned(),
            gate,
        };
        guard.check()?;
        Ok(guard)
    }

    pub(super) fn check(&self) -> Result<File> {
        let check = journal::open_lock(&self.path)?;
        if file_identity(&check, &self.path)? != file_identity(&self.gate, &self.path)?
            || !lock(&check, FOREGROUND, true).map_err(|e| Error::io(e, &self.path))?
        {
            return Err(Error::option("service.arm_unsafe"));
        }
        Ok(check)
    }
}

pub(crate) fn reserve(target: &Path, c: &Control) -> Result<Arc<File>> {
    c.check()?;
    let batch = BATCH.with_borrow(Clone::clone);
    let ranges = ranges(target)?;
    let path = lock_path()?;
    let mut waiting = false;
    loop {
        c.check()?;
        if let Some(group) = &batch
            && let Some(shared) = group
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(target)
                .and_then(Weak::upgrade)
        {
            return Ok(shared);
        }
        let file = journal::open_lock(&path)?;
        let mut acquired = true;
        for &(offset, exclusive) in &ranges {
            if !lock(&file, offset, exclusive).map_err(|e| Error::io(e, &path))? {
                acquired = false;
                break;
            }
        }
        if acquired {
            if stamp(&path)?.id != file_identity(&file, &path)? {
                return Err(Error::conflict(&path));
            }
            let file = Arc::new(file);
            if let Some(group) = &batch {
                let mut active = group.0.lock().unwrap_or_else(|e| e.into_inner());
                active.retain(|_, lock| lock.strong_count() != 0);
                active.insert(target.to_path_buf(), Arc::downgrade(&file));
            }
            return Ok(file);
        }
        drop(file);
        if !waiting {
            c.begin("stage.wait_target", None)?;
            waiting = true
        }
        std::thread::sleep(Duration::from_millis(32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn equivalent_windows_prefixes_reserve_identical_ranges() {
        for (ordinary, extended) in [
            (r"C:\out\book.zip", r"\\?\C:\out\book.zip"),
            (r"\\server\share\out", r"\\?\UNC\server\share\out"),
        ] {
            assert_eq!(
                ranges(Path::new(ordinary)).unwrap(),
                ranges(Path::new(extended)).unwrap()
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn first_reader_leaves_no_files_and_blocks_power_across_lock_creation() {
        let dir = tempfile::tempdir().unwrap();
        let guard = before_first_lock(dir.path()).unwrap().unwrap();
        assert!(dir.path().read_dir().unwrap().next().is_none());
        // A portable setup may use the same folder for the archive and XDG
        // runtime files. Its transaction takes a whole-directory flock.
        File::open(dir.path()).unwrap().try_lock().unwrap();
        let runtime = dir.path().join("taba");
        fs::create_dir(&runtime).unwrap();
        let lock = runtime.join("targets.lock");
        assert!(Power::take(&lock).is_err());
        assert!(before_first_lock(dir.path()).unwrap().is_none());
        drop(guard);
        drop(Power::take(&lock).unwrap());
    }

    #[test]
    fn subtree_exclusion_does_not_serialize_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("target");
        let c = Control::default();
        let held = reserve(&path, &c).unwrap();
        let sibling = reserve(&dir.path().join("other"), &c).unwrap();
        let waiter = c.clone();
        let child = path.join("folder").join("..").join("file");
        let work = std::thread::spawn(move || reserve(&child, &waiter));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while c.snapshot().stage_id != Some("stage.wait_target")
            && !work.is_finished()
            && std::time::Instant::now() < deadline
        {
            std::thread::yield_now()
        }
        assert_eq!(c.snapshot().stage_id, Some("stage.wait_target"));
        c.cancel();
        assert_eq!(work.join().unwrap().unwrap_err().code, Code::Cancelled);
        drop((held, sibling));
        reserve(&path.join("file"), &Control::default()).unwrap();
    }
}
