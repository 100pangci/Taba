//! Files offered to the desktop must survive navigation and asynchronous
//! readers. A cooperating process pins the set with an advisory file lock.
//! After release a grace period covers readers such as KIO. A crashed process
//! cannot leave a permanent lock. Never reap a changed or unrecognized tree.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::Read,
    sync::{Arc, Weak, mpsc},
    time::{Duration, SystemTime},
};

const MAX_SETS: usize = 32;
const CAPACITY: u64 = 8 * 1024 * 1024 * 1024;
const GRACE: Duration = Duration::from_secs(20 * 60);
const DATA: &str = "files";
const LEASE: &str = "lease";
const RECORD: &str = "record";
const PREFIX: &str = "send-";

fn cache() -> Result<PathBuf> {
    let absolute = |name: &str| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    #[cfg(target_os = "linux")]
    let root = absolute("XDG_RUNTIME_DIR")
        .or_else(|| absolute("XDG_CACHE_HOME"))
        .or_else(|| absolute("HOME").map(|p| p.join(".cache")));
    #[cfg(not(target_os = "linux"))]
    let root = absolute("LOCALAPPDATA");
    Ok(root
        .ok_or_else(|| Error::option("service.state"))?
        .join("taba/transfers"))
}

#[derive(Serialize, Deserialize)]
struct Record {
    owner: u128,
    bytes: u64,
    // Digest of relative names, identities, sizes and change times. The
    // contents are already checked by the unpacker. Do not duplicate them.
    tree: Option<[u8; 32]>,
}

fn fingerprint(root: &Path, c: &Control) -> Result<[u8; 32]> {
    inspect(root, c, |_, _, _| {})
}
fn inspect(
    root: &Path,
    c: &Control,
    mut visit: impl FnMut(PathBuf, Stamp, bool),
) -> Result<[u8; 32]> {
    let mut digest = Sha256::new();
    let mut todo = vec![root.to_owned()];
    let mut budget = IndexBudget::default();
    while let Some(p) = todo.pop() {
        c.check()?;
        let name = p
            .strip_prefix(root)
            .map_err(|_| invalid())?
            .as_os_str()
            .as_encoded_bytes();
        budget.charge(name.len())?;
        let (metadata, s) = stamped_metadata(&p)?;
        if reparse(&metadata) || !(metadata.is_file() || metadata.is_dir()) {
            return Err(invalid());
        }
        digest.update((name.len() as u64).to_be_bytes());
        digest.update(name);
        digest.update(serde_json::to_vec(&s).map_err(|_| invalid())?);
        if metadata.is_dir() {
            let _guard = DirGuard::take(&p, false)?;
            let mut children = Vec::new();
            for item in fs::read_dir(&p)? {
                c.check()?;
                children.push(item?.path());
            }
            children.sort_unstable();
            todo.extend(children);
        }
        visit(p, s, metadata.is_dir());
    }
    Ok(digest.finalize().into())
}
fn save(path: &Path, r: &Record, previous: Option<&Stamp>) -> Result<()> {
    save_sidecar(
        path,
        previous,
        &serde_json::to_vec(r).map_err(|_| invalid())?,
    )
}
fn read(folder: &Path) -> Result<Record> {
    let path = folder.join(RECORD);
    let mut buf = Vec::new();
    let version = stamp(&path)?;
    open_snapshot(&path, &version)?
        .take(4097)
        .read_to_end(&mut buf)?;
    let r: Record = serde_json::from_slice(&buf).map_err(|_| invalid())?;
    if buf.len() > 4096 || r.owner != stamp(folder)?.id {
        return Err(invalid());
    }
    Ok(r)
}

fn reap(folder: &Path, record: &Record, age: Duration, c: &Control) -> Result<bool> {
    let lease = folder.join(LEASE);
    let s = stamp(&lease)?;
    let file = open_snapshot(&lease, &s)?;
    if file.try_lock().is_err() || file.metadata()?.modified()?.elapsed().unwrap_or_default() < age
    {
        return Ok(false);
    }
    let current = read(folder)?;
    if current.tree != record.tree || current.owner != record.owner || stamp(&lease)? != s {
        return Ok(false);
    }
    let data = folder.join(DATA);
    for item in fs::read_dir(folder)? {
        let name = item?.file_name();
        if name != RECORD && name != DATA && name != LEASE {
            return Ok(false);
        }
    }
    let mut entries = Vec::new();
    if let Some(expected) = current.tree {
        let hash = inspect(&data, c, |path, s, dir| entries.push((path, s, dir)))?;
        if hash != expected {
            return Ok(false);
        }
    } else if let Some(meta) = existing(&data)? {
        // Never infer ownership of a nonempty tree from the mere presence
        // of a reservation. It may have been filled by another application.
        if !meta.is_dir() || fs::read_dir(&data)?.next().is_some() {
            return Ok(false);
        }
        let version = stamp(&data)?;
        entries.push((data, version, true));
    }
    let manifest = folder.join(RECORD);
    let revision = stamp(&manifest)?;
    c.check()?;
    if stamp(folder)?.id != record.owner || stamp(&lease)? != s || read(folder)?.tree != record.tree
    {
        return Ok(false);
    }
    #[cfg(target_os = "linux")]
    for (path, expected, dir) in &entries {
        c.check()?;
        // Do not even move the directory out from under an active consumer.
        // Check before deleting any member of a multi-file offer.
        if !*dir {
            FileLease::idle(path, expected)?.check()?;
        }
    }
    let clean = |isolated: &Path| -> Result<()> {
        if stamp(isolated)?.id != record.owner
            || stamp(&isolated.join(LEASE))? != s
            || stamp(&isolated.join(RECORD))? != revision
        {
            return Err(invalid());
        }
        for (path, expected, dir) in entries.into_iter().rev() {
            let p = isolated.join(path.strip_prefix(folder).map_err(|_| invalid())?);
            #[cfg(target_os = "linux")]
            let idle = if dir {
                None
            } else {
                Some(FileLease::idle(&p, &expected)?)
            };
            #[cfg(target_os = "linux")]
            if let Some(lease) = &idle {
                lease.check()?;
            }
            if (!dir && stamp(&p)? != expected) || !stage::remove_verified(&p, expected.id, dir) {
                return Err(invalid());
            }
        }
        drop(file);
        if !stage::remove_verified(&isolated.join(RECORD), revision.id, false)
            || !stage::remove_verified(&isolated.join(LEASE), s.id, false)
            || !stage::remove_verified(isolated, record.owner, true)
        {
            return Err(invalid());
        }
        Ok(())
    };
    #[cfg(target_os = "linux")]
    edit::isolate_private(folder, &edit::private(folder, false)?, clean)?;
    #[cfg(not(target_os = "linux"))]
    clean(folder)?;
    Ok(true)
}

fn inventory(root: &Path, age: Duration, c: &Control) -> Result<(usize, u64)> {
    let (mut count, mut bytes) = (0usize, 0u64);
    for entry in fs::read_dir(root)? {
        c.check()?;
        let entry = entry?;
        let name = entry.file_name();
        if !name.to_str().is_some_and(|s| {
            s.strip_prefix(PREFIX).is_some_and(|tail| {
                tail.len() == 16 && tail.bytes().all(|b| b.is_ascii_alphanumeric())
            })
        }) {
            continue;
        }
        let folder = entry.path();
        let _guard = edit::private(&folder, false)?;
        let Ok(r) = read(&folder) else {
            count += 1;
            continue;
        };
        drop(_guard);
        if !reap(&folder, &r, age, c).unwrap_or(false) {
            count += 1;
            bytes = bytes.saturating_add(r.bytes);
        }
    }
    c.check()?;
    Ok((count, bytes))
}

/// A cancelled preparation owns only its two control files and an empty
/// top-level directory. Tree and Stage track individual payload identities.
struct Preparing {
    folder: PathBuf,
    id: u128,
    lease: Option<u128>,
    manifest: Option<u128>,
    keep: bool,
}
impl Drop for Preparing {
    fn drop(&mut self) {
        if self.keep || !stamp(&self.folder).is_ok_and(|s| s.id == self.id) {
            return;
        }
        if existing(&self.folder.join(DATA)).is_ok_and(|entry| entry.is_none()) {
            for (name, id) in [(RECORD, self.manifest), (LEASE, self.lease)] {
                if let Some(id) = id {
                    stage::remove_verified(&self.folder.join(name), id, false);
                }
            }
            stage::remove_verified(&self.folder, self.id, true);
        }
    }
}
struct Pin {
    file: File,
    root: PathBuf,
    fingerprint: [u8; 32],
    bytes: u64,
    _budget: Option<stage::Reservation>,
}

impl Drop for Pin {
    fn drop(&mut self) {
        // flock is tied to the open file description. In a multithreaded
        // program even CLOEXEC descriptors can survive briefly in a forked
        // child. Release the lock when the *last* offer goes away.
        let _ = self.file.unlock();
    }
}

/// Immutable set for a file-list selection or copy-only native drag.
/// The system gets only the selected relative roots, never the parent cache.
pub struct FileSet {
    #[cfg(target_os = "linux")]
    uris: Arc<[u8]>,
    paths: Vec<PathBuf>,
    pin: Option<Pin>,
}
impl FileSet {
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }
    #[cfg(target_os = "linux")]
    pub fn uris(&self) -> Arc<[u8]> {
        self.uris.clone()
    }
    pub fn staged(&self) -> bool {
        self.pin.is_some()
    }
    pub fn local(paths: Vec<PathBuf>, c: &Control) -> Result<Self> {
        let input = Incoming::read(paths, c)?;
        Ok(Self {
            #[cfg(target_os = "linux")]
            uris: Arc::from(write_uris(&input.paths)?.into_bytes()),
            paths: input.paths,
            pin: None,
        })
    }
    /// Export the exact desktop offer, even after the source archive has
    /// moved. Destination collisions and a changed cache abort the whole set.
    pub fn export(&self, output: &Path, c: &Control) -> Result<Report> {
        let pin = self.pin.as_ref().ok_or_else(invalid)?;
        let verify = || {
            if fingerprint(&pin.root, c)? != pin.fingerprint {
                return Err(Error::msg(Code::Changed, "paths.delivery"));
            }
            Ok(())
        };
        let _data = DirGuard::take(&pin.root, false)?;
        verify()?;
        let target = delivery::Target::new(output, pin.bytes)?;
        Stage::write(target.parent(), |stage| {
            let mut tree = target.start(stage)?;
            let mut report = Report::default();
            let mut pending = self.paths.clone();
            let mut budget = IndexBudget::default();
            let mut actual = 0u64;
            while let Some(path) = pending.pop() {
                c.check()?;
                let name = path
                    .strip_prefix(&pin.root)
                    .map_err(|_| invalid())?
                    .to_str()
                    .ok_or_else(invalid)?;
                budget.charge(name.len())?;
                let name = relative(name)?;
                let (meta, version) = stamped_metadata(&path)?;
                if reparse(&meta) {
                    return Err(invalid());
                }
                if meta.is_dir() {
                    tree.directory(&name)?;
                    let _guard = DirGuard::take(&path, false)?;
                    for entry in fs::read_dir(&path)? {
                        c.check()?;
                        pending.push(entry?.path());
                    }
                } else if meta.is_file() {
                    actual = actual
                        .checked_add(version.size)
                        .filter(|n| *n <= pin.bytes)
                        .ok_or_else(limit)?;
                    let copy = stage
                        .path()
                        .join(format!("item-{}", report.completed.len()));
                    let file = open_snapshot(&path, &version)?;
                    modify::duplicate(stage, &path, &copy, c)?;
                    if extract::hash_open(&file, c)?
                        != extract::hash_open(&stage.open_owned(&copy, false)?, c)?
                        || stamp(&path)? != version
                    {
                        return Err(Error::msg(Code::Changed, "paths.delivery"));
                    }
                    tree.put(&copy, &name)?;
                } else {
                    return Err(invalid());
                }
                report
                    .completed
                    .push(output.join(name).display().to_string());
            }
            if actual != pin.bytes {
                return Err(Error::msg(Code::Changed, "paths.delivery"));
            }
            tree.publish(c, verify)?;
            Ok(report)
        })
    }
    pub fn prepare(
        a: &Archive,
        selection: &Selection,
        password: Option<&str>,
        c: &Control,
    ) -> Result<Self> {
        Self::prepare_at(&cache()?, a, selection, password, c)
    }
    fn prepare_at(
        root: &Path,
        a: &Archive,
        s: &Selection,
        password: Option<&str>,
        c: &Control,
    ) -> Result<Self> {
        if s.entries.is_empty() {
            return Err(Error::option("create.source"));
        }
        c.begin("stage.mapping", None)?;
        a.check_source_with(c)?;
        let mapping = extract::map_with_control(a, s, Some(c))?;
        let mut roots = Vec::new();
        let mut names = HashSet::new();
        let mut ids = Vec::new();
        let mut total = Some(0u64);
        for item in &mapping {
            c.check()?;
            let e = &a.entries[item.index as usize];
            if password.is_none() && (e.encrypted || a.header_encrypted) {
                return Err(Error::msg(Code::PasswordRequired, "extract.password").at(&a.path));
            }
            if !e.dir() {
                ids.push(e.index);
                total = match (total, e.size) {
                    (Some(n), Some(size)) => Some(n.checked_add(size).ok_or_else(limit)?),
                    _ => None,
                };
            }
            let name = item.output.split('/').next().ok_or_else(invalid)?;
            if names.insert(name) {
                roots.push(name.to_owned());
            }
        }
        if roots.is_empty() || roots.len() > MAX_FILES {
            return Err(limit());
        }
        let _guard = edit::private(root, true)?;
        let collection = lock_sidecar(&root.join("active"), c)?;
        let (count, bytes) = inventory(root, GRACE, c)?;
        if count >= MAX_SETS || bytes >= CAPACITY || total.is_some_and(|v| v > CAPACITY - bytes) {
            return Err(limit());
        }
        let mut builder = tempfile::Builder::new();
        builder.prefix(PREFIX).rand_bytes(16);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let folder = builder.tempdir_in(root)?.keep();
        let mut temp = Preparing {
            id: stamp(&folder)?.id,
            folder,
            lease: None,
            manifest: None,
            keep: false,
        };
        let _dir = edit::private(&temp.folder, false)?;
        let lease = temp.folder.join(LEASE);
        let file = File::create_new(&lease)?;
        temp.lease = Some(file_identity(&file, &lease)?);
        file.try_lock().map_err(|_| invalid())?;
        let mut record = Record {
            owner: temp.id,
            bytes: total.unwrap_or(CAPACITY - bytes),
            tree: None,
        };
        let path = temp.folder.join(RECORD);
        save(&path, &record, None)?;
        let revision = stamp(&path)?;
        temp.manifest = Some(revision.id);
        drop(collection);
        let data = temp.folder.join(DATA);
        let paths = roots.into_iter().map(|s| data.join(s)).collect::<Vec<_>>();
        #[cfg(target_os = "linux")]
        let uris = Arc::from(write_uris(&paths)?.into_bytes());
        let target = delivery::Target::new(&data, total.unwrap_or_default())?;
        let (budget, tree) = Stage::scratch(&temp.folder, |stage| {
            let mut output = target.private_copy(stage)?;
            stage.reserve_within(total, CAPACITY - bytes)?;
            extract::unpack(a, &ids, stage, password, c)?;
            let mut actual = 0u64;
            c.begin("transfer.prepare", Some(mapping.len() as u64))?;
            for (i, m) in mapping.iter().enumerate() {
                c.check()?;
                let entry = &a.entries[m.index as usize];
                if entry.dir() {
                    output.directory(&m.output)?;
                } else {
                    let src = stage.path().join(m.index.to_string());
                    actual = actual.checked_add(stamp(&src)?.size).ok_or_else(limit)?;
                    output.put(&src, &m.output)?;
                }
                if i.is_multiple_of(64) {
                    c.update(|p| {
                        p.done = i as u64;
                        p.items = i as u64;
                    })?;
                }
            }
            stage.measured(actual)?;
            record.bytes = actual;
            let tree = fingerprint(&data, c)?;
            record.tree = Some(tree);
            // Never authorize a digest for a tree which has not been checked
            // against the exact identities published by this operation.
            output.retain_private(c, || {
                a.check_source_with(c)?;
                save(&path, &record, Some(&revision))?;
                temp.manifest = Some(stamp(&path)?.id);
                file.set_modified(SystemTime::now())?;
                c.check()
            })?;
            Ok((stage.retain_budget(), tree))
        })?;
        temp.keep = true;
        Ok(Self {
            paths,
            #[cfg(target_os = "linux")]
            uris,
            pin: Some(Pin {
                file,
                root: data,
                fingerprint: tree,
                bytes: record.bytes,
                _budget: budget,
            }),
        })
    }
}

/// One bounded, low-frequency sweep for all offers made by this desktop.
/// Shutdown only drops the sender. It never waits on a slow mount.
pub struct Sweeper {
    tx: mpsc::Sender<Weak<FileSet>>,
    cancel: Control,
}
impl Sweeper {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel::<Weak<FileSet>>();
        let cancel = Control::default();
        let c = cancel.clone();
        std::thread::spawn(move || {
            let Ok(root) = cache() else {
                return;
            };
            let mut live = Vec::<Weak<FileSet>>::new();
            loop {
                if c.check().is_err() {
                    break;
                }
                live.retain(|weak| {
                    let Some(set) = weak.upgrade() else {
                        return false;
                    };
                    if let Some(p) = &set.pin {
                        let _ = p.file.set_modified(SystemTime::now());
                    }
                    true
                });
                if root.is_dir()
                    && let Ok(_guard) = edit::private(&root, false)
                    && let Ok(_lock) = lock_sidecar(&root.join("active"), &c)
                {
                    let _ = inventory(&root, GRACE, &c);
                }
                match rx.recv_timeout(Duration::from_secs(45)) {
                    Ok(weak) => live.push(weak),
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Self { tx, cancel }
    }
    pub fn track(&self, offer: &Arc<FileSet>) {
        if offer.staged() {
            let _ = self.tx.send(Arc::downgrade(offer));
        }
    }
}
impl Drop for Sweeper {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> tempfile::TempDir {
        #[cfg(windows)]
        {
            static START: std::sync::Once = std::sync::Once::new();
            START.call_once(|| {
                let dll = backend_path();
                fs::create_dir_all(dll.parent().unwrap()).unwrap();
                if !dll.exists() {
                    fs::copy("../../engine/7z.dll", dll).unwrap();
                }
            });
        }
        tempfile::tempdir().unwrap()
    }
    #[test]
    fn transfers_preserve_relative_roots_pin_the_copy_and_clean_after_release() {
        let temp = setup();
        let dir = temp.path();
        let one = dir.join("first/取消 %.txt");
        let two = dir.join("second/取消 %.txt");
        let tree = dir.join("tree");
        let empty = tree.join("empty");
        for dest in [one.parent().unwrap(), two.parent().unwrap(), &empty] {
            fs::create_dir_all(dest).unwrap();
        }
        fs::write(&one, b"1").unwrap();
        fs::write(&two, b"2").unwrap();
        fs::write(one.parent().unwrap().join("not selected"), b"sibling").unwrap();
        fs::write(tree.join("#.txt"), b"Z").unwrap();
        let incoming = Incoming::read(
            vec![one.clone(), two.clone(), tree.clone()],
            &Control::default(),
        )
        .unwrap();
        assert!(incoming.grouped());
        let root = dir.join("cache");
        for format in [Format::Zip, Format::Seven] {
            let archive = dir.join(format!("input.{}", format.extension()));
            incoming
                .create(
                    &archive,
                    &CreateOptions {
                        format,
                        ..Default::default()
                    },
                    None,
                    &Control::default(),
                    |_| Ok(()),
                )
                .unwrap();
            let c = Control::default();
            let a = list(&archive, None, &c).unwrap();
            assert!(!a.entries.iter().any(|e| e.path.contains("not selected")));
            let select = Selection {
                base: String::new(),
                entries: vec!["first/取消 %.txt".into(), "tree".into()],
            };
            let set = FileSet::prepare_at(&root, &a, &select, None, &c).unwrap();
            assert_eq!(set.paths().len(), 2);
            let parent = set.paths()[0].parent().unwrap();
            assert_eq!(fs::read(parent.join("first/取消 %.txt")).unwrap(), b"1");
            assert_eq!(fs::read(parent.join("tree/#.txt")).unwrap(), b"Z");
            assert!(parent.join("tree/empty").is_dir());
            assert!(!parent.join("second").exists());
            assert_eq!(inventory(&root, Duration::ZERO, &c).unwrap(), (1, 2));
            assert_eq!(fs::read(parent.join("tree/#.txt")).unwrap(), b"Z");
            let exported = dir.join(format!("export-{}", format.extension()));
            let changed = dir.join("changed");
            fs::rename(&archive, &changed).unwrap();
            set.export(&exported, &Control::default()).unwrap();
            assert_eq!(fs::read(exported.join("first/取消 %.txt")).unwrap(), b"1");
            assert!(exported.join("tree/empty").is_dir());
            assert!(!exported.join("second").exists());
            assert_eq!(
                set.export(&exported, &Control::default()).unwrap_err().code,
                Code::Conflict
            );
            fs::rename(&changed, &archive).unwrap();
            let original = parent.to_owned();
            drop(set);
            assert_eq!(inventory(&root, GRACE, &c).unwrap(), (1, 2));
            assert_eq!(inventory(&root, Duration::ZERO, &c).unwrap(), (0, 0));
            assert!(!original.exists());
            #[cfg(target_os = "linux")]
            assert_eq!(a.check_source_with(&c).unwrap_err().code, Code::Changed);
            let a = list(&archive, None, &c).unwrap();
            let mut only = select.clone();
            only.entries = vec!["tree/empty".into()];
            let set = FileSet::prepare_at(&root, &a, &only, None, &c).unwrap();
            assert!(set.paths()[0].join("empty").is_dir());
            assert!(!set.paths()[0].join("#.txt").exists());
            let only_empty = dir.join(format!("empty-{}", format.extension()));
            set.export(&only_empty, &Control::default()).unwrap();
            assert!(only_empty.join("tree/empty").is_dir());
            assert!(!only_empty.join("tree/#.txt").exists());
            // A concurrent fork duplicates the open description until exec.
            // The lease belongs to the offer, not a copy of that descriptor.
            #[cfg(target_os = "linux")]
            let inherited = set.pin.as_ref().unwrap().file.try_clone().unwrap();
            drop(set);
            assert_eq!(inventory(&root, Duration::ZERO, &c).unwrap(), (0, 0));
            #[cfg(target_os = "linux")]
            drop(inherited);
            assert!(FileSet::prepare_at(&root, &a, &Selection::all(), None, &c).is_err());
            let abort = Control::default();
            abort.cancel();
            assert!(FileSet::prepare_at(&root, &a, &select, None, &abort).is_err());
            assert_eq!(inventory(&root, Duration::ZERO, &c).unwrap(), (0, 0));
        }
        fs::write(&one, b"replacement").unwrap();
        assert!(incoming.verify(&Control::default()).is_err());
        assert!(Incoming::read(vec![tree, empty], &Control::default()).is_err());
    }

    #[test]
    fn an_unfinished_offer_does_not_authorize_recursive_cleanup() {
        let temp = setup();
        let root = temp.path().join("cache");
        edit::private(&root, true).unwrap();
        let folder = root.join("send-0123456789abcdef");
        edit::private(&folder, true).unwrap();
        fs::write(folder.join(LEASE), b"").unwrap();
        let record = Record {
            owner: stamp(&folder).unwrap().id,
            bytes: 25,
            tree: None,
        };
        save(&folder.join(RECORD), &record, None).unwrap();
        let data = folder.join(DATA);
        fs::create_dir(&data).unwrap();
        fs::write(data.join("foreign"), b"unrecognized").unwrap();
        let visit = || inventory(&root, Duration::ZERO, &Control::default()).unwrap();
        assert_eq!(visit(), (1, 25));
        assert_eq!(fs::read(data.join("foreign")).unwrap(), b"unrecognized");
        fs::rename(data.join("foreign"), folder.join("foreign")).unwrap();
        assert_eq!(visit(), (1, 25));
        assert_eq!(fs::read(folder.join("foreign")).unwrap(), b"unrecognized");
        fs::rename(folder.join("foreign"), temp.path().join("saved")).unwrap();
        assert_eq!(visit(), (0, 0));
        assert!(!folder.exists());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn expired_offer_waits_for_an_active_reader_or_writer() {
        // Parallel tests spawning children can inherit every open descriptor
        // between fork and exec, including those marked CLOEXEC. Isolate the
        // assertion that the last close permits immediate exclusive leasing.
        const CHILD: &str = "TABA_ISOLATED_OFFER_TEST";
        if std::env::var_os(CHILD).is_none() {
            let name = std::thread::current().name().unwrap().to_owned();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &name])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{result:?}"
            );
            return;
        }
        let temp = setup();
        let root = temp.path().join("cache");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/打印机驱动.zip");
        let c = Control::default();
        let a = list(&path, None, &c).unwrap();
        let select = Selection {
            base: "Drivers/x64".into(),
            entries: vec!["说明.txt".into(), "打印机.inf".into()],
        };
        for writer in [false, true] {
            let set = FileSet::prepare_at(&root, &a, &select, None, &c).unwrap();
            let names = set.paths().to_vec();
            let open = File::options()
                .read(true)
                .write(writer)
                .open(&names[0])
                .unwrap();
            drop(set);
            assert_eq!(inventory(&root, Duration::ZERO, &c).unwrap().0, 1);
            assert!(names.iter().all(|p| p.is_file()));
            let inherited = open.try_clone().unwrap();
            drop(open);
            assert_eq!(inventory(&root, Duration::ZERO, &c).unwrap().0, 1);
            drop(inherited);
            assert_eq!(inventory(&root, Duration::ZERO, &c).unwrap(), (0, 0));
            assert!(names.iter().all(|p| !p.exists()));
        }
    }

    #[test]
    fn interrupted_session_never_reaps_unrecognized_changes() {
        let temp = setup();
        let root = temp.path().join("cache");
        let c = Control::default();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/打印机驱动.zip");
        let a = list(&path, None, &c).unwrap();
        let select = Selection {
            base: "Drivers/x64".into(),
            entries: vec!["说明.txt".into()],
        };
        let set = FileSet::prepare_at(&root, &a, &select, None, &c).unwrap();
        let copy = set.paths()[0].clone();
        fs::write(&copy, b"changed externally").unwrap();
        let dest = temp.path().join("export");
        assert!(set.export(&dest, &Control::default()).is_err());
        assert!(!dest.exists());
        drop(set);
        assert_eq!(inventory(&root, Duration::ZERO, &c).unwrap().0, 1);
        assert_eq!(fs::read(copy).unwrap(), b"changed externally");
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn reject_link_socket_and_replaced_parent_at_check() {
        use std::os::unix::{fs::symlink, net::UnixListener};
        let temp = setup();
        let folder = temp.path().join("folder");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("file");
        fs::write(&file, b"original").unwrap();
        let link = temp.path().join("link");
        symlink(&file, &link).unwrap();
        let socket = temp.path().join("socket");
        let _listener = UnixListener::bind(&socket).unwrap();
        let c = Control::default();
        for invalid in [socket, link] {
            assert!(Incoming::read(vec![file.clone(), invalid], &c).is_err());
        }
        let input = Incoming::read(vec![file.clone()], &c).unwrap();
        let moved = temp.path().join("moved");
        fs::rename(&folder, &moved).unwrap();
        symlink(moved, &folder).unwrap();
        assert!(input.verify(&c).is_err());
    }
}
