//! RAR5 REV v1. The header binds a recovery ordinal to an ordered table
//! of *all* data-volume lengths and CRCs. A filename is never proof of membership.
use super::*;
pub(crate) mod legacy;
use serde::Serialize;

const LIMIT: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Expected {
    pub bytes: u64,
    pub crc: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Table {
    data: Vec<Expected>,
    recovery: usize,
}

struct HeaderV1 {
    table: Table,
    index: usize,
    offset: u64,
    crc: u32,
}
fn invalid() -> Error {
    Error::msg(Code::Corrupt, "recovery.invalid")
}
fn ambiguous() -> Error {
    Error::msg(Code::Ambiguous, "recovery.wrong_group")
}

fn read_header(file: &mut fs::File) -> Result<HeaderV1> {
    let mut prefix = [0u8; 16];
    file.read_exact(&mut prefix).map_err(|_| invalid())?;
    if &prefix[..8] != b"Rar!\x1aRev" {
        return Err(Error::msg(Code::Unsupported, "repair.signature"));
    }
    let size = u32::from_le_bytes(prefix[12..].try_into().unwrap()) as usize;
    if !(11..=11 + 12 * LIMIT).contains(&size) {
        return Err(invalid());
    }
    let mut header = vec![0; size];
    file.read_exact(&mut header).map_err(|_| invalid())?;
    let mut crc = crc32fast::Hasher::new();
    crc.update(&prefix[12..]);
    crc.update(&header);
    if crc.finalize().to_le_bytes() != prefix[8..12] || header[0] != 1 {
        return Err(invalid());
    }
    let number = |i: usize| u16::from_le_bytes([header[i], header[i + 1]]) as usize;
    let (data, recovery, ordinal) = (number(1), number(3), number(5));
    if !(2..=LIMIT).contains(&data)
        || !(1..=LIMIT).contains(&recovery)
        || size != 11 + data * 12
        || !(data..data + recovery).contains(&ordinal)
    {
        return Err(invalid());
    }
    let mut entries = Vec::with_capacity(data);
    for entry in header[11..].as_chunks::<12>().0 {
        let bytes = u64::from_le_bytes(entry[..8].try_into().unwrap());
        if !(16..=i64::MAX as u64).contains(&bytes) {
            return Err(invalid());
        }
        entries.push(Expected {
            bytes,
            crc: u32::from_le_bytes(entry[8..].try_into().unwrap()),
        });
    }
    Ok(HeaderV1 {
        table: Table {
            data: entries,
            recovery,
        },
        index: ordinal - data,
        offset: (16 + size) as u64,
        crc: u32::from_le_bytes(header[7..11].try_into().unwrap()),
    })
}

pub(crate) fn checksum(reader: &mut impl Read, len: u64, c: &Control) -> Result<u32> {
    let mut crc = crc32fast::Hasher::new();
    let mut remaining = len;
    let mut buffer = vec![0u8; 256 * 1024];
    while remaining != 0 {
        c.check()?;
        let want = remaining.min(buffer.len() as u64) as usize;
        reader.read_exact(&mut buffer[..want])?;
        crc.update(&buffer[..want]);
        remaining -= want as u64;
        c.update(|p| p.done = p.done.saturating_add(want as u64))?;
    }
    Ok(crc.finalize())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Part {
    pub path: PathBuf,
    pub before: Stamp,
    pub index: usize,
    pub rev: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct RecoveryPlan {
    pub format: Format,
    #[serde(skip)]
    pub(crate) legacy: Option<legacy::Legacy>,
    pub output: PathBuf,
    pub output_exists: bool,
    pub data_count: usize,
    pub valid_data: usize,
    pub missing: Vec<String>,
    pub damaged: Vec<String>,
    pub usable: Vec<String>,
    pub unusable: Vec<String>,
    pub required_bytes: u64,
    #[serde(skip)]
    pub(crate) expected: Vec<Expected>,
    #[serde(skip)]
    pub(crate) names: Vec<String>,
    #[serde(skip)]
    pub(crate) input: Vec<Part>,
    #[serde(skip)]
    snapshot: Vec<Part>,
    #[serde(skip)]
    stem: String,
    #[serde(skip)]
    source: PathBuf,
    #[serde(skip)]
    parent_id: u128,
}
impl RecoveryPlan {
    pub fn needed(&self) -> usize {
        self.missing.len() + self.damaged.len()
    }
    pub fn single(&self) -> bool {
        self.missing.len() == 1 && self.damaged.is_empty()
    }
    pub fn check(&self) -> Result<()> {
        let count = self.needed();
        if count == 0 {
            return Err(Error::msg(Code::InvalidOption, "recovery.no_gap"));
        }
        if self.usable.len() < count {
            return Err(Error::localized(
                Code::MissingVolume,
                "recovery.short",
                [
                    ("need", count.to_string()),
                    ("available", self.usable.len().to_string()),
                ],
            ));
        }
        if self.valid_data == 0 {
            return Err(Error::msg(Code::Ambiguous, "recovery.unsafe"));
        }
        Ok(())
    }
    pub(crate) fn current(&self, source: &Path, c: &Control) -> Result<()> {
        let parent = source.parent().ok_or_else(invalid)?;
        let _guard = DirGuard::take(parent, false)?;
        if stamp(parent)?.id != self.parent_id
            || source != self.source
            || members(
                source,
                &self.stem,
                self.legacy.as_ref().is_some_and(|v| v.old_names),
                c,
            )? != self.snapshot
        {
            return Err(Error::msg(Code::Changed, "recovery.identity").at(source));
        }
        Ok(())
    }
    pub(crate) fn staged_name(&self, index: usize, rev: bool) -> String {
        if self.legacy.as_ref().is_some_and(|v| v.old_names) {
            return if rev {
                format!("taba{}.rev", index + 1)
            } else {
                format!("taba.{}", legacy::extension(index))
            };
        }
        let width = self.data_count.to_string().len();
        format!(
            "taba.part{:0width$}.{}",
            index + 1,
            if rev { "rev" } else { "rar" }
        )
    }
}

fn parse_part(name: &str) -> Option<(Candidate<'_>, bool)> {
    let (base, ext) = name.rsplit_once('.')?;
    let rev = ext.eq_ignore_ascii_case("rev");
    if !rev && !ext.eq_ignore_ascii_case("rar") {
        return None;
    }
    let (stem, part) = base.rsplit_once('.')?;
    if !part.get(..4)?.eq_ignore_ascii_case("part") {
        return None;
    }
    let digits = part.get(4..)?;
    if stem.is_empty() || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let index = digits.parse::<u32>().ok()?.checked_sub(1)?;
    Some((
        Candidate {
            stem,
            width: digits.len(),
            index,
        },
        rev,
    ))
}
fn filename(p: &Path) -> Result<&str> {
    p.file_name().and_then(|s| s.to_str()).ok_or_else(invalid)
}

fn members(source: &Path, stem: &str, old_names: bool, c: &Control) -> Result<Vec<Part>> {
    let mut found = BTreeMap::new();
    for item in fs::read_dir(source.parent().ok_or_else(invalid)?)? {
        c.check()?;
        let path = item?.path();
        let Some((part, rev)) = path.file_name().and_then(|n| n.to_str()).and_then(|n| {
            if old_names {
                legacy::parse_member(n, stem)
            } else {
                parse_part(n)
            }
        }) else {
            continue;
        };
        if !part.stem.eq_ignore_ascii_case(stem) {
            continue;
        }
        if part.index >= LIMIT as u32 || part.width > 8 {
            return Err(Error::msg(Code::Limit, "group.limit").at(&path));
        }
        let index = part.index as usize;
        let (metadata, before) = stamped_metadata(&path)?;
        if !metadata.is_file() || reparse(&metadata) {
            return Err(Error::msg(Code::UnsafePath, "group.regular").at(path));
        }
        if old_names && rev && before.size >= 7 {
            let mut file = open_snapshot(&path, &before)?;
            use std::io::{Seek, SeekFrom};
            file.seek(SeekFrom::End(-5))?;
            let mut ordinal = [0];
            file.read_exact(&mut ordinal)?;
            // A neighboring archive whose stem ends in digits can match the
            // prefix. Its ordinal still has to match the entire suffix.
            if ordinal[0] as usize != index && path != source {
                continue;
            }
        }
        if found
            .insert(
                (rev, index),
                Part {
                    path: path.clone(),
                    before,
                    index,
                    rev,
                },
            )
            .is_some()
        {
            return Err(ambiguous().at(&path));
        }
    }
    Ok(found.into_values().collect())
}

fn inspect_rev(part: &Part, c: &Control) -> Result<(Table, bool)> {
    let mut file = open_snapshot(&part.path, &part.before)?;
    let header = read_header(&mut file)?;
    if header.index != part.index {
        return Err(ambiguous().at(&part.path));
    }
    let largest = header.table.data.iter().map(|v| v.bytes).max().unwrap();
    let bytes = part.before.size.saturating_sub(header.offset);
    let valid =
        (largest..=largest + 1).contains(&bytes) && checksum(&mut file, bytes, c)? == header.crc;
    Ok((header.table, valid))
}

/// Return None only if the input is a normal, non-volume RAR. Re-evaluate
/// the ordered group on both sides of every potentially long operation.
pub fn recovery_plan(path: &Path, c: &Control) -> Result<Option<RecoveryPlan>> {
    c.check()?;
    let source = normal(path)?;
    Stage::reject_source(&source)?;
    let parent = source.parent().ok_or_else(invalid)?;
    let _guard = DirGuard::take(parent, false)?;
    let parent_id = stamp(parent)?.id;
    let name = filename(&source)?;
    let kind = inspect(&source)?;
    let is_rev = source
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("rev"));
    if !is_rev && kind == Header::Single {
        return Ok(None);
    }
    let (stem, old_names) = if let Some((parsed, _)) = parse_part(name) {
        (parsed.stem.to_owned(), false)
    } else if is_rev {
        (legacy::stem(&source)?.to_owned(), true)
    } else if let Some(parsed) = parse(name)
        && (matches!(kind, Header::Volume(_)) || parsed.index != 0)
    {
        (parsed.stem.to_owned(), true)
    } else {
        return Ok(None);
    };
    let snapshot = members(&source, &stem, old_names, c)?;
    if !snapshot.iter().any(|item| item.path == source) {
        return Err(Error::msg(Code::Changed, "recovery.identity").at(&source));
    }
    let total = snapshot.iter().try_fold(0u64, |n, part| {
        n.checked_add(part.before.size).ok_or_else(invalid)
    })?;
    c.begin("recovery.scan", Some(total))?;
    let mut modern = false;
    for item in snapshot
        .iter()
        .filter(|item| item.rev && item.before.size >= 8)
    {
        c.check()?;
        let mut magic = [0; 8];
        open_snapshot(&item.path, &item.before)?.read_exact(&mut magic)?;
        if &magic == b"Rar!\x1aRev" {
            modern = true;
            break;
        }
    }
    if !modern {
        return legacy::plan(source, stem, old_names, snapshot, parent_id, c).map(Some);
    }
    if old_names {
        return Err(ambiguous());
    }
    let mut table = None;
    let mut usable = Vec::new();
    let mut unusable = Vec::new();
    let mut input = Vec::new();
    let mut required_bytes = 0u64;
    for part in snapshot.iter().filter(|part| part.rev) {
        c.check()?;
        let name = filename(&part.path)?.to_owned();
        let (info, valid) = match inspect_rev(part, c) {
            Ok(value) => value,
            Err(e) if matches!(e.code, Code::Corrupt | Code::Unsupported) => {
                unusable.push(name);
                continue;
            }
            Err(e) => return Err(e),
        };
        if table.get_or_insert_with(|| info.clone()) != &info {
            return Err(ambiguous().at(&part.path));
        }
        if !valid {
            unusable.push(name);
            continue;
        }
        usable.push(name);
        required_bytes = required_bytes
            .checked_add(part.before.size)
            .ok_or_else(invalid)?;
        input.push(part.clone());
    }
    let expected = table
        .ok_or_else(|| {
            if unusable.is_empty() {
                Error::msg(Code::MissingVolume, "recovery.no_material")
            } else {
                invalid()
            }
        })?
        .data;
    let data_count = expected.len();
    let template = &snapshot.first().ok_or_else(invalid)?.path;
    let sample = filename(template)?;
    let (pattern, is_rev) = parse_part(sample).ok_or_else(invalid)?;
    let prefix = &sample[..pattern.stem.len() + 5];
    let ext = if is_rev {
        "rar"
    } else {
        &sample[sample.len() - 3..]
    };
    let width = pattern.width;
    let mut names = Vec::with_capacity(data_count);
    let mut data = BTreeMap::new();
    for part in snapshot.iter().filter(|part| !part.rev) {
        let name = filename(&part.path)?;
        let (item, _) = parse_part(name).ok_or_else(invalid)?;
        if part.index >= data_count || item.width != width.max((part.index + 1).to_string().len()) {
            return Err(ambiguous().at(&part.path));
        }
        data.insert(part.index, part);
    }
    let mut missing = Vec::new();
    let mut damaged = Vec::new();
    for (index, entry) in expected.iter().enumerate() {
        c.check()?;
        required_bytes = required_bytes
            .checked_add(entry.bytes)
            .ok_or_else(invalid)?;
        let Some(part) = data.get(&index).copied() else {
            let name = format!("{prefix}{:0width$}.{ext}", index + 1);
            validate_component(&name)?;
            missing.push(name.clone());
            names.push(name);
            continue;
        };
        let name = filename(&part.path)?.to_owned();
        validate_component(&name)?;
        names.push(name.clone());
        let kind = inspect(&part.path)?;
        match kind {
            Header::Encrypted => {
                return Err(Error::msg(Code::Unsupported, "recovery.readonly").at(&part.path));
            }
            Header::Volume(Some(n)) if n as usize == index => {}
            Header::Unknown => {}
            _ => return Err(ambiguous().at(&part.path)),
        }
        if part.before.size != entry.bytes
            || checksum(
                &mut open_snapshot(&part.path, &part.before)?,
                entry.bytes,
                c,
            )? != entry.crc
        {
            damaged.push(name);
        } else if kind == Header::Unknown {
            return Err(ambiguous().at(&part.path));
        } else {
            input.push(part.clone());
        }
    }
    let output = source.with_file_name(if missing.len() == 1 && damaged.is_empty() {
        missing[0].clone()
    } else {
        format!("{stem}.recovered")
    });
    let plan = RecoveryPlan {
        parent_id,
        format: Format::Rar5,
        legacy: None,
        output_exists: existing(&output)?.is_some(),
        output,
        data_count,
        valid_data: data_count - missing.len() - damaged.len(),
        missing,
        damaged,
        usable,
        unusable,
        required_bytes,
        expected,
        names,
        input,
        snapshot,
        stem,
        source,
    };
    plan.current(&plan.source, c)?;
    Ok(Some(plan))
}
