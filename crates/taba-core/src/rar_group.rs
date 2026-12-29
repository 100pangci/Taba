//! 只把卷名当作候选。明文主头核对标志和卷号，加密头交由 SDK 开启后核对。
use crate::*;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(PartialEq, Eq, Debug)]
enum Header {
    Single,
    Volume(Option<u32>),
    Encrypted,
    Unknown,
}
fn vint(bytes: &mut &[u8]) -> Option<u64> {
    let mut n = 0;
    for shift in (0..63).step_by(7) {
        let (&b, rest) = bytes.split_first()?;
        *bytes = rest;
        n |= u64::from(b & 127) << shift;
        if b < 128 {
            return Some(n);
        }
    }
    None
}
fn header(b: &[u8]) -> Option<Header> {
    if b.starts_with(b"Rar!\x1a\x07\x00") && b.get(9) == Some(&0x73) {
        return Some(if b.get(10)? & 1 != 0 {
            Header::Volume(None)
        } else {
            Header::Single
        });
    }
    let mut data = b.strip_prefix(b"Rar!\x1a\x07\x01\x00")?.get(4..)?;
    vint(&mut data)?;
    match vint(&mut data)? {
        4 => return Some(Header::Encrypted),
        1 => {}
        _ => return None,
    }
    let flags = vint(&mut data)?;
    for mask in [1, 2] {
        if flags & mask != 0 {
            vint(&mut data)?;
        }
    }
    let flags = vint(&mut data)?;
    if flags & 1 == 0 {
        return Some(Header::Single);
    }
    let index = if flags & 2 == 0 {
        0
    } else {
        u32::try_from(vint(&mut data)?).ok()?
    };
    Some(Header::Volume(Some(index)))
}
pub(crate) fn check_repair_header(bytes: &[u8]) -> Result<()> {
    if !bytes.starts_with(b"Rar!\x1a\x07\x00") && !bytes.starts_with(b"Rar!\x1a\x07\x01\x00") {
        return Err(Error::new(Code::Unsupported, "来源缺少完整的 RAR 签名"));
    }
    match header(bytes) {
        Some(Header::Encrypted) => Err(Error::new(Code::Unsupported, "当前不支持加密头 RAR 修复")),
        Some(Header::Volume(_)) => Err(Error::new(Code::Unsupported, "分卷不能作为单卷修复")),
        _ => Ok(()),
    }
}
fn inspect(path: &Path) -> Result<Header> {
    let m = fs::symlink_metadata(path).map_err(|e| Error::io(e, path))?;
    if !m.is_file() || reparse(&m) {
        return Err(Error::new(Code::UnsafePath, "分卷不能是链接或特殊文件").at(path));
    }
    let mut opt = fs::File::options();
    opt.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opt.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut buf = Vec::new();
    opt.open(path)
        .map_err(|e| Error::io(e, path))?
        .take(96)
        .read_to_end(&mut buf)?;
    Ok(header(&buf).unwrap_or(Header::Unknown))
}
struct Candidate<'a> {
    stem: &'a str,
    width: usize,
    index: u32,
}
fn parse(name: &str) -> Option<Candidate<'_>> {
    let (base, ext) = name.rsplit_once('.')?;
    if ext.len() == 3
        && ext.as_bytes()[0].eq_ignore_ascii_case(&b'r')
        && ext.as_bytes()[1..].iter().all(u8::is_ascii_digit)
    {
        return Some(Candidate {
            stem: base,
            width: 0,
            index: ext[1..].parse::<u32>().ok()? + 1,
        });
    }
    if !ext.eq_ignore_ascii_case("rar") {
        return None;
    }
    if let Some((stem, tail)) = base.rsplit_once('.')
        && tail.len() > 4
        && tail.get(..4)?.eq_ignore_ascii_case("part")
        && tail.as_bytes()[4..].iter().all(u8::is_ascii_digit)
    {
        let digits = &tail[4..];
        let number = digits.parse::<u32>().ok()?;
        return Some(Candidate {
            stem,
            width: digits.len(),
            index: number.checked_sub(1)?,
        });
    }
    Some(Candidate {
        stem: base,
        width: 0,
        index: 0,
    })
}
fn name(p: &Path) -> Option<Candidate<'_>> {
    parse(p.file_name()?.to_str()?)
}
pub(crate) fn destination(p: &Path) -> Option<PathBuf> {
    let n = name(p)?;
    if n.width == 0 && n.index == 0
        || n.stem.is_empty()
        || matches!(n.stem, "." | "..")
        || matches!(inspect(p), Ok(Header::Single | Header::Unknown))
    {
        return None;
    }
    Some(p.with_file_name(n.stem))
}
// 仅供残缺组预览去重。单卷或无法核对的伪装文件不能仅靠名称合并。
#[cfg(target_os = "linux")]
pub(crate) fn fragment_key(p: &Path) -> Option<(PathBuf, String, bool)> {
    let n = name(p)?;
    match inspect(p).ok()? {
        Header::Volume(index) if index.is_none_or(|i| i == n.index) => {}
        Header::Encrypted if n.width > 0 => {}
        _ => return None,
    }
    Some((
        p.parent()?.to_owned(),
        n.stem.to_ascii_lowercase(),
        n.width == 0,
    ))
}
pub(crate) fn group(p: &Path, c: &Control) -> Result<Option<Vec<PathBuf>>> {
    let Some(n) = name(p) else { return Ok(None) };
    let head = inspect(p)?;
    if matches!(head, Header::Single | Header::Unknown)
        || head == Header::Encrypted && n.width == 0 && n.index == 0
    {
        return Ok(None);
    }
    let dir = p.parent().ok_or_else(|| Error::invalid("未找到分卷目录"))?;
    let mut files = BTreeMap::new();
    for item in fs::read_dir(dir)? {
        c.check()?;
        let path = item?.path();
        let Some(m) = name(&path) else { continue };
        if !n.stem.eq_ignore_ascii_case(m.stem) || (n.width == 0) != (m.width == 0) {
            continue;
        }
        if m.index >= 4096 {
            return Err(Error::new(Code::Limit, "分卷数超过 4096"));
        }
        if files.insert(m.index, (m.width, path.clone())).is_some() {
            return Err(Error::new(Code::Ambiguous, "同一编号存在多个候选分卷").at(path));
        }
    }
    let missing = || {
        Error::new(
            Code::MissingVolume,
            "缺少首卷或中间卷，请将完整卷组放在同一目录",
        )
        .at(p)
    };
    let width = files.get(&0).ok_or_else(missing)?.0;
    let mut result = vec![];
    for (i, (index, (digits, path))) in files.into_iter().enumerate() {
        c.check()?;
        if i != index as usize {
            return Err(missing());
        }
        if width > 0 && digits != width.max((i + 1).to_string().len()) {
            return Err(Error::new(Code::Ambiguous, "分卷数字宽度不一致").at(path));
        }
        match inspect(&path)? {
            Header::Encrypted if head == Header::Encrypted => {}
            Header::Volume(id)
                if matches!(head, Header::Volume(_)) && id.is_none_or(|v| v == index) => {}
            Header::Unknown => return Err(Error::new(Code::Corrupt, "分卷文件头损坏").at(path)),
            _ => return Err(Error::new(Code::Ambiguous, "候选分卷的类型或卷号与组不符").at(path)),
        }
        result.push(path);
    }
    Ok(Some(result))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbering() {
        for s in ["a.part2.rar", "a.PART02.RAR", "a.part002.rar", "a.r00"] {
            let n = parse(s).unwrap();
            assert_eq!(n.index, 1);
            assert_eq!(n.stem, "a")
        }
    }
    #[test]
    fn single_disguised() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.part2.rar");
        fs::write(&p, b"Rar!\x1a\x07\x01\x00\0\0\0\0\x03\x01\0\0").unwrap();
        assert!(group(&p, &Control::default()).unwrap().is_none());
        assert_eq!(suggest_dest(&p), d.path().join("a.part2"));
    }
}

/// Suggest only a single interior gap. The REV ordinal is independent of the
/// missing data ordinal. Reconstruction still verifies the engine's output.
#[cfg(target_os = "linux")]
pub fn recovery_target(source: &Path, c: &Control) -> Result<Option<PathBuf>> {
    c.check()?;
    let Some((stem, rev)) = source
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| s.rsplit_once(".part"))
    else {
        return Ok(None);
    };
    if stem.is_empty()
        || source.extension().is_none_or(|e| e != "rev")
        || rev.len() > 4
        || !rev.bytes().all(|b| b.is_ascii_digit())
        || !rev.parse::<u32>().is_ok_and(|n| (1..=4096).contains(&n))
    {
        return Ok(None);
    }
    let mut files = BTreeMap::new();
    for item in fs::read_dir(
        source
            .parent()
            .ok_or_else(|| Error::invalid("缺少来源目录"))?,
    )? {
        c.check()?;
        let path = item?.path();
        let Some(m) = name(&path) else { continue };
        if !m.stem.eq_ignore_ascii_case(stem) || m.width == 0 {
            continue;
        }
        if m.index >= 4096
            || m.width > 4
            || files.insert(m.index, (m.width, path.clone())).is_some()
        {
            return Ok(None);
        }
    }
    let Some(&(width, _)) = files.get(&0) else {
        return Ok(None);
    };
    let Some((&last, _)) = files.last_key_value() else {
        return Ok(None);
    };
    if last as usize != files.len() {
        return Ok(None);
    }
    let mut gap = None;
    for index in 0..=last {
        c.check()?;
        let expected = source.with_file_name(format!("{stem}.part{:0width$}.rar", index + 1));
        if let Some((_, path)) = files.get(&index) {
            if *path != expected || inspect(path)? != Header::Volume(Some(index)) {
                return Ok(None);
            }
        } else {
            gap = Some(expected);
        }
    }
    Ok(gap)
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn recovery_requires_one_consistent_interior_gap() {
    let dir = tempfile::tempdir().unwrap();
    let path = |n: &str| dir.path().join(format!("Archive.part{n}.rar"));
    let add = |n: &str| {
        let mut bytes = b"Rar!\x1a\x07\x01\x00\0\0\0\0\x04\x01\0\x03".to_vec();
        bytes.push(n.parse::<u8>().unwrap() - 1);
        fs::write(path(n), bytes).unwrap();
    };
    let rev = dir.path().join("Archive.part1.rev");
    fs::write(&rev, b"Rar!\x1aRev").unwrap();
    let c = Control::default();
    let suggest = || recovery_target(&rev, &c).unwrap();
    add("03");
    assert_eq!(suggest(), None);
    add("01");
    fs::write(dir.path().join("Archive2.part02.rar"), b"other").unwrap();
    assert_eq!(suggest(), Some(path("02")));
    add("3");
    assert_eq!(suggest(), None);
    fs::remove_file(path("3")).unwrap();
    add("05");
    assert_eq!(suggest(), None);
    add("02");
    assert_eq!(suggest(), Some(path("04")));
    add("04");
    assert_eq!(suggest(), None);
    c.cancel();
    assert!(recovery_target(&rev, &c).is_err());
}
