//! Explicit, local, copy-only file transfers. Paths received from another
//! process are untrusted even when the shell advertises a local file type.
use crate::*;
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

mod outgoing;
pub use outgoing::{FileSet, Sweeper};
mod uri;
pub use uri::{MAX_BYTES, parse_uris, write_uris};

const MAX_FILES: usize = 100_000;
fn limit() -> Error {
    Error::msg(Code::Limit, "transfer.limit")
}
fn invalid() -> Error {
    Error::msg(Code::UnsafePath, "transfer.invalid")
}

/// A detached form holds these versions, not the current selection or a fresh
/// read of the clipboard. The ordinary encoder revalidates all descendants.
#[derive(Clone, Debug)]
pub struct Incoming {
    paths: Vec<PathBuf>,
    names: Vec<String>,
    versions: Vec<(Stamp, u128)>,
    directory: bool,
    grouped: bool,
}

fn component(p: &Path) -> Result<&str> {
    let name = p.file_name().and_then(|n| n.to_str()).ok_or_else(invalid)?;
    validate_component(name)?;
    Ok(name)
}

fn snapshot(path: &Path) -> Result<(Stamp, u128, bool)> {
    let parent = path.parent().ok_or_else(invalid)?;
    let _guard = DirGuard::take(parent, false)?;
    let parent_id = stamp(parent)?.id;
    for p in parent.ancestors() {
        Stage::reject_source(p)?;
    }
    let (m, s) = stamped_metadata(path)?;
    if reparse(&m) || !(m.is_file() || m.is_dir()) {
        return Err(invalid().at(path));
    }
    if m.is_file() {
        open_snapshot(path, &s)?;
    } else {
        Stage::reject_source(path)?;
        std::fs::read_dir(path).map_err(|e| Error::io(e, path))?;
    }
    Ok((s, parent_id, m.is_dir()))
}

impl Incoming {
    pub fn read(paths: Vec<PathBuf>, c: &Control) -> Result<Self> {
        if paths.is_empty() {
            return Err(Error::option("create.source"));
        }
        if paths.len() > MAX_FILES {
            return Err(limit());
        }
        let mut sizes = IndexBudget::default();
        let mut result = Self {
            paths: Vec::new(),
            names: Vec::new(),
            versions: Vec::new(),
            directory: false,
            grouped: false,
        };
        let mut selected = HashSet::new();
        let mut counts = HashMap::new();
        c.begin("source.stage", Some(paths.len() as u64))?;
        for (i, raw) in paths.into_iter().enumerate() {
            c.check()?;
            if !raw.is_absolute() || raw.components().any(|p| p == Component::ParentDir) {
                return Err(invalid());
            }
            #[cfg(windows)]
            {
                // canonicalize() and shell clients can use the extended
                // spelling of a drive path. Reject UNC and device namespaces
                // before performing any file I/O.
                use std::path::Prefix;
                let Some(Component::Prefix(prefix)) = raw.components().next() else {
                    return Err(invalid());
                };
                if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
                    return Err(invalid());
                }
            }
            let p = normal(&raw)?;
            sizes.charge(p.as_os_str().len())?;
            let name = component(&p)?.to_owned();
            if !selected.insert(p.clone()) {
                return Err(Error::conflict(&p));
            }
            *counts.entry(key(&name)).or_insert(0usize) += 1;
            let (s, parent, dir) = snapshot(&p)?;
            result.directory |= dir;
            result.names.push(name);
            result.versions.push((s, parent));
            result.paths.push(p);
            if i.is_multiple_of(128) {
                c.update(|p| p.done = i as u64)?;
            }
        }
        // Preserve the immediate parent for colliding basenames only. Never
        // enumerate siblings or infer a shared root which might include them.
        let mut roots = HashSet::new();
        let mut groups = HashMap::<String, &Path>::new();
        for (path, name) in result.paths.iter().zip(&mut result.names) {
            c.check()?;
            if path.ancestors().skip(1).any(|p| selected.contains(p)) {
                return Err(Error::msg(Code::Ambiguous, "transfer.overlap").at(path));
            }
            if counts[&key(name)] > 1 {
                let dir = path.parent().ok_or_else(invalid)?;
                let parent = component(dir)?;
                if groups
                    .insert(key(parent), dir)
                    .is_some_and(|other| other != dir)
                {
                    return Err(Error::msg(Code::Ambiguous, "transfer.overlap").at(path));
                }
                *name = join_entry(parent, name);
                result.grouped = true;
            }
            if !roots.insert(key(name)) {
                return Err(Error::msg(Code::Ambiguous, "transfer.overlap").at(name.as_str()));
            }
        }
        for parent in groups.keys() {
            if roots.contains(parent) {
                return Err(Error::msg(Code::Ambiguous, "transfer.overlap").at(parent));
            }
        }
        Ok(result)
    }
    /// Resolve the disk-view drop default on a worker. Never invoke an
    /// association, installer or executable as part of format detection.
    pub fn looks_like_archive(&self) -> Result<bool> {
        use std::io::Read;
        if self.paths.len() != 1 || self.directory {
            return Ok(false);
        }
        let p = &self.paths[0];
        let mut header = Vec::new();
        open_snapshot(p, &self.versions[0].0)?
            .take(64 * 1024)
            .read_to_end(&mut header)?;
        Ok(Format::detect(&header).is_some()
            || Format::from_name(component(p)?).is_some()
            || Format::package_hint(p)
            || Format::executable_hint(p))
    }
    pub fn verify(&self, c: &Control) -> Result<()> {
        for (p, (expected, dir_id)) in self.paths.iter().zip(&self.versions) {
            c.check()?;
            let (actual, dir, _) = snapshot(p)?;
            if expected != &actual || dir != *dir_id {
                return Err(Error::msg(Code::Changed, "create.changed").at(p));
            }
        }
        Ok(())
    }
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }
    pub fn names(&self) -> &[String] {
        &self.names
    }
    pub fn directory(&self) -> bool {
        self.directory
    }
    pub fn grouped(&self) -> bool {
        self.grouped
    }
    pub fn create(
        &self,
        output: &Path,
        options: &CreateOptions,
        expected_rar: Option<&Path>,
        c: &Control,
        verify: impl Fn(&Control) -> Result<()>,
    ) -> Result<Report> {
        self.verify(c)?;
        create::create_named(
            output,
            &self.paths,
            options,
            c,
            expected_rar,
            Some(&self.names),
            |c| {
                self.verify(c)?;
                verify(c)
            },
        )
    }
    pub fn append(&self, a: &Archive, base: &str, c: &Control) -> Result<UpdatePlan> {
        self.verify(c)?;
        let plan = UpdatePlan::append_named(a, base, &self.paths, Some(&self.names), c)?;
        self.verify(c)?;
        Ok(plan)
    }
}
