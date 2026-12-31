//! Atomic publication of an independently verified set to a *new* directory.
//! The parent is pinned before any work. No replace, cross-device copy, or
//! recursive cleanup of a subtree whose ownership we cannot establish.
use crate::*;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

pub(crate) struct Target {
    output: PathBuf,
    parent: DirGuard,
}

impl Target {
    pub(crate) fn new(output: &Path, bytes: u64) -> Result<Self> {
        let output = normal(output)?;
        let parent = output
            .parent()
            .ok_or_else(|| Error::option("repair.destination"))?;
        validate_component(
            output
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| Error::option("repair.destination"))?,
        )?;
        let guard = DirGuard::take(parent, false)?;
        if existing(&output)?.is_some() {
            return Err(Error::conflict(output));
        }
        check_space(parent, bytes)?;
        Ok(Self {
            output,
            parent: guard,
        })
    }
    pub(crate) fn parent(&self) -> &Path {
        self.output.parent().unwrap()
    }
    pub(crate) fn start<'a>(&'a self, stage: &'a Stage) -> Result<Tree<'a>> {
        self.start_in(stage, stage.path().join("verified"))
    }
    /// Under an exclusive, private transfer lease the unadvertised tree
    /// already has its final path. Track every file even before publication.
    pub(crate) fn private_copy<'a>(&'a self, stage: &'a Stage) -> Result<Tree<'a>> {
        if stage.path().parent() != Some(self.parent()) {
            return Err(Error::msg(Code::Changed, "paths.delivery"));
        }
        edit::private(self.parent(), false)?;
        self.start_in(stage, self.output.clone())
    }
    fn start_in<'a>(&'a self, stage: &'a Stage, root: PathBuf) -> Result<Tree<'a>> {
        stage.checked_dir()?;
        let guard = DirGuard::take(&root, true)?;
        if !guard.created_leaf {
            return Err(Error::conflict(root));
        }
        let root_id = stamp(&root)?.id;
        Ok(Tree {
            target: self,
            stage,
            root,
            root_id,
            guard,
            dirs: HashMap::new(),
            files: HashMap::new(),
            published: false,
        })
    }
}

pub(crate) struct Tree<'a> {
    target: &'a Target,
    stage: &'a Stage,
    root: PathBuf,
    root_id: u128,
    guard: DirGuard,
    dirs: HashMap<PathBuf, u128>,
    files: HashMap<PathBuf, Stamp>,
    published: bool,
}
impl Tree<'_> {
    pub(crate) fn directory_id(&self) -> u128 {
        self.root_id
    }
    fn check_root(&self) -> Result<()> {
        self.stage.checked_dir()?;
        if stamp(&self.root)?.id != self.root_id {
            return Err(Error::msg(Code::Changed, "paths.identity"));
        }
        #[cfg(target_os = "linux")]
        self.guard.verify(&self.root)?;
        Ok(())
    }
    pub(crate) fn directory(&mut self, name: &str) -> Result<()> {
        self.check_root()?;
        let mut dest = self.root.clone();
        for part in relative(name)?.split('/') {
            dest.push(part);
            if let Some(id) = self.dirs.get(&dest) {
                if stamp(&dest)?.id != *id {
                    return Err(Error::conflict(&dest));
                }
            } else {
                let dir = DirGuard::take(&dest, true)?;
                if !dir.created_leaf {
                    return Err(Error::conflict(&dest));
                }
                self.dirs.insert(dest.clone(), stamp(&dest)?.id);
            }
        }
        Ok(())
    }
    pub(crate) fn put(&mut self, from: &Path, name: &str) -> Result<()> {
        self.check_root()?;
        self.stage.open_owned(from, cfg!(windows))?.sync_all()?;
        let name = relative(name)?;
        if let Some((parent, _)) = name.rsplit_once('/') {
            self.directory(parent)?;
        }
        let dest = self.root.join(name);
        let parent = DirGuard::take(dest.parent().unwrap(), false)?;
        self.check_root()?;
        self.stage.publish_to(from, &dest, Some(&parent))?;
        let after = stamp(&dest)?;
        self.files.insert(dest, after);
        Ok(())
    }

    fn verify(&self, c: &Control) -> Result<()> {
        self.check_root()?;
        let mut seen = 0usize;
        for dir in std::iter::once(&self.root).chain(self.dirs.keys()) {
            c.check()?;
            let guard = DirGuard::take(dir, false)?;
            #[cfg(target_os = "linux")]
            let listing = guard.anchor();
            #[cfg(not(target_os = "linux"))]
            let listing = dir.to_path_buf();
            for item in fs::read_dir(&listing)? {
                c.check()?;
                let entry = item?;
                let path = dir.join(entry.file_name());
                let ty = entry.file_type()?;
                let identity = stamp(&path)?;
                if !(ty.is_file() && self.files.get(&path) == Some(&identity)
                    || ty.is_dir() && self.dirs.get(&path) == Some(&identity.id))
                {
                    return Err(Error::msg(Code::Changed, "paths.delivery"));
                }
                seen += 1;
            }
            #[cfg(target_os = "linux")]
            fs::File::open(&listing)?.sync_all()?;
            drop(guard);
        }
        if seen != self.files.len() + self.dirs.len() || seen == 0 {
            return Err(Error::msg(Code::Changed, "paths.delivery"));
        }
        Ok(())
    }
    pub(crate) fn retain_private(
        mut self,
        c: &Control,
        save: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if self.root != self.target.output {
            return Err(Error::msg(Code::Changed, "paths.delivery"));
        }
        self.verify(c)?;
        save()?;
        self.published = true;
        Ok(())
    }
    pub(crate) fn publish(self, c: &Control, before: impl FnOnce() -> Result<()>) -> Result<()> {
        self.finish(c, before, Control::commit)
    }
    /// A complete private copy may survive cancellation. The caller must
    /// still be able to cancel subsequent work such as handler discovery.
    pub(crate) fn publish_copy(
        self,
        c: &Control,
        before: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.finish(c, before, Control::check)
    }
    fn finish(
        mut self,
        c: &Control,
        before: impl FnOnce() -> Result<()>,
        finalize: fn(&Control) -> Result<()>,
    ) -> Result<()> {
        self.verify(c)?;
        before()?;
        let to = &self.target.output;
        if existing(to)?.is_some() {
            return Err(Error::conflict(to));
        }
        self.check_root()?;
        finalize(c)?;
        #[cfg(target_os = "linux")]
        linux::publish_tree(&self.root, to, &self.guard, &self.target.parent)?;
        #[cfg(not(target_os = "linux"))]
        {
            let _pin = &self.target.parent;
            self.guard.release_leaf();
            crate::extract::place_new(&self.root, to)?;
        }
        self.published = true;
        Ok(())
    }
}
impl Drop for Tree<'_> {
    fn drop(&mut self) {
        if self.published || self.check_root().is_err() {
            return;
        }
        for (path, before) in &self.files {
            if stamp(path).ok().as_ref() == Some(before) {
                stage::remove_verified(path, before.id, false);
            }
        }
        let mut dirs = self.dirs.iter().collect::<Vec<_>>();
        dirs.sort_by_key(|(p, _)| std::cmp::Reverse(p.components().count()));
        for (path, id) in dirs {
            stage::remove_verified(path, *id, true);
        }
        self.guard.release_leaf();
        stage::remove_verified(&self.root, self.root_id, true);
    }
}

#[test]
fn all_members_appear_in_one_new_directory_or_none() {
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("result");
    assert!(matches!(
        Target::new(&dest, u64::MAX),
        Err(Error {
            code: Code::Space,
            ..
        })
    ));
    let deliver = |hook: fn(&Path) -> Result<()>| {
        let target = Target::new(&dest, 12)?;
        Stage::scratch(target.parent(), |stage| {
            let mut tree = target.start(stage)?;
            for name in ["first", "last"] {
                let from = stage.path().join(name);
                stage.create(&from)?.write_all(name.as_bytes())?;
                tree.put(&from, &format!("inside/{name}"))?;
                assert!(!dest.exists());
            }
            tree.publish(&Control::default(), || hook(&dest))
        })
    };
    assert_eq!(
        deliver(|_| Err(Error::cancelled())).unwrap_err().code,
        Code::Cancelled
    );
    assert_eq!(
        deliver(|_| Err(Error::msg(Code::Space, "repair.space")))
            .unwrap_err()
            .code,
        Code::Space
    );
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    assert!(
        deliver(|to| {
            fs::create_dir(to)?;
            fs::write(to.join("prior"), b"original")?;
            Ok(())
        })
        .is_err()
    );
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
    assert_eq!(fs::read(dest.join("prior")).unwrap(), b"original");
    fs::rename(&dest, tmp.path().join("prior")).unwrap();
    deliver(|_| Ok(())).unwrap();
    assert_eq!(fs::read(dest.join("inside/last")).unwrap(), b"last");
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
}
