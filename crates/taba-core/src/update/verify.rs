use super::*;

#[cfg(windows)]
pub(crate) fn permissions(file: &File, path: &Path) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the caller pins this regular file and info is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(Error::io(std::io::Error::last_os_error(), path));
    }
    if info.nNumberOfLinks != 1
        || info.dwFileAttributes
            & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_ENCRYPTED)
            != 0
    {
        return Err(Error::msg(Code::ReadOnly, "update.permissions").at(path));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn permissions(file: &File, path: &Path) -> Result<()> {
    use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
    let m = file.metadata()?;
    let blocked = || Error::msg(Code::ReadOnly, "update.permissions").at(path);
    // Do not replace someone else's inode, hard links, elevated modes,
    // additional ACLs, capabilities, or opaque extended attributes.
    if m.nlink() != 1 || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o7000 != 0 {
        return Err(blocked());
    }
    let mut names = [0u8; 4096];
    // SAFETY: the handle stays open and names is writable for its given length.
    let n = unsafe { libc::flistxattr(file.as_raw_fd(), names.as_mut_ptr().cast(), names.len()) };
    if n < 0 {
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOTSUP) {
            return Err(blocked());
        }
    } else if names[..n as usize]
        .split(|b| *b == 0)
        .any(|name| !name.is_empty() && name != b"security.selinux")
    {
        return Err(blocked());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn preserve_mode(a: &Archive, candidate: &File) -> Result<()> {
    let original = open_snapshot(&a.path, &a.stamps[0])?;
    check_permissions(&original, candidate, &a.path)?;
    candidate.set_permissions(original.metadata()?.permissions())?;
    candidate.sync_all()?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn check_permissions(original: &File, candidate: &File, path: &Path) -> Result<()> {
    use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
    permissions(original, path)?;
    permissions(candidate, path)?;
    let m = original.metadata()?;
    let after = candidate.metadata()?;
    let label = |file: &File| -> Result<Option<Vec<u8>>> {
        let mut buf = vec![0u8; 4096];
        // SAFETY: a valid open file, NUL-terminated key and sized output.
        let n = unsafe {
            libc::fgetxattr(
                file.as_raw_fd(),
                c"security.selinux".as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
            )
        };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            return match e.raw_os_error() {
                Some(libc::ENODATA | libc::ENOTSUP) => Ok(None),
                _ => Err(Error::io(e, path)),
            };
        }
        buf.truncate(n as usize);
        Ok(Some(buf))
    };
    if m.gid() != after.gid() || label(original)? != label(candidate)? {
        return Err(Error::msg(Code::ReadOnly, "update.permissions").at(path));
    }
    Ok(())
}

/// Peak scratch includes every candidate and its private input, plus the
/// largest verification pair. Reserve space for incompressible incoming data.
pub(super) fn space(a: &Archive, changes: &[Change], c: &Control) -> Result<u64> {
    let mut layer = Some(a);
    let mut incoming = changes
        .iter()
        .fold(0u64, |n, ch| n.saturating_add(ch.file.size));
    let mut staged = 0u64;
    let mut peak = 0u64;
    while let Some(arc) = layer {
        c.check()?;
        let packed = arc
            .layer_size()
            .ok_or_else(|| Error::msg(Code::Limit, "extract.limit"))?;
        let mut raw = 0u64;
        for e in &arc.entries {
            if e.index.is_multiple_of(256) {
                c.check()?;
            }
            if !e.dir() {
                raw = raw.saturating_add(
                    e.size
                        .ok_or_else(|| Error::msg(Code::Limit, "extract.unknown"))?,
                );
            }
        }
        let overhead = (arc.entries.len() as u64 + changes.len() as u64)
            .saturating_mul(512)
            .saturating_add(1 << 20);
        let encoded = incoming
            .saturating_add(incoming / 16)
            .saturating_add(overhead);
        let candidate = packed.saturating_add(encoded);
        staged = staged.saturating_add(packed).saturating_add(candidate);
        if arc.format == Format::Zip {
            staged = staged.saturating_add(encoded);
            if candidate >= u64::from(u32::MAX)
                || arc.entries.len()
                    + if arc.chain == a.chain {
                        changes.iter().filter(|it| it.index.is_none()).count()
                    } else {
                        0
                    }
                    >= u16::MAX as usize
            {
                return Err(Error::msg(Code::ReadOnly, "update.zip").at(arc.logical_name()));
            }
        }
        peak = peak.max(
            staged
                .saturating_add(raw.saturating_mul(2))
                .saturating_add(incoming),
        );
        incoming = candidate;
        layer = arc.parent.as_deref();
    }
    let dir = a
        .path
        .parent()
        .ok_or_else(|| Error::option("modify.source"))?;
    check_space(dir, peak).map_err(|e| e.space_at(&a.path))?;
    Ok(peak)
}

fn same_metadata(old: &Entry, new: &Entry) -> bool {
    old.kind == new.kind
        && old.created == new.created
        && old.modified == new.modified
        && old.accessed == new.accessed
        && old.attributes == new.attributes
        && old.encrypted == new.encrypted
        && old.link == new.link
}

pub(super) fn contents(
    before: &Archive,
    after: &Archive,
    changes: &[Change],
    dir: &Path,
    c: &Control,
) -> Result<()> {
    let fail = || Error::msg(Code::Corrupt, "update.verify");
    let count = before.entries.len() + changes.iter().filter(|ch| ch.index.is_none()).count();
    if after.format != before.format
        || after.entries.len() != count
        || after.warnings != 0
        || after.encrypted()
        || after.solid
        || after.protected
    {
        return Err(fail());
    }
    extract::check_index(after, Some(c))?;
    let by_name = after
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e))
        .collect::<HashMap<_, _>>();
    let incoming = changes
        .iter()
        .map(|ch| (ch.file.path.as_str(), ch))
        .collect::<HashMap<_, _>>();
    let mut original = Vec::new();
    let mut retained = Vec::new();
    for e in &before.entries {
        c.check()?;
        let new = by_name.get(e.path.as_str()).ok_or_else(fail)?;
        // ZIP write-back proofs bind the raw central-directory ordinal.
        if (before.format == Format::Zip && e.index != new.index)
            || e.path != new.path
            || e.raw_path() != new.raw_path()
            || !same_metadata(e, new)
        {
            return Err(Error::msg(Code::ReadOnly, "update.metadata").at(&e.path));
        }
        if let Some(change) = incoming.get(e.path.as_str()) {
            if change.index != Some(e.index) {
                return Err(fail().at(&e.path));
            }
        } else {
            if e.size != new.size
                || e.crc != new.crc
                || e.method != new.method
                || e.packed_size != new.packed_size
            {
                return Err(fail().at(&e.path));
            }
            if !e.dir() {
                original.push(e.index);
                retained.push((e, *new));
            }
        }
    }
    for ch in changes {
        let e = by_name.get(ch.file.path.as_str()).ok_or_else(fail)?;
        if e.dir() != ch.file.dir || e.size.unwrap_or_default() != ch.file.size {
            return Err(fail().at(&ch.file.path));
        }
    }
    // No files from the archive are ever executed; use flat numeric
    // scratch outputs. Check even untouched entries that lack a CRC.
    Stage::scratch(dir, |left| {
        Stage::scratch(dir, |right| {
            unpack(before, &original, left, None, c)?;
            let ids = after.entries.iter().map(|e| e.index).collect::<Vec<_>>();
            unpack(after, &ids, right, None, c)?;
            let digest = |stage: &Stage, e: &Entry| {
                let file = stage.open_owned(&stage.path().join(e.index.to_string()), false)?;
                hash_open(&file, c)
            };
            c.begin(
                "stage.verify",
                Some((retained.len() + changes.len()) as u64),
            )?;
            for (old, new) in retained {
                c.update(|p| {
                    p.item.clone_from(&old.path);
                    p.done += 1;
                })?;
                if digest(left, old)? != digest(right, new)? {
                    return Err(fail().at(&old.path));
                }
            }
            for change in changes {
                c.update(|p| {
                    p.item.clone_from(&change.file.path);
                    p.done += 1;
                })?;
                if let Some(expected) = change.digest {
                    let e = by_name[change.file.path.as_str()];
                    if digest(right, e)? != expected {
                        return Err(fail().at(&e.path));
                    }
                }
            }
            Ok(())
        })
    })
}

pub(super) fn managed_contents(
    before: &Archive,
    after: &Archive,
    manage: &Manage,
    dir: &Path,
    c: &Control,
) -> Result<()> {
    let fail = || Error::msg(Code::Corrupt, "update.verify");
    if manage.names.len() != before.entries.len() {
        return Err(fail());
    }
    let count = manage.names.iter().flatten().count();
    if after.format != before.format
        || after.entries.len() != count
        || after.warnings != 0
        || after.encrypted()
        || after.solid
        || after.protected
    {
        return Err(fail());
    }
    extract::check_index(after, Some(c))?;
    let by_name = after
        .entries
        .iter()
        .map(|entry| (entry.path.as_str(), entry))
        .collect::<HashMap<_, _>>();
    let mut original = Vec::new();
    let mut updated = Vec::new();
    let mut files = Vec::new();
    for (old, expected) in before.entries.iter().zip(&manage.names) {
        c.check()?;
        let Some(path) = expected else {
            continue;
        };
        let new = by_name.get(path.as_str()).ok_or_else(fail)?;
        let renamed = path != &old.path;
        if !same_metadata(old, new)
            || old.size != new.size
            || (!renamed && old.raw_path() != new.raw_path())
            || old.crc != new.crc
            || before.format == Format::Zip
                && (old.method != new.method || old.packed_size != new.packed_size)
        {
            return Err(Error::msg(Code::ReadOnly, "update.metadata").at(path));
        }
        if !old.dir() {
            original.push(old.index);
            updated.push(new.index);
            files.push((old, new));
        }
    }
    Stage::scratch(dir, |left| {
        Stage::scratch(dir, |right| {
            unpack(before, &original, left, None, c)?;
            unpack(after, &updated, right, None, c)?;
            let digest = |stage: &Stage, entry: &Entry| {
                let file = stage.open_owned(&stage.path().join(entry.index.to_string()), false)?;
                hash_open(&file, c)
            };
            c.begin("stage.verify", Some(files.len() as u64))?;
            for (old, new) in files {
                c.update(|progress| {
                    progress.item.clone_from(&new.path);
                    progress.done += 1;
                })?;
                if digest(left, old)? != digest(right, new)? {
                    return Err(fail().at(&old.path));
                }
            }
            Ok(())
        })
    })
}
