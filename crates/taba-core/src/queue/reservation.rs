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

#[cfg(any(windows, test))]
fn spellings_with(target: &Path, expand: impl Fn(&Path) -> Option<PathBuf>) -> Vec<PathBuf> {
    let mut keys = vec![path_key(target)];
    // A new output often does not exist yet. Keep its entire missing tail
    // when looking up the longest existing prefix. A failed lookup never
    // drops the ordinary spelling or authorizes a different destination.
    for parent in target.ancestors() {
        if let Some(expanded) = expand(parent) {
            let tail = target.strip_prefix(parent).expect("ancestor");
            let other = path_key(&expanded.join(tail));
            if other != keys[0] {
                keys.push(other);
            }
            break;
        }
    }
    keys
}

#[cfg(windows)]
fn long_path(path: &Path) -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;
    // Verbatim paths can suppress short-name expansion. Query using a
    // regular spelling, keeping the extended one for long absolute paths.
    let raw = path.to_str()?;
    let plain = match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            std::path::Prefix::VerbatimUNC(..) => format!(r"\\{}", raw.get(8..)?),
            std::path::Prefix::VerbatimDisk(_) => raw.get(4..)?.to_owned(),
            std::path::Prefix::Disk(_) | std::path::Prefix::UNC(..) => raw.to_owned(),
            _ => return None,
        },
        _ => return None,
    };
    let mut input: Vec<_> = plain.encode_utf16().chain([0]).collect();
    if input.len() > 260 {
        input = crate::paths::win_path(path);
    }
    let mut out = vec![0u16; input.len().max(512)];
    for _ in 0..2 {
        // SAFETY: input is terminated and the capacity passed to the OS
        // is exactly the initialized length of the separate output buffer.
        let n = unsafe { GetLongPathNameW(input.as_ptr(), out.as_mut_ptr(), out.len() as u32) }
            as usize;
        if n == 0 || n > 32768 {
            break;
        }
        if n < out.len() {
            return Some(OsString::from_wide(&out[..n]).into());
        }
        out.resize(n, 0);
    }
    None
}

pub(super) fn spellings(target: &Path) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        spellings_with(target, long_path)
    }
    #[cfg(not(windows))]
    {
        vec![path_key(target)]
    }
}

fn combined_ranges(spellings: &[PathBuf]) -> Vec<(u64, bool)> {
    // LockFileEx cannot reacquire a range already held by this handle.
    // Merge common parent ranges, keeping exclusive access on any leaf.
    let mut keys = std::collections::BTreeMap::new();
    for clean in spellings {
        for (n, part) in clean.ancestors().enumerate() {
            let hash = Sha256::digest(part.as_os_str().as_encoded_bytes());
            let offset = u64::from_le_bytes(hash[..8].try_into().unwrap()) & ((1u64 << 62) - 1);
            *keys.entry(offset).or_insert(false) |= n == 0;
        }
    }
    keys.into_iter().collect()
}

fn ranges(target: &Path) -> Result<Vec<(u64, bool)>> {
    Ok(combined_ranges(&spellings(&normal(target)?)))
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
    let root = super::unix::state()?;
    #[cfg(windows)]
    let root = super::windows::private(super::windows::state()?.join("locks"))?;
    Ok(root.join("targets.lock"))
}

// Reserved outside the range of target hashes. Foreground work holds its
// announcement until the pending power action has been disarmed. The worker
// holds an exclusive announcement lock for the final check and dispatch.
const FOREGROUND: u64 = 1 << 62;
const POWER: u64 = FOREGROUND + 1;

#[cfg(windows)]
pub fn foreground(c: &Control) -> Result<File> {
    enter(&lock_path()?, c)
}

#[cfg(target_os = "linux")]
pub struct Foreground {
    _activity: File,
    _compatibility: Option<File>,
}

#[cfg(target_os = "linux")]
pub fn foreground(c: &Control) -> Result<Foreground> {
    let root = super::unix::state_path()?;
    let compatibility = super::unix::foreground_lease(&root)?;
    let path = root.join("targets.lock");
    let activity = match before_first_lock(&path)? {
        Some(file) => file,
        None => enter(&path, c).map_err(|e| directories::Area::State.error(&path, e))?,
    };
    Ok(Foreground {
        _activity: activity,
        _compatibility: compatibility,
    })
}

#[cfg(target_os = "linux")]
pub(super) fn worker_lock(file: &File, launching: bool, path: &Path) -> Result<bool> {
    lock(file, u64::from(launching), true).map_err(|e| Error::io(e, path))
}

// A reader can precede even the creation of XDG_STATE_HOME. Announce on
// its nearest existing ancestor, keyed by the eventual lock path. Power
// checks the same byte on all possible ancestors after creating the file.
#[cfg(target_os = "linux")]
fn announcement(path: &Path) -> u64 {
    let hash = Sha256::digest(path.as_os_str().as_encoded_bytes());
    u64::from_le_bytes(hash[..8].try_into().unwrap()) & ((1 << 62) - 1)
}

#[cfg(target_os = "linux")]
fn before_first_lock(path: &Path) -> Result<Option<File>> {
    if existing(path)?.is_none() {
        let root = nearest(path.parent().unwrap())?;
        let file =
            File::open(&root).map_err(|e| directories::Area::State.error(&root, e.into()))?;
        if lock(&file, announcement(path), false).map_err(|e| Error::io(e, &root))?
            && existing(path)?.is_none()
        {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

pub(super) fn enter(path: &Path, c: &Control) -> Result<File> {
    #[cfg(target_os = "linux")]
    let file = match journal::open_private(path, false) {
        Err(e) if e.code == Code::NotFound => journal::open_lock(path)?,
        result => result?,
    };
    #[cfg(windows)]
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
        for root in path.ancestors().skip(1) {
            use std::os::fd::AsRawFd;
            let directory = File::open(root).map_err(|e| Error::io(e, root))?;
            // No new caller can finish before_first_lock now. Query the
            // reserved byte without interfering with publication's flock.
            let mut check = region(announcement(path), true);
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
        let file = journal::open_lock(&path);
        #[cfg(target_os = "linux")]
        let file = file.map_err(|e| directories::Area::State.error(&path, e));
        let file = file?;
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

// Parallel tests can fork while a reader or a failed acquisition holds an
// OFD. Even a CLOEXEC descriptor stays locked in the child until exec. Only
// wait for release in tests. A live reader must veto immediately.
#[cfg(test)]
pub(super) fn after_lock_release<T>(mut acquire: impl FnMut() -> Result<T>) -> Result<T> {
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    loop {
        match acquire() {
            Err(e)
                if cfg!(target_os = "linux")
                    && e.diagnostic_id() == Some("service.arm_unsafe")
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(2));
            }
            result => return result,
        }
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
                combined_ranges(&[path_key(&normal(Path::new(ordinary)).unwrap())]),
                combined_ranges(&[path_key(&normal(Path::new(extended)).unwrap())])
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("New output").join("file.zip");
        let extended = dir
            .path()
            .canonicalize()
            .unwrap()
            .join("New output")
            .join("file.zip");
        let a = ranges(&plain).unwrap();
        let b = ranges(&extended).unwrap();
        assert!(a.iter().any(|entry| entry.1 && b.contains(entry)));
        assert!(spellings(&plain).contains(&path_key(&extended)));
    }

    #[test]
    fn short_parent_and_missing_child_share_the_long_parent_lock() {
        let dir = tempfile::tempdir().unwrap();
        let long = dir.path().join("Long parent");
        fs::create_dir(&long).unwrap();
        let short = dir.path().join("LONGPA~1");
        let proposed = short.join("new").join("file.zip");
        let keys = spellings_with(&proposed, |p| (p == short).then(|| long.clone()));
        assert_eq!(keys[0], path_key(&proposed));
        assert_eq!(keys[1], path_key(&long.join("new").join("file.zip")));
        let scopes = combined_ranges(&keys);
        let owner = combined_ranges(&[path_key(&long)]);
        assert!(
            owner
                .iter()
                .any(|(id, write)| *write && scopes.contains(&(*id, false)))
        );
        let unique = scopes.iter().map(|r| r.0).collect::<HashSet<_>>();
        assert_eq!(unique.len(), scopes.len());
        assert_eq!(scopes.iter().filter(|r| r.1).count(), 2);
        assert_eq!(spellings_with(&proposed, |_| None), [path_key(&proposed)]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn first_reader_leaves_no_files_and_blocks_power_across_lock_creation() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("taba/targets.lock");
        let guard = before_first_lock(&lock).unwrap().unwrap();
        assert!(dir.path().read_dir().unwrap().next().is_none());
        // A portable setup may use the same folder for the archive and XDG
        // runtime files. Its transaction takes a whole-directory flock.
        File::open(dir.path()).unwrap().try_lock().unwrap();
        let runtime = dir.path().join("taba");
        fs::create_dir(&runtime).unwrap();
        let lock = runtime.join("targets.lock");
        assert!(Power::take(&lock).is_err());
        assert!(before_first_lock(&lock).unwrap().is_none());
        drop(guard);
        after_lock_release(|| Power::take(&lock)).unwrap();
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
