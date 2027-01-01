//! Durable, explicit document leases. Opening a launcher, leaving a layer,
//! writing back or closing Taba never implies consent to delete plaintext.
use crate::{stage::remove_verified, *};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

mod continuity;
mod document;
pub use document::{Document, Editor, Launch, candidate};
const MANIFEST: &str = "record.json";
const LIMIT: u64 = 512 * 1024 * 1024;
pub const MAX_COPIES: usize = 64;
pub const TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_RECORD: u64 = 1024 * 1024;

fn bad() -> Error {
    Error::msg(Code::Changed, "edit.invalid")
}
fn limit() -> Error {
    Error::msg(Code::Limit, "edit.limit")
}
fn changed() -> Error {
    Error::msg(Code::Changed, "edit.changed")
}
#[cfg(target_os = "linux")]
use crate::directories::{Area, state_path as base};
#[cfg(not(target_os = "linux"))]
fn base() -> Result<PathBuf> {
    Ok(env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| Error::option("service.state"))?
        .join("taba"))
}

pub(crate) fn private(path: &Path, create: bool) -> Result<DirGuard> {
    if !path.is_absolute() {
        return Err(bad());
    }
    let guard = DirGuard::take(path, create)?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || reparse(&meta) {
        return Err(bad());
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no parameters and does not borrow memory.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(Error::msg(Code::Permission, "edit.private").at(path));
        }
        guard.verify(path)?;
    }
    Ok(guard)
}

#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
    identity: u128,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    directory: u128,
    source: PathBuf,
    original: Stamp,
    archive_hash: [u8; 32],
    chain: Vec<Member>,
    member: Member,
    baseline: [u8; 32],
    read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    encrypted_source: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    encodings: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct Copy {
    folder: PathBuf,
    record: Record,
    revision: Stamp,
}
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub copy: Copy,
    pub version: Stamp,
    pub digest: [u8; 32],
}
#[derive(Default, Debug)]
pub struct Inventory {
    pub copies: Vec<Copy>,
    pub damaged: Vec<PathBuf>,
}

fn valid_id(name: &str) -> bool {
    name.len() == 20
        && name.starts_with("doc-")
        && name[4..].bytes().all(|b| b.is_ascii_alphanumeric())
}
fn encoded(record: &Record) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(record).map_err(|_| bad())?;
    if bytes.len() as u64 > MAX_RECORD {
        return Err(limit());
    }
    Ok(bytes)
}
fn save(path: &Path, record: &Record, before: &Stamp) -> Result<Stamp> {
    save_sidecar(path, Some(before), &encoded(record)?)?;
    stamp(path)
}
fn document_name(member: &Member) -> String {
    // Checkout and inventory validate candidate extensions before use.
    let ext = Path::new(&member.path).extension().unwrap_or_default();
    format!("document.{}", ext.to_string_lossy())
}

/// Includes encrypted headers and the actual member carrying each nested layer.
pub fn protected_chain(mut a: &Archive) -> bool {
    loop {
        if a.header_encrypted {
            return true;
        }
        let Some(parent) = a.parent.as_deref() else {
            return false;
        };
        let Some(member) = a.chain.last() else {
            return true;
        };
        if parent
            .entries
            .get(member.index as usize)
            .is_none_or(|e| e.path != member.path || e.encrypted)
        {
            return true;
        }
        a = parent;
    }
}

impl Store {
    /// Display the intended location without creating a plaintext store.
    pub fn system_path() -> Result<PathBuf> {
        Ok(base()?.join("edits"))
    }
    pub fn system() -> Result<Self> {
        let root = Self::system_path()?;
        #[cfg(target_os = "linux")]
        Area::Edits.private(root.clone())?;
        Self::open(&root)
    }
    pub fn existing() -> Result<Option<Self>> {
        let root = Self::system_path()?;
        #[cfg(target_os = "linux")]
        Area::Edits.inspect(&root, true)?;
        if existing(&root)?.is_none() {
            return Ok(None);
        }
        Self::from_path(&root, false).map(Some)
    }
    pub fn open(root: &Path) -> Result<Self> {
        Self::from_path(root, true)
    }
    fn from_path(root: &Path, create: bool) -> Result<Self> {
        let root = normal(root)?;
        let _guard = private(&root, create)?;
        let identity = stamp(&root)?.id;
        Ok(Self { root, identity })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    fn check(&self) -> Result<DirGuard> {
        let guard = private(&self.root, false)?;
        if stamp(&self.root)?.id != self.identity {
            return Err(bad());
        }
        Ok(guard)
    }
    pub fn inventory(&self, c: &Control) -> Result<Inventory> {
        let _guard = self.check()?;
        let mut result = Inventory::default();
        let entries = fs::read_dir(&self.root);
        #[cfg(target_os = "linux")]
        let entries = entries.map_err(|e| Area::Edits.error(&self.root, e.into()));
        for entry in entries? {
            c.check()?;
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str().filter(|n| valid_id(n)) else {
                continue;
            };
            match self.load(id) {
                Ok(copy) => result.copies.push(copy),
                Err(_) => result.damaged.push(entry.path()),
            }
        }
        result.copies.sort_by(|a, b| {
            b.revision
                .modified
                .cmp(&a.revision.modified)
                .then_with(|| a.id().cmp(b.id()))
        });
        Ok(result)
    }
    pub fn load(&self, id: &str) -> Result<Copy> {
        let _guard = self.check()?;
        if !valid_id(id) {
            return Err(bad());
        }
        let folder = self.root.join(id);
        let _lock = private(&folder, false)?;
        let manifest = folder.join(MANIFEST);
        let revision = stamp(&manifest)?;
        if revision.size > MAX_RECORD {
            return Err(bad());
        }
        let mut bytes = Vec::new();
        open_snapshot(&manifest, &revision)?
            .take(MAX_RECORD + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 != revision.size || stamp(&manifest)? != revision {
            return Err(bad());
        }
        let record: Record = serde_json::from_slice(&bytes).map_err(|_| bad())?;
        if record.version != 1
            || !record.source.is_absolute()
            || record.directory != stamp(&folder)?.id
            || (!record.encodings.is_empty()
                && (record.encodings.len() != record.chain.len() + 1
                    || record
                        .encodings
                        .iter()
                        .any(|v| !ZIP_ENCODINGS.contains(&v.as_str()))))
            || record.chain.len() >= MAX_LAYERS
            || !candidate(&record.member.path)
            || record
                .chain
                .iter()
                .chain([&record.member])
                .any(|m| relative(&m.path).as_ref().ok() != Some(&m.path))
        {
            return Err(bad());
        }
        let copy = Copy {
            folder,
            record,
            revision,
        };
        copy.file_stamp()?;
        Ok(copy)
    }

    fn admit(&self, len: u64, c: &Control) -> Result<()> {
        let existing = self.inventory(c)?;
        if existing.copies.len() + existing.damaged.len() >= MAX_COPIES {
            return Err(Error::msg(Code::Limit, "edit.count_limit"));
        }
        let mut used = len;
        for copy in existing.copies {
            c.check()?;
            used = used.saturating_add(copy.file_stamp()?.size);
        }
        if used > TOTAL_BYTES {
            return Err(Error::msg(Code::Limit, "edit.bytes_limit"));
        }
        Ok(())
    }

    /// Publish the document and manifest together. Never expose a partially
    /// initialized copy to other Taba windows or the recovery inventory.
    pub fn checkout(
        &self,
        a: &Archive,
        path: &str,
        password: Option<&str>,
        c: &Control,
    ) -> Result<Copy> {
        a.check_source_with(c)?;
        let e = a.member(path, c)?;
        if !candidate(&e.path) || e.attributes >> 16 & 0o111 != 0 {
            return Err(Error::msg(Code::Unsupported, "edit.unsafe").at(path));
        }
        let len = e.size.filter(|n| *n <= LIMIT).ok_or_else(limit)?;
        // The catalog flag is a snapshot. Before offering write-back,
        // check record layout, source access, and every ancestor again.
        // Loss of this source identity must also stop read-only checkout.
        let read_only = match a.writable(c) {
            Ok(()) => false,
            Err(err) if matches!(err.code, Code::Changed | Code::Cancelled | Code::Conflict) => {
                return Err(err);
            }
            Err(_) => true,
        };
        let _guard = self.check()?;
        self.admit(len, c)?;
        check_space(&self.root, len.saturating_mul(2).saturating_add(MAX_RECORD))?;
        let tmp = Stage::open(&self.root)?;
        tmp.reserve(Some(len))?;
        extract::unpack(a, &[e.index], &tmp, password, c)?;
        let material = tmp.path().join(e.index.to_string());
        let baseline = extract::hash_open(&tmp.open_owned(&material, false)?, c)?;
        Document::check(&e.path, tmp.open_owned(&material, false)?)?;
        let archive_hash = source_digest(&a.path, &a.stamps[0], c)?;
        a.check_source_with(c)?;
        c.check()?;
        let _again = self.check()?;
        let id = tmp
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(".taba-"))
            .ok_or_else(bad)?;
        let folder = self.root.join(format!("doc-{id}"));
        let target = delivery::Target::new(&folder, MAX_RECORD)?;
        let mut tree = target.start(&tmp)?;
        let record = Record {
            version: 1,
            directory: tree.directory_id(),
            source: a.path.clone(),
            original: a.stamps[0].clone(),
            archive_hash,
            chain: a.chain.clone(),
            member: Member {
                path: e.path.clone(),
                index: e.index,
            },
            baseline,
            read_only,
            written: None,
            encodings: a.encoding_chain(),
            encrypted_source: (e.encrypted || protected_chain(a)).then_some(true),
        };
        c.check()?;
        let manifest = tmp.path().join(MANIFEST);
        tmp.create(&manifest)?.write_all(&encoded(&record)?)?;
        tree.put(&manifest, MANIFEST)?;
        tree.put(&material, &document_name(&record.member))?;
        // Serialize only the quota check and atomic handoff. Large archive
        // hashes, unpacking and document validation do not hold this lock.
        let lease = lock_sidecar(&self.root.join("collection"), c)?;
        self.admit(len, c)?;
        tree.publish_copy(c, || {
            self.check()?;
            a.check_source_with(c)
        })?;
        drop(lease);
        let revision = stamp(&folder.join(MANIFEST))?;
        let copy = Copy {
            folder,
            record,
            revision,
        };
        let snapshot = copy.snapshot(c)?;
        if snapshot.digest != baseline {
            return Err(bad());
        }
        Ok(copy)
    }
}

impl Copy {
    pub fn id(&self) -> &str {
        self.folder
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
    }
    pub fn directory(&self) -> &Path {
        &self.folder
    }
    pub fn path(&self) -> PathBuf {
        self.folder.join(document_name(&self.record.member))
    }
    fn reopen(&self, c: &Control) -> Result<Archive> {
        let r = &self.record;
        let mut archive = list(&r.source, None, c)?.decoded(r.codec(0), c)?;
        for (i, member) in r.chain.iter().enumerate() {
            archive = std::sync::Arc::new(archive)
                .enter(&member.path, None, c)?
                .decoded(r.codec(i + 1), c)?;
        }
        Ok(archive)
    }
    pub fn location(&self) -> Place {
        Place {
            source: self.record.source.clone(),
            chain: self.record.chain.iter().map(|m| m.path.clone()).collect(),
            base: parent_entry(&self.record.member.path).into(),
        }
    }
    pub fn member(&self) -> &Member {
        &self.record.member
    }
    pub fn logical_name(&self) -> String {
        let mut place = self.location();
        place.base.clone_from(&self.record.member.path);
        place.address(true)
    }
    pub fn encrypted_source(&self) -> bool {
        self.record.encrypted_source == Some(true)
    }
    pub fn writable(&self) -> bool {
        !self.record.read_only
    }
    fn check(&self) -> Result<DirGuard> {
        let guard = private(&self.folder, false)?;
        if stamp(&self.folder)?.id != self.record.directory
            || stamp(&self.folder.join(MANIFEST))? != self.revision
        {
            return Err(bad());
        }
        Ok(guard)
    }
    pub fn file_stamp(&self) -> Result<Stamp> {
        let _guard = self.check()?;
        let (meta, s) = stamped_metadata(&self.path())?;
        if !meta.is_file() {
            return Err(bad());
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
                return Err(bad());
            }
        }
        Ok(s)
    }
    pub fn snapshot(&self, c: &Control) -> Result<Snapshot> {
        let version = self.file_stamp()?;
        let digest = source_digest(&self.path(), &version, c)?;
        Ok(Snapshot {
            copy: self.clone(),
            version,
            digest,
        })
    }
}

impl Snapshot {
    pub fn modified(&self) -> bool {
        self.digest != self.copy.record.baseline
    }
    pub fn validate(&self, c: &Control) -> Result<()> {
        if self.copy.file_stamp()? != self.version
            || source_digest(&self.copy.path(), &self.version, c)? != self.digest
        {
            return Err(changed());
        }
        Ok(())
    }
    pub fn export(&self, destination: &Path, c: &Control) -> Result<Report> {
        let target = normal(destination)?;
        let dir = target
            .parent()
            .ok_or_else(|| Error::option("paths.parent"))?;
        let _guard = DirGuard::take(dir, false)?;
        if existing(&target)?.is_some() {
            return Err(Error::conflict(target));
        }
        if target.starts_with(&self.copy.folder) {
            return Err(Error::option("edit.location"));
        }
        self.validate(c)?;
        check_space(dir, self.version.size)?;
        Stage::write(dir, |tmp| {
            let candidate = tmp.path().join("export");
            modify::duplicate(tmp, &self.copy.path(), &candidate, c)?;
            if extract::hash_open(&tmp.open_owned(&candidate, false)?, c)? != self.digest {
                return Err(changed());
            }
            self.validate(c)?;
            c.commit()?;
            tmp.publish_to(&candidate, &target, Some(&_guard))?;
            Ok(Report {
                completed: vec![target.display().to_string()],
                ..Report::default()
            })
        })
    }
    pub fn apply(&self, c: &Control) -> Result<Copy> {
        let mut copy = self.copy.clone();
        if !copy.writable() {
            return Err(Error::msg(Code::ReadOnly, "edit.readonly"));
        }
        let _guard = copy.check()?;
        let _lease = lock_sidecar(&copy.folder.join(MANIFEST), c)?;
        self.validate(c)?;
        let history = continuity::Continuity::lock(&copy, c)?;
        let place = copy.location();
        let source = &place.source;
        let (a, verified_digest) = history.resolve(&copy, false, c)?;
        if let Some(saved) = history.published(&copy)? {
            // Resolve checked the archive, every layer and the saved leaf.
            // Never let an intervening editor save be acknowledged by this retry.
            if self.digest != saved {
                return Err(changed());
            }
            self.validate(c)?;
            a.check_source_with(c)?;
            copy.record.member.index = a.member(&copy.record.member.path, c)?.index;
            copy.record.chain = a.chain;
            copy.record.original = a.stamps[0].clone();
            copy.record.archive_hash = verified_digest;
            copy.record.baseline = saved;
            copy.record.written = Some(true);
            c.commit()?;
            copy.revision = save(&copy.folder.join(MANIFEST), &copy.record, &copy.revision)?;
            return Ok(copy);
        }
        if !self.modified() {
            return Ok(copy);
        }
        copy.record.member.index = a.member(&copy.record.member.path, c)?.index;
        copy.record.chain.clone_from(&a.chain);
        copy.record.original = a.stamps[0].clone();
        let plan = UpdatePlan::replace_member(&a, &copy.record.member, &copy.path(), c)?;
        copy.record.archive_hash = verified_digest;
        if plan.source_digest() != copy.record.archive_hash {
            return Err(changed());
        }
        let mut published = None;
        let mut restored = None;
        let result = plan.commit_checked(
            &a,
            true,
            c,
            || self.validate(c),
            |s, h| match h {
                Some(digest) => published = Some((s.clone(), digest)),
                None => restored = Some(s.clone()),
            },
        );
        if let Some(stamp) = restored {
            // Keep the edit pending. Record only the proven rollback stamp,
            // never a new version sampled after an arbitrary conflict.
            copy.record.original = stamp;
            save(&copy.folder.join(MANIFEST), &copy.record, &copy.revision)?;
        }
        let mut report = result?;
        let rebase = (|| -> Result<()> {
            let (version, digest) = published.ok_or_else(changed)?;
            let updated = copy.reopen(c)?;
            if updated.stamps[0] != version || source_digest(source, &version, c)? != digest {
                return Err(changed());
            }
            let e = updated.member(&copy.record.member.path, c)?;
            history.advance(self, &copy.record, &a, (&version, digest), c)?;
            copy.record.member.index = e.index;
            copy.record.chain = updated.chain;
            copy.record.original = version;
            copy.record.archive_hash = digest;
            copy.record.baseline = self.digest;
            copy.record.written = Some(true);
            copy.revision = save(&copy.folder.join(MANIFEST), &copy.record, &copy.revision)?;
            Ok(())
        })();
        if let Err(e) = rebase {
            let mut err = Error::msg(Code::Changed, "edit.rebase").caused_by(e);
            report.warnings = 1;
            err.partial = Some(Box::new(report));
            return Err(err);
        }
        Ok(copy)
    }
    fn verify_discard(&self, lock_id: u128, c: &Control) -> Result<()> {
        let copy = &self.copy;
        let lock = copy.folder.join("record.json.lock");
        let doc = copy.path();
        let record = copy.folder.join(MANIFEST);
        if stamp(&lock)?.id != lock_id {
            return Err(bad());
        }
        for entry in fs::read_dir(&copy.folder)? {
            let p = entry?.path();
            if p != doc && p != record && p != lock {
                return Err(Error::msg(Code::Conflict, "edit.extra").at(&copy.folder));
            }
        }
        self.validate(c)
    }

    /// Only explicit discard may remove an edited copy. Never recurse through
    /// unknown editor backup/lock files or follow a replacement symlink.
    pub fn discard(&self, c: &Control) -> Result<()> {
        self.remove(false, c)
    }

    pub fn written(&self) -> bool {
        self.copy.record.written == Some(true)
    }

    fn verified_source(&self, c: &Control) -> Result<continuity::Continuity> {
        if !self.copy.writable() {
            return Err(Error::msg(Code::ReadOnly, "edit.readonly"));
        }
        let history = continuity::Continuity::lock(&self.copy, c)?;
        if history.published(&self.copy)?.is_some() {
            return Err(changed());
        }
        let (archive, _) = history.resolve(&self.copy, true, c)?;
        archive.writable(c)?;
        Ok(history)
    }

    pub fn cleanup_candidate(&self, c: &Control) -> Result<()> {
        let copy = &self.copy;
        let _guard = copy.check()?;
        let lease = lock_sidecar(&copy.folder.join(MANIFEST), c)?;
        let lock_id = file_identity(&lease, &copy.folder.join("record.json.lock"))?;
        self.verify_discard(lock_id, c)?;
        let _history = self.verified_source(c)?;
        if self.modified() {
            return Err(Error::msg(Code::Conflict, "edit.detected"));
        }
        self.idle()?;
        Ok(())
    }

    fn idle(&self) -> Result<()> {
        if self.modified()
            || self.version.readonly
            || self.version.changed.is_none()
            || self.version.modified.is_none()
        {
            return Err(changed());
        }
        #[cfg(target_os = "linux")]
        FileLease::idle(&self.copy.path(), &self.version)?.check()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            fs::File::options()
                .read(true)
                .share_mode(0)
                .open(self.copy.path())
                .map_err(|_| Error::msg(Code::Conflict, "edit.writer"))?;
        }
        Ok(())
    }

    /// Requires explicit user confirmation that all selected editors are closed.
    pub fn clean(&self, c: &Control) -> Result<()> {
        self.remove(true, c)
    }

    fn remove(&self, batch: bool, c: &Control) -> Result<()> {
        let copy = &self.copy;
        let guard = copy.check()?;
        let lease = lock_sidecar(&copy.folder.join(MANIFEST), c)?;
        let lock_id = file_identity(&lease, &copy.folder.join("record.json.lock"))?;
        self.verify_discard(lock_id, c)?;
        let _history = if batch {
            self.idle()?;
            let history = self.verified_source(c)?;
            c.check()?;
            Some(history)
        } else {
            c.commit()?;
            None
        };
        #[cfg(target_os = "linux")]
        let retired = self.retire(&guard, lock_id, batch, c)?;
        #[cfg(target_os = "linux")]
        let copy = &retired;
        #[cfg(windows)]
        if !crate::stage::remove_document(&copy.path(), &self.version, batch) {
            return Err(bad());
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        if batch || !remove_verified(&copy.path(), self.version.id, false) {
            return Err(bad());
        }
        if !remove_verified(&copy.folder.join(MANIFEST), copy.revision.id, false) {
            return Err(bad());
        }
        drop(lease);
        drop(guard);
        if !remove_verified(&copy.folder.join("record.json.lock"), lock_id, false)
            || !remove_verified(&copy.folder, copy.record.directory, true)
        {
            return Err(bad());
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn retire(&self, guard: &DirGuard, lock_id: u128, batch: bool, c: &Control) -> Result<Copy> {
        isolate_private(&self.copy.folder, guard, |other| {
            let mut isolated = self.clone();
            isolated.copy.folder = other.to_owned();
            // A process which still has the old document open for writing
            // must be able to finish. A read lease also covers in-place saves.
            let doc = isolated.copy.path();
            let reader = if batch {
                isolated.verify_discard(lock_id, c)?;
                let exclusive = FileLease::idle(&doc, &self.version)?;
                if isolated.copy.file_stamp()? != self.version {
                    return Err(changed());
                }
                exclusive
            } else {
                let reader = FileLease::readers_only(&doc, &self.version)?;
                isolated.verify_discard(lock_id, c)?;
                reader
            };
            guard.verify(other)?;
            reader.check()?;
            if !remove_verified(&doc, self.version.id, false) {
                return Err(bad());
            }
            Ok(isolated.copy)
        })
    }
}

/// Move a private directory as a unit before the final version check. A
/// replace-save at the original path can no longer be removed after its
/// identity check. Both names remain discoverable after an abrupt exit.
#[cfg(target_os = "linux")]
pub(crate) fn isolate_private<T>(
    folder: &Path,
    guard: &DirGuard,
    action: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    let parent = private(folder.parent().ok_or_else(bad)?, false)?;
    let id = folder
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|s| s.is_ascii() && !s.is_empty())
        .ok_or_else(bad)?;
    let last = if id.ends_with('0') { '1' } else { '0' };
    let other = folder.with_file_name(format!("{}{last}", &id[..id.len() - 1]));
    linux::publish_tree(folder, &other, guard, &parent)?;
    match action(&other) {
        Ok(value) => Ok(value),
        Err(error) => {
            // Never overwrite a directory created by another save.
            linux::publish_tree(&other, folder, guard, &parent).map_err(|_| bad().at(&other))?;
            Err(error)
        }
    }
}

#[test]
fn recovery_remains_available_above_checkout_limit() {
    let sandbox = tempfile::tempdir().unwrap();
    let store = Store::open(&sandbox.path().join("edits")).unwrap();
    let control = Control::default();
    for count in 1..=MAX_COPIES + 1 {
        fs::create_dir(store.root().join(format!("doc-{count:016}"))).unwrap();
        if count >= MAX_COPIES - 1 {
            assert_eq!(store.inventory(&control).unwrap().damaged.len(), count);
            assert_eq!(store.admit(0, &control).is_ok(), count < MAX_COPIES);
        }
    }
}
