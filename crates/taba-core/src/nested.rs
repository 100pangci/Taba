//! A nested archive retains its parent, not a path to a disposable copy.
//! Only the root's original pathname and member identities cross UI/CLI boundaries.
use crate::*;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

pub const MAX_LAYERS: usize = 8;
static OPENING: AtomicUsize = AtomicUsize::new(0);
struct Slot;
impl Slot {
    fn acquire() -> Result<Self> {
        OPENING
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 4).then_some(n + 1)
            })
            .map_err(|_| Error::msg(Code::Limit, "nested.busy"))?;
        Ok(Self)
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        OPENING.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Member {
    pub path: String,
    pub index: u32,
}

impl Archive {
    pub fn logical_name(&self) -> String {
        let mut name = self.path.display().to_string();
        for member in &self.chain {
            name.push_str(" » \\");
            name.push_str(&member.path.replace('/', "\\"));
        }
        name
    }

    pub fn layer_size(&self) -> Option<u64> {
        self.sdk_parts()
            .1
            .iter()
            .try_fold(0u64, |n, s| n.checked_add(s.size))
    }

    /// Exact single-file selection, including collision checks for synthesized
    /// parent directories. Never substitute a row with the same basename.
    pub fn member(&self, path: &str, c: &Control) -> Result<&Entry> {
        let path = relative(path)?;
        let selection = Selection {
            base: String::new(),
            entries: vec![path.clone()],
        };
        let mapped = extract::map_with_control(self, &selection, Some(c))?;
        let [item] = mapped.as_slice() else {
            return Err(Error::msg(Code::Ambiguous, "nested.single").at(path));
        };
        let e = &self.entries[item.index as usize];
        if e.path != path || e.link || e.dir() || e.index != item.index {
            return Err(Error::msg(Code::UnsafePath, "nested.single").at(path));
        }
        Ok(e)
    }

    /// The caller selects the exact member with `member`. Reading an archive
    /// or a document shares one private stage and the same byte budget.
    pub(crate) fn stage_member(
        &self,
        member: &Entry,
        ceiling: Option<u64>,
        password: Option<&str>,
        c: &Control,
    ) -> Result<compound::Backing> {
        let path = &member.path;
        let stage = Stage::reading().map_err(|e| e.at(path))?;
        match ceiling {
            Some(limit) => stage.reserve_within(member.size, limit),
            None => stage.reserve(member.size),
        }
        .map_err(|e| e.at(path))?;
        extract::unpack(self, &[member.index], &stage, password, c).map_err(|e| e.at(path))?;
        let part = stage.path().join(member.index.to_string());
        let stamp = stamp(&part).map_err(|e| e.at(path))?;
        stage.measured(stamp.size)?;
        Ok(compound::Backing {
            stage: Some(stage),
            part,
            stamp,
        })
    }

    pub fn enter(
        self: &Arc<Self>,
        path: &str,
        password: Option<&str>,
        c: &Control,
    ) -> Result<Self> {
        let _slot = Slot::acquire()?;
        if self.chain.len() + 1 >= MAX_LAYERS {
            return Err(Error::msg(Code::Limit, "nested.depth").at(path));
        }
        self.check_source_with(c)?;
        let member = self.member(path, c)?;
        let hint = Path::new(&member.path);
        if is_volume(hint) {
            return Err(Error::msg(Code::Unsupported, "nested.split").at(path));
        }
        let mut layer = self.stage_member(member, None, password, c)?;
        let part = &layer.part;
        let mut child = engine::list_parts(vec![part.clone()], hint, password, c, false)
            .map_err(|e| e.at(path))?;
        if child.stamps.first() != Some(&layer.stamp) || layer.open().is_err() {
            return Err(Error::msg(Code::Changed, "compound.changed").at(path));
        }
        if child.backing.is_none() {
            layer.pin(member)?;
            child.backing = Some(Arc::new(layer));
        }
        child.directory_id = self.directory_id;
        child.path.clone_from(&self.path);
        child.parts.clone_from(&self.parts);
        child.stamps.clone_from(&self.stamps);
        child.parent = Some(self.clone());
        child.chain.clone_from(&self.chain);
        child.chain.push(Member {
            path: member.path.clone(),
            index: member.index,
        });
        let stem = hint
            .file_stem()
            .ok_or_else(|| Error::option("nested.single"))?;
        child.suggested = self.path.with_file_name(stem);
        if child.suggested == child.path {
            child.suggested = self.path.with_extension("out");
        }
        child.check_source_with(c)?;
        Ok(child)
    }
}

pub fn list_chain(
    path: &Path,
    chain: &[String],
    password: Option<&str>,
    c: &Control,
) -> Result<Archive> {
    list_chain_with_names(path, chain, &[], password, c)
}

/// The nth override belongs to the archive containing the nth member.
/// No encoding is inherited by its children.
pub fn list_chain_with_names(
    path: &Path,
    chain: &[String],
    parent_names: &[String],
    password: Option<&str>,
    c: &Control,
) -> Result<Archive> {
    if parent_names.len() > chain.len() {
        return Err(Error::option("zip.invalid_encoding"));
    }
    if chain.len() >= MAX_LAYERS {
        return Err(Error::msg(Code::Limit, "nested.depth"));
    }
    let mut archive = list(path, password, c)?;
    for (index, member) in chain.iter().enumerate() {
        let mut parent = Arc::new(archive);
        if let Some(name) = parent_names.get(index) {
            parent = parent.zip_names(&name.to_ascii_lowercase(), c)?;
        }
        archive = parent.enter(member, password, c)?;
    }
    Ok(archive)
}
