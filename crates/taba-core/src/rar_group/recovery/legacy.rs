//! RAR3 recovery volumes use a seven-byte trailer rather than a per-file
//! table. Require both the main and end headers, and check the data CRC in
//! each end header. Re-creating the parity before delivery binds the set.
use super::*;
use std::io::{Seek, SeekFrom};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Legacy {
    pub old_names: bool,
    pub count: usize,
    pub size: u64,
}

pub(super) fn extension(index: usize) -> String {
    if index == 0 {
        "rar".into()
    } else {
        let index = index - 1;
        format!("{}{:02}", (b'r' + (index / 100) as u8) as char, index % 100)
    }
}

fn footer(f: &mut fs::File) -> Result<[u8; 7]> {
    let mut tail = [0; 7];
    f.seek(SeekFrom::End(-7)).map_err(|_| invalid())?;
    f.read_exact(&mut tail)?;
    Ok(tail)
}

pub(super) fn stem(path: &Path) -> Result<&str> {
    let id = stamp(path)?;
    let mut f = open_snapshot(path, &id)?;
    let tail = footer(&mut f)?;
    let base = filename(path)?.rsplit_once('.').ok_or_else(invalid)?.0;
    let n = usize::from(tail[2]) + 1;
    base.strip_suffix(&n.to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid)
}

pub(super) fn parse_member<'a>(name: &'a str, stem: &str) -> Option<(Candidate<'a>, bool)> {
    let (base, ext) = name.rsplit_once('.')?;
    if !ext.eq_ignore_ascii_case("rev") {
        return parse(name).filter(|p| p.width == 0).map(|p| (p, false));
    }
    let (prefix, suffix) = base.split_at_checked(stem.len())?;
    if !prefix.eq_ignore_ascii_case(stem)
        || suffix.len() > 3
        || suffix.starts_with('0')
        || !suffix.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let index = suffix.parse::<u32>().ok()?.checked_sub(1)?;
    Some((
        Candidate {
            stem: prefix,
            width: 0,
            index,
        },
        true,
    ))
}

fn read_rev(part: &Part, c: &Control) -> Result<(usize, usize)> {
    let mut file = open_snapshot(&part.path, &part.before)?;
    if part.before.size < 40 {
        return Err(invalid());
    }
    let tail = footer(&mut file)?;
    let count = usize::from(tail[0]) + 1;
    let rev = usize::from(tail[1]) + 1;
    let index = usize::from(tail[2]);
    file.rewind()?;
    if count < 2
        || count + rev > 255
        || index >= rev
        || checksum(&mut file, part.before.size - 4, c)?.to_le_bytes() != tail[3..]
    {
        return Err(invalid());
    }
    if index != part.index {
        return Err(ambiguous());
    }
    Ok((count, rev))
}

fn crc(bytes: &[u8]) -> u16 {
    crc32fast::hash(bytes) as u16
}

pub(crate) fn valid_data(
    path: &Path,
    id: &Stamp,
    index: usize,
    count: usize,
    legacy: &Legacy,
    c: &Control,
) -> Result<bool> {
    if id.size < 40 || id.size > legacy.size {
        return Ok(false);
    }
    let mut f = open_snapshot(path, id)?;
    let mut main = [0; 20];
    f.read_exact(&mut main)?;
    if !main.starts_with(b"Rar!\x1a\x07\0")
        || main[9] != 0x73
        || crc(&main[9..]).to_le_bytes() != main[7..9]
    {
        return Ok(false);
    }
    let flags = u16::from_le_bytes([main[10], main[11]]);
    if flags & 0x80 != 0 {
        return Err(Error::msg(Code::Unsupported, "recovery.readonly"));
    }
    if flags & 1 == 0
        || (flags & 0x10 == 0) != legacy.old_names
        || (flags & 0x100 != 0) != (index == 0)
    {
        return Err(ambiguous().at(path));
    }
    f.seek(SeekFrom::End(-20))?;
    let mut tail = [0; 20];
    f.read_exact(&mut tail)?;
    if tail[2] != 0x7b
        || tail[3] & 0xe != 0xe
        || tail[5..7] != [20, 0]
        || crc(&tail[2..]).to_le_bytes() != tail[..2]
    {
        return Ok(false);
    }
    let ordinal = usize::from(u16::from_le_bytes([tail[11], tail[12]]));
    if ordinal != index || (tail[3] & 1 != 0) != (index + 1 < count) {
        return Err(ambiguous().at(path));
    }
    f.rewind()?;
    Ok(checksum(&mut f, id.size - 20, c)?.to_le_bytes() == tail[7..11])
}

pub(super) fn plan(
    source: PathBuf,
    stem: String,
    old_names: bool,
    snapshot: Vec<Part>,
    parent_id: u128,
    c: &Control,
) -> Result<RecoveryPlan> {
    let mut metadata = None;
    let mut usable = Vec::new();
    let mut unusable = Vec::new();
    let mut input = Vec::new();
    for item in snapshot.iter().filter(|item| item.rev) {
        c.check()?;
        let name = filename(&item.path)?.to_owned();
        match read_rev(item, c) {
            Ok((data, recovery)) => {
                let group = (data, recovery, item.before.size);
                if metadata.get_or_insert(group) != &group {
                    return Err(ambiguous().at(&item.path));
                }
                input.push(item.clone());
                usable.push(name);
            }
            Err(e) if e.code == Code::Corrupt => unusable.push(name),
            Err(e) => return Err(e),
        }
    }
    let (data_count, count, size) = metadata.ok_or_else(|| {
        if unusable.is_empty() {
            Error::msg(Code::MissingVolume, "recovery.no_material")
        } else {
            invalid()
        }
    })?;
    let spec = Legacy {
        old_names,
        count,
        size,
    };
    let mut names = Vec::new();
    let mut missing = Vec::new();
    let mut damaged = Vec::new();
    let mut data = BTreeMap::new();
    for part in snapshot.iter().filter(|item| !item.rev) {
        if part.index >= data_count {
            return Err(ambiguous().at(&part.path));
        }
        data.insert(part.index, part);
    }
    let sample = filename(&snapshot[0].path)?;
    let width = parse_part(sample).map_or(1, |(p, _)| p.width);
    let upper = sample.rsplit_once('.').unwrap().1.starts_with('R');
    for index in 0..data_count {
        c.check()?;
        if let Some(part) = data.get(&index).copied() {
            let name = filename(&part.path)?.to_owned();
            validate_component(&name)?;
            names.push(name.clone());
            if valid_data(&part.path, &part.before, index, data_count, &spec, c)? {
                input.push(part.clone());
            } else {
                damaged.push(name);
            }
        } else {
            let mut suffix = if old_names {
                extension(index)
            } else {
                format!("part{:0width$}.rar", index + 1)
            };
            if upper {
                suffix.make_ascii_uppercase();
            }
            let name = format!("{stem}.{suffix}");
            validate_component(&name)?;
            missing.push(name.clone());
            names.push(name);
        }
    }
    let output = source.with_file_name(if missing.len() == 1 && damaged.is_empty() {
        missing[0].clone()
    } else {
        format!("{stem}.recovered")
    });
    // Keep an independent second set for parity regeneration. Worst case the
    // last volume is full and every original recovery volume is present.
    let required_bytes = size
        .checked_mul(2 * (data_count + count) as u64)
        .ok_or_else(invalid)?;
    let plan = RecoveryPlan {
        output_exists: existing(&output)?.is_some(),
        output,
        data_count,
        valid_data: data_count - missing.len() - damaged.len(),
        missing,
        damaged,
        usable,
        unusable,
        required_bytes,
        expected: Vec::new(),
        names,
        input,
        snapshot,
        stem,
        source,
        legacy: Some(spec),
        parent_id,
        format: Format::Rar,
    };
    plan.current(&plan.source, c)?;
    Ok(plan)
}
