//! The private ledger stores fingerprints, never arbitrary writes to replay.
//! Every live value is compared again by its platform adapter at replacement.
use super::*;
use crate::{Stamp, existing, open_snapshot, queue::journal, save_sidecar, sha256_hex, stamp};
use std::io::Read;

const LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Mark {
    kind: u32,
    digest: String,
}
impl From<&Entry> for Mark {
    fn from(entry: &Entry) -> Self {
        Self {
            kind: entry.kind,
            digest: sha256_hex(&entry.data),
        }
    }
}

#[derive(Clone, Default, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Registration {
    pub exe: Option<PathBuf>,
    pub selection: Selection,
    pub marks: BTreeMap<String, Mark>,
    pub created: BTreeSet<String>,
    pub legacy: bool,
}
impl Registration {
    pub fn new(
        exe: &Path,
        selection: Selection,
        entries: &Entries,
        created: BTreeSet<String>,
    ) -> Self {
        Self {
            exe: (!entries.is_empty()).then(|| exe.into()),
            selection,
            marks: fingerprints(entries),
            created,
            legacy: false,
        }
    }
    fn validate(&self) -> Result<()> {
        self.selection.validate().map_err(|_| damaged())?;
        if self.exe.as_ref().is_some_and(|path| !path.is_absolute())
            || self.marks.len() > 4096
            || self.created.len() > 4096
            || self.marks.values().any(|mark| {
                mark.digest.len() != 64 || !mark.digest.bytes().all(|b| b.is_ascii_hexdigit())
            })
        {
            return Err(damaged());
        }
        Ok(())
    }
}

pub(super) fn fingerprints(entries: &Entries) -> BTreeMap<String, Mark> {
    entries
        .iter()
        .map(|(id, value)| (id.clone(), Mark::from(value)))
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ledger {
    version: u32,
    context: String,
    pub owned: Registration,
    pub pending: Option<Registration>,
    #[cfg(target_os = "linux")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratch: Option<String>,
}
impl Ledger {
    pub fn new(platform: &Platform, owned: Registration) -> Self {
        Self {
            version: 2,
            context: platform.context(),
            owned,
            pending: None,
            #[cfg(target_os = "linux")]
            scratch: None,
        }
    }
    pub fn target(&self) -> &Registration {
        self.pending.as_ref().unwrap_or(&self.owned)
    }
    pub fn tracked(&self) -> impl Iterator<Item = &Registration> {
        std::iter::once(&self.owned).chain(&self.pending)
    }
    pub fn removal_scope(&self) -> Selection {
        let mut scope = self.owned.selection.clone();
        if let Some(next) = &self.pending {
            scope
                .extensions
                .extend(next.selection.extensions.iter().cloned());
            scope.actions.extend(next.selection.actions.iter().copied());
        }
        scope
    }
    pub fn parents(&self) -> BTreeSet<String> {
        self.tracked()
            .flat_map(|r| r.created.iter().cloned())
            .collect()
    }
}

fn damaged() -> Error {
    Error::msg(Code::Corrupt, "integration.damaged")
}

pub(super) struct Record {
    path: PathBuf,
    version: Option<Stamp>,
    ledger: Ledger,
}

impl Record {
    pub fn read(platform: &Platform, root: &Path, exe: &Path) -> Result<Self> {
        let path = root.join("integration.json");
        let (version, ledger) = if existing(&path)?.is_some() {
            let before = stamp(&path)?;
            let bytes = load(&path, &before, journal::open_private(&path, false)?)?;
            let data: Ledger = serde_json::from_slice(&bytes).map_err(|_| damaged().at(&path))?;
            if data.version != 2 || data.context != platform.context() {
                return Err(damaged().at(&path));
            }
            for registration in data.tracked() {
                registration.validate()?;
            }
            (Some(before), data)
        } else {
            let owned = legacy(platform, exe)?.unwrap_or_default();
            (None, Ledger::new(platform, owned))
        };
        Ok(Self {
            path,
            version,
            ledger,
        })
    }

    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    pub fn save(&mut self, ledger: Ledger) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(&ledger).map_err(|_| damaged())?;
        if bytes.len() as u64 > LIMIT {
            return Err(Error::msg(Code::Limit, "integration.damaged"));
        }
        save_sidecar(&self.path, self.version.as_ref(), &bytes)?;
        let after = stamp(&self.path)?;
        if load(
            &self.path,
            &after,
            journal::open_private(&self.path, false)?,
        )? != bytes
        {
            return Err(Error::msg(Code::Changed, "integration.changed").at(&self.path));
        }
        self.version = Some(after);
        self.ledger = ledger;
        #[cfg(target_os = "linux")]
        fs::File::open(self.path.parent().unwrap())?.sync_all()?;
        Ok(())
    }
}

fn load(path: &Path, before: &Stamp, file: fs::File) -> Result<Vec<u8>> {
    if before.size > LIMIT {
        return Err(damaged().at(path));
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != before.size || stamp(path)? != *before {
        return Err(Error::msg(Code::Changed, "integration.changed").at(path));
    }
    Ok(bytes)
}

// Read scripts/association.py v1 only before the first v2 operation. A
// completed uninstall leaves a private empty record to prevent re-adoption.
fn legacy(platform: &Platform, exe: &Path) -> Result<Option<Registration>> {
    let path = exe.with_file_name("taba.association.json");
    let Some(meta) = existing(&path)? else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Err(damaged().at(path));
    }
    let before = stamp(&path)?;
    let record: serde_json::Value =
        serde_json::from_slice(&load(&path, &before, open_snapshot(&path, &before)?)?)
            .map_err(|_| damaged().at(&path))?;
    let old = Path::new(record["exe"].as_str().ok_or_else(damaged)?);
    if record["version"] != 1
        || record["platform"] != std::env::consts::OS
        || !old.is_absolute()
        || !record["created"].is_string()
        || !record["progid"].is_object()
        || !record["extensions"].is_object()
    {
        return Err(damaged().at(path));
    }
    #[cfg(target_os = "linux")]
    let parents = {
        if record["desktop"]["existed"] != false {
            return Err(damaged().at(path));
        }
        BTreeSet::new()
    };
    #[cfg(windows)]
    let parents = platform.legacy_parents(&record)?;
    let mut expected = platform.legacy(old)?;
    for (id, wanted) in &mut expected {
        let live = platform.read(id)?;
        #[cfg(target_os = "linux")]
        if let Some(entry) = &live
            && matches!(entry.kind, 0o600 | 0o640 | 0o644)
        {
            wanted.kind = entry.kind;
        }
        if live.as_ref() != Some(wanted) {
            return Err(Error::msg(Code::Changed, "integration.legacy_changed").at(path));
        }
    }
    let selection = Selection {
        extensions: [".zip", ".7z", ".rar", ".rar5"].map(String::from).into(),
        actions: BTreeSet::new(),
    };
    let mut owned = Registration::new(old, selection, &expected, parents);
    owned.legacy = true;
    Ok(Some(owned))
}
