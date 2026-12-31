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

// ZIP alternates between two independent regions on one pinned handle.
// Keep a bounded window per region. Cloning File into two BufReaders
// would share the seek position. Never read past the region being checked.
struct Window {
    start: u64,
    limit: u64,
    ahead: usize,
    bytes: Vec<u8>,
}

impl Window {
    fn new(limit: u64, ahead: usize) -> Self {
        Self {
            start: 0,
            limit,
            ahead,
            bytes: Vec::new(),
        }
    }

    fn get(&mut self, f: &mut File, at: u64, len: usize) -> Result<&[u8]> {
        let left = self.limit.checked_sub(at).ok_or_else(unsupported)?;
        if len as u64 > left {
            return Err(unsupported());
        }
        if at < self.start || at + len as u64 > self.start + self.bytes.len() as u64 {
            let size = len.max(left.min(self.ahead as u64) as usize);
            f.seek(SeekFrom::Start(at))?;
            self.bytes.resize(size, 0);
            f.read_exact(&mut self.bytes)?;
            self.start = at;
        }
        let begin = (at - self.start) as usize;
        Ok(&self.bytes[begin..begin + len])
    }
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
fn extras(mut b: &[u8]) -> Result<bool> {
    let mut unicode_path = false;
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
        unicode_path |= u16_at(b, 0) == 0x7075;
        b = b
            .get(4 + usize::from(u16_at(b, 2))..)
            .ok_or_else(unsupported)?;
    }
    Ok(unicode_path)
}

impl Directory {
    fn read(f: &mut File, a: &Archive, c: &Control) -> Result<Self> {
        Self::parse(f, a, c, true, |_, _| {})
    }

    fn parse(
        f: &mut File,
        a: &Archive,
        c: &Control,
        keep: bool,
        mut legacy: impl FnMut(usize, &[u8]),
    ) -> Result<Self> {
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
        // Avoid speculative reads deep into large compressed members.
        let ahead = if start <= u64::from(count) * 4096 {
            32 * 1024
        } else {
            256
        };
        let mut locals = Window::new(start, ahead);
        let mut directory = Window::new(start + len, 64 * 1024);
        let mut spans = Vec::with_capacity(a.entries.len());
        let mut records = Vec::with_capacity(if keep { a.entries.len() } else { 0 });
        let mut pos = start;
        let mut budget = 128 * 1024 * 1024usize;
        for (index, e) in a.entries.iter().enumerate() {
            c.check()?;
            let fixed = directory.get(f, pos, 46)?;
            let flags = u16_at(fixed, 8);
            let name = usize::from(u16_at(fixed, 28));
            let extra = usize::from(u16_at(fixed, 30));
            let length = 46 + name + extra + usize::from(u16_at(fixed, 32));
            let packed = u32_at(fixed, 20);
            let unpacked = u32_at(fixed, 24);
            if &fixed[..4] != b"PK\x01\x02"
                || flags & !0x80e != 0
                || name == 0
                || u16_at(fixed, 34) != 0
                || packed == u32::MAX
                || unpacked == u32::MAX
                || e.index as usize != index
                || u64::from(unpacked) != e.size.unwrap_or_default()
                || e.packed_size.is_some_and(|n| n != u64::from(packed))
                || e.crc
                    .as_ref()
                    .is_some_and(|s| *s != format!("{:08X}", u32_at(fixed, 16)))
            {
                return Err(unsupported());
            }
            let central = directory.get(f, pos, length)?;
            pos += length as u64;
            let unicode = extras(&central[46 + name..46 + name + extra])?;
            let local_start = u64::from(u32_at(central, 42));
            let head = locals.get(f, local_start, 30)?;
            let local_size = 30 + name + usize::from(u16_at(head, 28));
            budget = budget
                .checked_sub(length + local_size)
                .ok_or_else(unsupported)?;
            if &head[..4] != b"PK\x03\x04"
                || usize::from(u16_at(head, 26)) != name
                || head[6..10] != central[8..12]
                || (flags & 8 == 0 && head[14..26] != central[16..28])
            {
                return Err(unsupported());
            }
            let local = locals.get(f, local_start, local_size)?;
            if local[30..30 + name] != central[46..46 + name] {
                return Err(unsupported());
            }
            let local_unicode = extras(&local[30 + name..])?;
            if flags & 0x800 == 0 && !unicode && !local_unicode {
                legacy(index, &central[46..46 + name]);
            }
            let saved = keep.then(|| local.to_vec());
            let mut end = local_start + local_size as u64 + u64::from(packed);
            if flags & 8 != 0 {
                let descriptor = locals.get(f, end, 12)?;
                let skip = if descriptor.starts_with(b"PK\x07\x08") {
                    4
                } else {
                    0
                };
                if locals.get(f, end, skip + 12)?[skip..] != central[16..28] {
                    return Err(unsupported());
                }
                end += (skip + 12) as u64;
            }
            spans.push((local_start, end));
            if let Some(local) = saved {
                records.push(Record {
                    central: central.to_vec(),
                    local,
                    start: local_start,
                    end,
                });
            }
        }
        // Reject hidden prefixes, overlaps, signatures (including an APK
        // signing block), gaps, trailing records and unsupported ZIP64.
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

// IBM CP437 equivalents of the C1 byte range.
const CP437_C1: [char; 32] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', 'É', 'æ', 'Æ',
    'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ',
];

fn needs_fallback(path: &str) -> bool {
    path.chars()
        .any(|ch| matches!(ch, '\u{80}'..='\u{9f}' | '\u{fffd}') || cfg!(windows) && !ch.is_ascii())
}

// The SDK can widen an unflagged ZIP byte into a C1 control. Never
// reinterpret flagged UTF-8 or names carrying a Unicode path extra. Limit
// this automatic fallback to a single high byte. Multibyte names require
// a separate encoding decision. Keep the SDK spelling in raw_path.
pub(crate) fn recover_names(a: &mut Archive, c: &Control) -> Result<()> {
    if a.parts.len() != 1 || !a.entries.iter().any(|e| needs_fallback(&e.path)) {
        return Ok(());
    }
    let mut file = open_snapshot(&a.parts[0], &a.stamps[0])?;
    let mut changes = Vec::new();
    let parsed = Directory::parse(&mut file, a, c, false, |i, raw| {
        let e = &a.entries[i];
        if !needs_fallback(&e.path) {
            return;
        }
        let raw = if e.dir() {
            raw.strip_suffix(b"/").unwrap_or(raw)
        } else {
            raw
        };
        let mut high = raw.iter().filter(|b| !b.is_ascii());
        let Some(byte @ 0x80..=0x9f) = high.next().copied() else {
            return;
        };
        if high.next().is_some() {
            return;
        }
        let mut decoded = String::with_capacity(raw.len());
        let mut sdk = e.path.chars();
        for &b in raw {
            let Some(ch) = sdk.next() else { return };
            if b == byte && !ch.is_ascii() {
                decoded.push(CP437_C1[usize::from(byte - 128)]);
            } else if ch == char::from(b) || (b == b'\\' && ch == '/') {
                decoded.push(ch);
            } else {
                return;
            }
        }
        if sdk.next().is_none() && relative(&decoded).is_ok() {
            changes.push((i, decoded));
        }
    });
    match parsed {
        Ok(_) => {
            for (i, path) in changes {
                a.entries[i].path = path;
            }
            Ok(())
        }
        Err(e) if e.code == Code::ReadOnly => Ok(()),
        Err(e) => Err(e),
    }
}

pub(super) fn check(a: &Archive, c: &Control) -> Result<()> {
    let (parts, stamps) = a.sdk_parts();
    Directory::parse(
        &mut open_snapshot(&parts[0], &stamps[0])?,
        a,
        c,
        false,
        |_, _| {},
    )
    .map(drop)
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

fn encode_cp437(path: &str) -> Result<Vec<u8>> {
    let mut output = Vec::with_capacity(path.len());
    for ch in path.chars() {
        if ch.is_ascii() {
            output.push(ch as u8);
            continue;
        }
        let Some(index) = CP437_TABLE.chars().position(|candidate| candidate == ch) else {
            return Err(Error::option("zip.invalid_encoding"));
        };
        output.push((index + 128) as u8);
    }
    Ok(output)
}

fn encode_name(path: &str, choice: &str) -> Result<Vec<u8>> {
    if choice == "cp437" {
        return encode_cp437(path);
    }
    let codec = match choice {
        "utf-8" => encoding_rs::UTF_8,
        "gbk" | "cp936" => encoding_rs::GBK,
        "gb18030" => encoding_rs::GB18030,
        "cp932" => encoding_rs::SHIFT_JIS,
        _ => return Err(Error::option("zip.invalid_encoding")),
    };
    let (encoded, used, errors) = codec.encode(path);
    if errors || used != codec || decode_name(&encoded, choice)? != path {
        return Err(Error::option("zip.invalid_encoding"));
    }
    Ok(encoded.into_owned())
}

fn manage_name(a: &Archive, path: &str) -> Result<(Vec<u8>, Option<bool>)> {
    let choice = a.zip_encoding();
    if choice == "auto" {
        return Ok((path.as_bytes().to_vec(), (!path.is_ascii()).then_some(true)));
    }
    Ok((encode_name(path, choice)?, Some(choice == "utf-8")))
}

pub(super) fn validate_names(a: &Archive, paths: &[String], c: &Control) -> Result<()> {
    if a.format != Format::Zip {
        return Ok(());
    }
    for path in paths {
        c.check()?;
        manage_name(a, path)?;
    }
    Ok(())
}

// Unicode Path (0x7075) binds a UTF-8 spelling to the CRC of the raw
// file name. Preserve each header's layout separately, including the order
// of unrelated fields. An unknown version or a stale binding is not safe
// to repair implicitly while renaming an entry.
fn renamed_extras(extra: &[u8], previous: &[u8], name: &[u8], path: &str) -> Result<Vec<u8>> {
    let mut seen = false;
    let mut output = Vec::with_capacity(extra.len());
    let mut position = 0;
    while position < extra.len() {
        if extra.len() - position < 4 {
            return Err(unsupported());
        }
        let length = usize::from(u16_at(extra, position + 2));
        let end = position
            .checked_add(4)
            .and_then(|value| value.checked_add(length))
            .filter(|value| *value <= extra.len())
            .ok_or_else(unsupported)?;
        if u16_at(extra, position) == 0x7075 {
            let body = &extra[position + 4..end];
            if seen
                || body.len() <= 5
                || body[0] != 1
                || u32_at(body, 1) != crc32fast::hash(previous)
                || std::str::from_utf8(&body[5..]).is_err()
            {
                return Err(unsupported());
            }
            seen = true;
            output.extend_from_slice(&0x7075u16.to_le_bytes());
            output.extend_from_slice(&u16_length(5 + path.len())?.to_le_bytes());
            output.push(1);
            output.extend_from_slice(&crc32fast::hash(name).to_le_bytes());
            output.extend_from_slice(path.as_bytes());
        } else {
            output.extend_from_slice(&extra[position..end]);
        }
        position = end;
    }
    Ok(output)
}

fn set_utf8(flags: u16, utf8: Option<bool>) -> u16 {
    match utf8 {
        Some(true) => flags | 0x800,
        Some(false) => flags & !0x800,
        None => flags,
    }
}

fn u16_length(length: usize) -> Result<u16> {
    u16::try_from(length).map_err(|_| unsupported())
}

fn local_header(record: &Record, name: &[u8], utf8: Option<bool>, path: &str) -> Result<Vec<u8>> {
    let old = &record.local;
    if old.len() < 30 {
        return Err(unsupported());
    }
    let name_len = usize::from(u16_at(old, 26));
    let extra_len = usize::from(u16_at(old, 28));
    let extra_end = 30usize
        .checked_add(name_len)
        .and_then(|value| value.checked_add(extra_len))
        .filter(|value| *value == old.len())
        .ok_or_else(unsupported)?;
    let extra = renamed_extras(
        &old[30 + name_len..extra_end],
        &old[30..30 + name_len],
        name,
        path,
    )?;
    let mut output = Vec::with_capacity(30 + name.len() + extra.len());
    output.extend_from_slice(&old[..30]);
    output[6..8].copy_from_slice(&set_utf8(u16_at(old, 6), utf8).to_le_bytes());
    output[26..28].copy_from_slice(&u16_length(name.len())?.to_le_bytes());
    output[28..30].copy_from_slice(&u16_length(extra.len())?.to_le_bytes());
    output.extend_from_slice(name);
    output.extend_from_slice(&extra);
    Ok(output)
}

fn central_header(record: &Record, name: &[u8], utf8: Option<bool>, path: &str) -> Result<Vec<u8>> {
    let old = &record.central;
    if old.len() < 46 {
        return Err(unsupported());
    }
    let name_len = usize::from(u16_at(old, 28));
    let extra_len = usize::from(u16_at(old, 30));
    let extra_start = 46usize.checked_add(name_len).ok_or_else(unsupported)?;
    let extra_end = extra_start
        .checked_add(extra_len)
        .filter(|value| *value <= old.len())
        .ok_or_else(unsupported)?;
    let extra = renamed_extras(
        &old[extra_start..extra_end],
        &old[46..extra_start],
        name,
        path,
    )?;
    let comment = &old[extra_end..];
    let mut output = Vec::with_capacity(46 + name.len() + extra.len() + comment.len());
    output.extend_from_slice(&old[..46]);
    output[8..10].copy_from_slice(&set_utf8(u16_at(old, 8), utf8).to_le_bytes());
    output[28..30].copy_from_slice(&u16_length(name.len())?.to_le_bytes());
    output[30..32].copy_from_slice(&u16_length(extra.len())?.to_le_bytes());
    output.extend_from_slice(name);
    output.extend_from_slice(&extra);
    output.extend_from_slice(comment);
    Ok(output)
}

pub(super) fn manage(
    tmp: &Stage,
    original: &Archive,
    manage: &Manage,
    out: &Path,
    c: &Control,
) -> Result<()> {
    let mut old = open_snapshot(&original.path, &original.stamps[0])?;
    let mut dir = Directory::read(&mut old, original, c)?;
    if dir.records.len() != original.entries.len() || manage.names.len() != original.entries.len() {
        return Err(unsupported());
    }
    let mut candidate = tmp.create(out)?;
    let mut buf = vec![0; 256 * 1024];
    let mut records = Vec::with_capacity(original.entries.len());
    for (item, (entry, name)) in dir
        .records
        .into_iter()
        .zip(original.entries.iter().zip(&manage.names))
    {
        c.check()?;
        let Some(path) = name else {
            continue;
        };
        let at = offset(candidate.stream_position()?)?;
        let mut record = item;
        if path == &entry.path {
            copy(
                &mut old,
                &mut candidate,
                record.start,
                record.end,
                c,
                &mut buf,
            )?;
        } else {
            let stored_name = if entry.dir() {
                format!("{path}/")
            } else {
                path.clone()
            };
            let (encoded, utf8) = manage_name(original, &stored_name)?;
            let local = local_header(&record, &encoded, utf8, &stored_name)?;
            let central = central_header(&record, &encoded, utf8, &stored_name)?;
            candidate.write_all(&local)?;
            copy(
                &mut old,
                &mut candidate,
                record.start + record.local.len() as u64,
                record.end,
                c,
                &mut buf,
            )?;
            record.central = central;
        }
        record.central[42..46].copy_from_slice(&at);
        records.push(record);
    }
    let count = u16::try_from(records.len())
        .ok()
        .filter(|&n| n != u16::MAX)
        .ok_or_else(unsupported)?;
    let start = candidate.stream_position()?;
    for record in records {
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

/// Explicit decoders apply to this layer only. Keep the auto view available
/// without nesting overrides or serializing a user preference into a manifest.
pub const ZIP_ENCODINGS: [&str; 6] = ["auto", "utf-8", "gbk", "gb18030", "cp932", "cp437"];

const CP437_TABLE: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■ ";

fn decode_name(raw: &[u8], choice: &str) -> Result<String> {
    let invalid = || Error::option("zip.invalid_encoding");
    let name = if choice == "cp437" {
        raw.iter()
            .map(|&b| {
                if b < 128 {
                    char::from(b)
                } else {
                    CP437_TABLE.chars().nth(usize::from(b - 128)).unwrap()
                }
            })
            .collect::<String>()
    } else {
        let codec = match choice {
            "utf-8" => encoding_rs::UTF_8,
            "gbk" | "cp936" => encoding_rs::GBK,
            "gb18030" => encoding_rs::GB18030,
            "cp932" => encoding_rs::SHIFT_JIS,
            _ => return Err(invalid()),
        };
        let decoded = codec
            .decode_without_bom_handling_and_without_replacement(raw)
            .ok_or_else(invalid)?;
        let (encoded, _, errors) = codec.encode(&decoded);
        if errors || encoded.as_ref() != raw {
            return Err(invalid());
        }
        decoded.into_owned()
    };
    Ok(name.replace('\\', "/"))
}

impl Archive {
    pub fn encoding_chain(&self) -> Vec<String> {
        let mut names = Vec::new();
        let mut layer = Some(self);
        while let Some(a) = layer {
            names.push(a.zip_encoding().to_owned());
            layer = a.parent.as_deref();
        }
        names.reverse();
        if names.iter().all(|name| name == "auto") {
            names.clear()
        }
        names
    }

    pub(crate) fn decoded(self, encoding: &str, c: &Control) -> Result<Self> {
        if encoding == "auto" {
            return Ok(self);
        }
        let archive = std::sync::Arc::new(self).zip_names(encoding, c)?;
        Ok(std::sync::Arc::unwrap_or_clone(archive))
    }

    pub fn zip_encoding(&self) -> &'static str {
        self.manual_names.as_ref().map_or("auto", |(name, _)| *name)
    }
    pub fn zip_names(
        self: &std::sync::Arc<Self>,
        choice: &str,
        c: &Control,
    ) -> Result<std::sync::Arc<Self>> {
        self.check_source_with(c)?;
        let original = self.manual_names.as_ref().map_or(self, |(_, a)| a);
        if choice == "auto" {
            return Ok(original.clone());
        }
        let choice = if choice == "cp936" { "gbk" } else { choice };
        let choice = *ZIP_ENCODINGS
            .iter()
            .find(|&&s| s == choice)
            .ok_or_else(|| Error::option("zip.invalid_encoding"))?;
        let (parts, stamps) = original.sdk_parts();
        if original.format != Format::Zip || parts.len() != 1 {
            return Err(unsupported());
        }
        let mut file = open_snapshot(&parts[0], &stamps[0])?;
        let mut result = (**original).clone();
        let mut failure = None;
        Directory::parse(&mut file, original, c, false, |i, raw| {
            if failure.is_some() || raw.is_ascii() {
                return;
            }
            let entry = &mut result.entries[i];
            let raw = if entry.dir() {
                raw.strip_suffix(b"/").unwrap_or(raw)
            } else {
                raw
            };
            match decode_name(raw, choice) {
                Ok(name) if name != entry.path => {
                    entry.path = name;
                    // Deletion does not replay the decoder. Checked updates do.
                    result.metadata_lock = true;
                }
                Err(e) => failure = Some(e),
                _ => (),
            }
        })?;
        if let Some(e) = failure {
            return Err(e);
        }
        extract::check_index(&result, Some(c))?;
        result.check_source_with(c)?;
        result.manual_names = Some((choice, original.clone()));
        Ok(std::sync::Arc::new(result))
    }
}

#[test]
fn explicit_decoders_reject_loss_and_preserve_multibyte_trail_separators() {
    assert_eq!(decode_name(b"\x82", "cp437").unwrap(), "é");
    assert_eq!(decode_name(b"\xd6\xd0", "cp936").unwrap(), "中");
    assert_eq!(decode_name(b"\x95\x5c", "cp932").unwrap(), "表");
    assert_eq!(decode_name("文".as_bytes(), "utf-8").unwrap(), "文");
    assert_eq!(decode_name(b"\x94\x39\xfc\x36", "gb18030").unwrap(), "😀");
    assert!(decode_name(b"\x82", "utf-8").is_err());
    assert!(decode_name(b"\x82", "cp932").is_err());
}
