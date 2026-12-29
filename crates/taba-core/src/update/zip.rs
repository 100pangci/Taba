//! Ordinary single-disk ZIP. The SDK encodes only incoming streams. Copy
//! complete unmodified local records verbatim and rebase their central offsets.
//! For edited files keep the old name bytes, comments, times and attributes.
//! Never infer boundaries by scanning compressed data for signatures.
use super::*;
use std::io::{Read, Seek, SeekFrom, Write};

fn unsupported() -> Error {
    Error::msg(Code::ReadOnly, "update.zip")
}
fn u16_at(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes([b[p], b[p + 1]])
}
fn u32_at(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap())
}
fn offset(n: u64) -> Result<[u8; 4]> {
    u32::try_from(n)
        .ok()
        .filter(|n| *n != u32::MAX)
        .map(u32::to_le_bytes)
        .ok_or_else(unsupported)
}
fn read_at(f: &mut File, start: u64, len: usize) -> Result<Vec<u8>> {
    f.seek(SeekFrom::Start(start))?;
    let mut data = vec![0; len];
    f.read_exact(&mut data)?;
    Ok(data)
}

struct Record {
    central: Vec<u8>,
    local: Vec<u8>,
    start: u64,
    end: u64,
}
struct Directory {
    records: Vec<Record>,
    trailer: Vec<u8>,
}
fn extras(mut b: &[u8]) -> Result<()> {
    while !b.is_empty() {
        // NTFS, Unix times, UID/GID, Unicode comment/name.
        if b.len() < 4
            || !matches!(
                u16_at(b, 0),
                0xa | 0x5455 | 0x5855 | 0x7855 | 0x7875 | 0x6375 | 0x7075
            )
        {
            return Err(unsupported());
        }
        b = b
            .get(4 + usize::from(u16_at(b, 2))..)
            .ok_or_else(unsupported)?;
    }
    Ok(())
}

impl Directory {
    fn read(f: &mut File, a: &Archive, c: &Control) -> Result<Self> {
        let size = f.metadata()?.len();
        offset(size)?;
        if size < 22 {
            return Err(unsupported());
        }
        let tail = size.saturating_sub(65535 + 22);
        let buf = read_at(f, tail, (size - tail) as usize)?;
        let mut candidates = (0..=buf.len() - 22).filter(|&i| {
            &buf[i..i + 4] == b"PK\x05\x06"
                && i + 22 + usize::from(u16_at(&buf, i + 20)) == buf.len()
        });
        let eocd = candidates.next().ok_or_else(unsupported)?;
        let trailer = buf[eocd..].to_vec();
        let start = u64::from(u32_at(&trailer, 16));
        let len = u64::from(u32_at(&trailer, 12));
        let count = u16_at(&trailer, 10);
        if candidates.next().is_some()
            || u32_at(&trailer, 4) != 0
            || count == u16::MAX
            || count != u16_at(&trailer, 8)
            || usize::from(count) != a.entries.len()
            || start + len != tail + eocd as u64
            || len > 64 * 1024 * 1024
        {
            return Err(unsupported());
        }
        let mut records = Vec::with_capacity(a.entries.len());
        let mut pos = start;
        let mut budget = 128 * 1024 * 1024usize;
        for e in &a.entries {
            c.check()?;
            let fixed = read_at(f, pos, 46)?;
            let flags = u16_at(&fixed, 8);
            let name = usize::from(u16_at(&fixed, 28));
            let extra = usize::from(u16_at(&fixed, 30));
            let length = 46 + name + extra + usize::from(u16_at(&fixed, 32));
            let packed = u32_at(&fixed, 20);
            let unpacked = u32_at(&fixed, 24);
            if &fixed[..4] != b"PK\x01\x02"
                || flags & !0x80e != 0
                || name == 0
                || u16_at(&fixed, 34) != 0
                || packed == u32::MAX
                || unpacked == u32::MAX
                || e.index as usize != records.len()
                || u64::from(unpacked) != e.size.unwrap_or_default()
                || e.packed_size.is_some_and(|n| n != u64::from(packed))
                || e.crc
                    .as_ref()
                    .is_some_and(|s| *s != format!("{:08X}", u32_at(&fixed, 16)))
            {
                return Err(unsupported());
            }
            let central = read_at(f, pos, length)?;
            pos += length as u64;
            extras(&central[46 + name..46 + name + extra])?;
            let local_start = u64::from(u32_at(&central, 42));
            let head = read_at(f, local_start, 30)?;
            let local_size = 30 + name + usize::from(u16_at(&head, 28));
            budget = budget
                .checked_sub(length + local_size)
                .ok_or_else(unsupported)?;
            if &head[..4] != b"PK\x03\x04"
                || usize::from(u16_at(&head, 26)) != name
                || head[6..10] != central[8..12]
                || (flags & 8 == 0 && head[14..26] != central[16..28])
            {
                return Err(unsupported());
            }
            let local = read_at(f, local_start, local_size)?;
            if local[30..30 + name] != central[46..46 + name] {
                return Err(unsupported());
            }
            extras(&local[30 + name..])?;
            let mut end = local_start + local_size as u64 + u64::from(packed);
            if flags & 8 != 0 {
                let descriptor = read_at(f, end, 16)?;
                let skip = if descriptor.starts_with(b"PK\x07\x08") {
                    4
                } else {
                    0
                };
                if descriptor[skip..skip + 12] != central[16..28] {
                    return Err(unsupported());
                }
                end += (skip + 12) as u64;
            }
            records.push(Record {
                central,
                local,
                start: local_start,
                end,
            });
        }
        // Reject hidden prefixes, overlaps, signatures (including an APK
        // signing block), gaps, trailing records and unsupported ZIP64.
        let mut spans = records.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>();
        spans.sort_unstable();
        let mut end = 0;
        for (begin, next) in spans {
            if begin != end {
                return Err(unsupported());
            }
            end = next;
        }
        if end != start || pos != start + len {
            return Err(unsupported());
        }
        Ok(Self { records, trailer })
    }
}
pub(super) fn check(a: &Archive, c: &Control) -> Result<()> {
    let (parts, stamps) = a.sdk_parts();
    Directory::read(&mut open_snapshot(&parts[0], &stamps[0])?, a, c).map(drop)
}

fn copy(
    input: &mut File,
    out: &mut File,
    start: u64,
    end: u64,
    c: &Control,
    buf: &mut [u8],
) -> Result<()> {
    input.seek(SeekFrom::Start(start))?;
    let mut left = end.checked_sub(start).ok_or_else(unsupported)?;
    while left > 0 {
        c.check()?;
        let n = left.min(buf.len() as u64) as usize;
        input.read_exact(&mut buf[..n])?;
        out.write_all(&buf[..n])?;
        left -= n as u64;
        c.update(|p| p.bytes += n as u64)?;
    }
    Ok(())
}

fn merge(old: &mut Record, new: &Record) {
    // The compression options and descriptor follow the new stream. The
    // original UTF-8 bit (including an original legacy code page) stays put.
    let flags = (u16_at(&old.central, 8) & 0x800) | (u16_at(&new.central, 8) & 0x0e);
    for (dest, src, p) in [
        (&mut old.local, &new.local, 4),
        (&mut old.central, &new.central, 6),
    ] {
        dest[p..p + 2].copy_from_slice(&src[p..p + 2]);
        dest[p + 2..p + 4].copy_from_slice(&flags.to_le_bytes());
        dest[p + 4..p + 6].copy_from_slice(&src[p + 4..p + 6]);
        dest[p + 10..p + 22].copy_from_slice(&src[p + 10..p + 22]);
    }
}

pub(super) fn build(
    tmp: &Stage,
    original: &Archive,
    changes: &[Change],
    out: &Path,
    c: &Control,
) -> Result<()> {
    let mut old = open_snapshot(&original.path, &original.stamps[0])?;
    let mut dir = Directory::read(&mut old, original, c)?;
    let name = out.with_extension("delta.zip");
    let files = changes.iter().map(|it| it.file.clone()).collect::<Vec<_>>();
    Run {
        mode: Mode::Create,
        format: Format::Zip,
        items: &files,
        parts: &[],
        stamps: &[],
        test_entries: &[],
        password: None,
        output: Some(&name),
        stage: Some(tmp),
        settings: Some(&CreateOptions::default()),
    }
    .execute(c)?;
    tmp.seal(&name)?;
    let delta = list(&name, None, c)?;
    let mut encoded = tmp.open_owned(&name, false)?;
    let appended = Directory::read(&mut encoded, &delta, c)?;
    let by_path = delta
        .entries
        .iter()
        .zip(&appended.records)
        .map(|(entry, record)| (entry.path.as_str(), record))
        .collect::<HashMap<_, _>>();
    if by_path.len() != changes.len() {
        return Err(unsupported());
    }
    let by_index = changes
        .iter()
        .filter_map(|ch| ch.index.map(|i| (i, ch.file.path.as_str())))
        .collect::<HashMap<_, _>>();
    let mut candidate = tmp.create(out)?;
    let mut buf = vec![0; 256 * 1024];
    for (i, record) in dir.records.iter_mut().enumerate() {
        c.check()?;
        let at = offset(candidate.stream_position()?)?;
        if let Some(name) = by_index.get(&(i as u32)) {
            let new = by_path.get(name).ok_or_else(unsupported)?;
            merge(record, new);
            candidate.write_all(&record.local)?;
            copy(
                &mut encoded,
                &mut candidate,
                new.start + new.local.len() as u64,
                new.end,
                c,
                &mut buf,
            )?;
        } else {
            copy(
                &mut old,
                &mut candidate,
                record.start,
                record.end,
                c,
                &mut buf,
            )?;
        }
        record.central[42..46].copy_from_slice(&at);
    }
    for change in changes.iter().filter(|ch| ch.index.is_none()) {
        let record = by_path
            .get(change.file.path.as_str())
            .ok_or_else(unsupported)?;
        let mut central = record.central.clone();
        central[42..46].copy_from_slice(&offset(candidate.stream_position()?)?);
        copy(
            &mut encoded,
            &mut candidate,
            record.start,
            record.end,
            c,
            &mut buf,
        )?;
        dir.records.push(Record {
            central,
            local: Vec::new(),
            start: 0,
            end: 0,
        });
    }
    let count = u16::try_from(dir.records.len())
        .ok()
        .filter(|&n| n != u16::MAX)
        .ok_or_else(unsupported)?;
    let start = candidate.stream_position()?;
    for record in dir.records {
        c.check()?;
        candidate.write_all(&record.central)?;
    }
    dir.trailer[8..10].copy_from_slice(&count.to_le_bytes());
    dir.trailer[10..12].copy_from_slice(&count.to_le_bytes());
    dir.trailer[12..16].copy_from_slice(&offset(candidate.stream_position()? - start)?);
    dir.trailer[16..20].copy_from_slice(&offset(start)?);
    candidate.write_all(&dir.trailer)?;
    offset(candidate.stream_position()?)?;
    candidate.sync_all()?;
    Ok(())
}
