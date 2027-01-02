use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub(super) struct Manage {
    pub(super) names: Vec<Option<String>>,
    pub(super) paths: Vec<String>,
    pub(super) renamed: Vec<(String, String)>,
}

#[derive(Debug)]
pub struct ArchiveChange {
    plan: UpdatePlan,
}

impl ArchiveChange {
    /// Rename or move a file, explicit directory, or implicit directory subtree.
    /// `from` and `to` are complete paths relative to the archive root.
    pub fn rename(a: &Archive, from: &str, to: &str, c: &Control) -> Result<Self> {
        c.begin("stage.prepare", None)?;
        a.writable(c)?;
        let from = relative(from)?;
        let to = relative(to)?;
        IndexBudget::path_depth(&from)?;
        IndexBudget::path_depth(&to)?;
        if from == to {
            return Err(Error::option("modify.same").at(&to));
        }
        let from_key = key(&from);
        let to_key = key(&to);
        if to_key
            .strip_prefix(&from_key)
            .is_some_and(|tail| tail.starts_with('/'))
        {
            return Err(Error::option("modify.descendant").at(&to));
        }

        let mut affected = vec![false; a.entries.len()];
        for (i, entry) in a.entries.iter().enumerate() {
            c.check()?;
            if entry.path == from
                || entry
                    .path
                    .strip_prefix(&from)
                    .is_some_and(|tail| tail.starts_with('/'))
            {
                affected[i] = true;
            }
        }
        if !affected.iter().any(|value| *value) {
            return Err(Error::msg(Code::MissingEntry, "extract.relative").at(from));
        }

        let mut unchanged = HashMap::new();
        for (entry, changed) in a.entries.iter().zip(&affected) {
            if !changed {
                unchanged.insert(key(&entry.path), entry.dir());
            }
        }
        if unchanged.contains_key(&to_key) {
            return Err(Error::conflict(&to));
        }
        let target_prefix = format!("{to_key}/");
        if unchanged
            .iter()
            .any(|(path, _)| path.starts_with(&target_prefix))
        {
            return Err(Error::conflict(&to));
        }
        let mut ancestor = parent_entry(&to_key);
        while !ancestor.is_empty() {
            if unchanged.get(ancestor).is_some_and(|dir| !dir) {
                return Err(Error::conflict(&to));
            }
            ancestor = parent_entry(ancestor);
        }

        let mut names = Vec::with_capacity(a.entries.len());
        let mut paths = Vec::new();
        let mut renamed = Vec::new();
        let mut probe = a.clone();
        for (i, entry) in a.entries.iter().enumerate() {
            c.check()?;
            if affected[i] {
                let new_path = format!("{to}{}", &entry.path[from.len()..]);
                IndexBudget::path_depth(&new_path)?;
                names.push(Some(new_path.clone()));
                paths.push(new_path.clone());
                renamed.push((entry.path.clone(), new_path.clone()));
                probe.entries[i].set_decoded_path(new_path);
            } else {
                names.push(Some(entry.path.clone()));
            }
        }
        if let Err(error) = extract::check_index(&probe, Some(c)) {
            if error.code == Code::Ambiguous {
                return Err(Error::conflict(&to));
            }
            return Err(error);
        }
        zip::validate_names(a, &paths, c)?;
        let plan = UpdatePlan::new_manage(
            a,
            Manage {
                names,
                paths,
                renamed,
            },
            c,
        )?;
        Ok(Self { plan })
    }

    /// Remove the explicitly selected entries and every descendant they cover.
    /// Removing the final member is refused, matching the archive delete path.
    pub fn remove(a: &Archive, selection: &Selection, c: &Control) -> Result<Self> {
        c.begin("stage.delete", None)?;
        a.writable(c)?;
        if selection.entries.is_empty() {
            return Err(Error::option("modify.selection"));
        }
        let mut removed = HashSet::new();
        let mut paths = Vec::new();
        extract::visit_selection(a, selection, Some(c), |index, _| {
            if removed.insert(index) {
                paths.push(a.entries[index as usize].path.clone());
            }
        })?;
        if removed.is_empty() {
            return Err(Error::option("modify.selection"));
        }
        if removed.len() >= a.entries.len() {
            return Err(Error::option("modify.empty"));
        }
        let names = a
            .entries
            .iter()
            .enumerate()
            .map(|(i, entry)| (!removed.contains(&(i as u32))).then(|| entry.path.clone()))
            .collect();
        let plan = UpdatePlan::new_manage(
            a,
            Manage {
                names,
                paths,
                renamed: Vec::new(),
            },
            c,
        )?;
        Ok(Self { plan })
    }

    /// Publish the verified archive change through the shared layered commit.
    pub fn commit(&self, a: &Archive, c: &Control) -> Result<Report> {
        self.commit_checked(a, c, || Ok(()))
    }

    pub(crate) fn commit_checked(
        &self,
        a: &Archive,
        c: &Control,
        check: impl Fn() -> Result<()>,
    ) -> Result<Report> {
        self.plan.commit_checked(a, false, c, check, |_, _| {})
    }

    /// Rename: destination paths of all affected explicit members. Remove:
    /// removed paths. Both follow the archive member order.
    pub fn paths(&self) -> &[String] {
        &self
            .plan
            .manage
            .as_ref()
            .expect("ArchiveChange always holds a managed UpdatePlan")
            .paths
    }

    /// SHA-256 of the outermost source archive when this plan was created.
    pub fn source_digest(&self) -> [u8; 32] {
        self.plan.source_digest()
    }
}
