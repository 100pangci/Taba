//! Per-user Open With candidates and file-manager actions. The shell never
//! receives permission to change defaults, replace data, or run a script.
use crate::{Code, Control, Error, Language, Result};
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::io;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

mod launch;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::Platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::Platform;
mod record;
mod transaction;
#[cfg(target_os = "linux")]
pub use launch::nautilus_paths;
pub use launch::{Launch, read_paths};
pub use transaction::{Revision, Status, manage, manage_if};

pub const EXTENSIONS: &[&str] = &[
    ".zip", ".7z", ".rar", ".rar5", ".tar", ".gz", ".bz2", ".xz", ".zst", ".tgz", ".tbz2", ".txz",
    ".tzst", ".cab", ".iso", ".wim", ".lzh", ".arj", ".cpio", ".deb", ".rpm",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum Action {
    #[serde(rename = "open")]
    Open,
    #[serde(rename = "extract-here")]
    Here,
    #[serde(rename = "extract-named")]
    Named,
    #[serde(rename = "extract")]
    Extract,
    #[serde(rename = "add")]
    Add,
    #[serde(rename = "quick-add")]
    Quick,
}

impl Action {
    pub const ALL: [Self; 6] = [
        Self::Open,
        Self::Here,
        Self::Named,
        Self::Extract,
        Self::Add,
        Self::Quick,
    ];
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Here => "extract-here",
            Self::Named => "extract-named",
            Self::Extract => "extract",
            Self::Add => "add",
            Self::Quick => "quick-add",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "integration.open",
            Self::Here => "integration.here",
            Self::Named => "integration.named",
            Self::Extract => "integration.extract",
            Self::Add => "integration.add",
            Self::Quick => "integration.quick",
        }
    }
    pub fn from_key(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.key() == value)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub extensions: BTreeSet<String>,
    pub actions: BTreeSet<Action>,
}
impl Selection {
    pub fn all() -> Self {
        Self {
            extensions: EXTENSIONS.iter().map(|s| String::from(*s)).collect(),
            actions: Action::ALL.into(),
        }
    }
    fn validate(&self) -> Result<()> {
        if self
            .extensions
            .iter()
            .any(|ext| !EXTENSIONS.contains(&ext.as_str()))
        {
            return Err(Error::option("integration.selection"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Status,
    Install,
    Repair,
    Uninstall,
}

#[derive(Clone, Debug, Default)]
pub struct Choices {
    pub extensions: Option<BTreeSet<String>>,
    pub actions: Option<BTreeSet<Action>>,
}

impl Choices {
    pub fn parse(extensions: Option<&str>, menus: Option<&str>) -> Result<Self> {
        fn group<T: Ord>(s: &str, parse: impl Fn(&str) -> Option<T>) -> Result<BTreeSet<T>> {
            let mut selected = BTreeSet::new();
            if s != "none" {
                for part in s.split(',') {
                    if parse(part).is_none_or(|value| !selected.insert(value)) {
                        return Err(Error::option("integration.selection"));
                    }
                }
            }
            Ok(selected)
        }
        Ok(Self {
            extensions: extensions
                .map(|s| {
                    group(s, |e| {
                        let lower = e.to_ascii_lowercase();
                        EXTENSIONS.contains(&lower.as_str()).then_some(lower)
                    })
                })
                .transpose()?,
            actions: menus.map(|s| group(s, Action::from_key)).transpose()?,
        })
    }

    fn resolve(self, op: Operation, mut fallback: Selection) -> Result<Selection> {
        if matches!(op, Operation::Status | Operation::Uninstall)
            && (self.extensions.is_some() || self.actions.is_some())
        {
            return Err(Error::option("integration.selection"));
        }
        if op == Operation::Uninstall {
            return Ok(Selection::default());
        }
        if let Some(ext) = self.extensions {
            fallback.extensions = ext;
        }
        if let Some(actions) = self.actions {
            fallback.actions = actions;
        }
        fallback.validate()?;
        if matches!(op, Operation::Install | Operation::Repair) && fallback == Selection::default()
        {
            return Err(Error::option("integration.selection"));
        }
        Ok(fallback)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Entry {
    data: Vec<u8>,
    kind: u32,
}
type Entries = BTreeMap<String, Entry>;
