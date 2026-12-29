use crate::{
    engine::{FileItem, Mode, Run},
    *,
};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub fn suggested_name(sources: &[PathBuf], single_directory: bool, format: Format) -> String {
    let source = sources.first();
    let stem = match source {
        Some(p) if sources.len() == 1 => {
            if single_directory {
                p.file_name()
            } else {
                p.file_stem()
            }
        }
        Some(p) => p.parent().and_then(Path::file_name),
        None => None,
    }
    .and_then(|s| s.to_str())
    .filter(|s| !s.is_empty())
    .unwrap_or("压缩包");
    format!("{stem}.{}", format.extension())
}
fn gather(paths: &[PathBuf], output: &Path, c: &Control) -> Result<Vec<FileItem>> {
    if paths.is_empty() {
        return Err(Error::invalid("至少选择一个文件或目录"));
    }
    let mut seen = HashMap::new();
    let mut files = Vec::new();
    let mut budget = IndexBudget::default();
    let mut stack = Vec::new();
    for p in paths.iter().rev() {
        let p = normal(p)?;
        let leaf = p
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::invalid("不能将盘符本身作为来源").at(&p))?
            .to_string();
        if key(&p.to_string_lossy()) == key(&output.to_string_lossy())
            || key(&output.to_string_lossy())
                .starts_with(&format!("{}/", key(&p.to_string_lossy())))
        {
            return Err(
                Error::new(Code::UnsafePath, "不能把压缩包放入来源目录，请另选位置").at(output),
            );
        }
        let _check = DirGuard::take(p.parent().unwrap(), false)?;
        for ancestor in p.parent().unwrap().ancestors() {
            Stage::reject_source(ancestor)?;
        }
        stack.push((p, leaf))
    }
    while let Some((disk, path)) = stack.pop() {
        IndexBudget::path_depth(&path)?;
        budget.charge(path.len())?;
        c.check()?;
        relative(&path)?;
        if let Some(first) = seen.insert(key(&path), files.len()) {
            let prior: &FileItem = &files[first];
            return Err(Error::new(
                Code::Ambiguous,
                format!(
                    "来源 {} 与 {} 映射到同一个包内名称，请返回调整选择或更名",
                    prior.disk.display(),
                    disk.display()
                ),
            )
            .at(path));
        }
        let (m, source) = stamped_metadata(&disk)?;
        if m.is_dir() {
            let _source = DirGuard::take(&disk, false)?;
            Stage::reject_source(&disk)?;
            let mut items = Vec::new();
            for (count, item) in fs::read_dir(&disk)
                .map_err(|e| Error::io(e, &disk))?
                .enumerate()
            {
                if count % 128 == 0 {
                    c.check()?
                }
                items.push(item.map_err(|e| Error::io(e, &disk))?);
            }
            items.sort_by_cached_key(|v| v.file_name());
            for e in items.into_iter().rev() {
                let name = e
                    .file_name()
                    .into_string()
                    .map_err(|_| Error::new(Code::UnsafePath, "名称不是有效 Unicode").at(&disk))?;
                stack.push((e.path(), join_entry(&path, &name)))
            }
        } else if !m.is_file() {
            return Err(Error::new(Code::UnsafePath, "只支持普通文件和目录").at(disk));
        }
        files.push(FileItem {
            index: files.len() as u32,
            disk,
            path,
            dir: m.is_dir(),
            size: if m.is_dir() { 0 } else { m.len() },
            mtime: source.modified.unwrap_or(0),
            source_id: source.id,
            source_change: source.changed,
        })
    }
    Ok(files)
}
fn confirm_sources(files: &[FileItem], c: &Control) -> Result<()> {
    for file in files {
        c.check()?;
        let s = stamp(&file.disk)?;
        if file.source_id != s.id
            || file.source_change != s.changed
            || (!file.dir && file.size != s.size)
            || file.mtime != s.modified.unwrap_or(0)
        {
            return Err(Error::new(Code::Changed, "来源在建包期间发生变化，请重试").at(&file.disk));
        }
    }
    Ok(())
}
fn check_new_name(out: &Path, split: bool, c: &Control) -> Result<()> {
    c.check()?;
    if existing(out)?.is_some() {
        return Err(Error::conflict(out));
    }
    #[cfg(any(windows, target_os = "linux"))]
    if Format::for_path(out) == Some(Format::Rar) {
        return rar::check_names(out, c);
    }
    // The base name is claimed by the whole 7z set. Do not let a
    // concurrently created single archive shadow already published parts.
    if !split && Format::for_path(out) != Some(Format::Seven) {
        return Ok(());
    }
    let parent = out
        .parent()
        .ok_or_else(|| Error::invalid("请填写完整的输出路径"))?;
    if existing(parent)?.is_none() {
        return Ok(());
    }
    let name = out
        .file_name()
        .ok_or_else(|| Error::invalid("无效的压缩文件名"))?
        .to_string_lossy()
        .to_uppercase();
    for (i, ent) in fs::read_dir(parent)
        .map_err(|e| Error::io(e, parent))?
        .enumerate()
    {
        if i % 128 == 0 {
            c.check()?;
        }
        let ent = ent?;
        if let Some((base, ext)) = ent.file_name().to_string_lossy().rsplit_once('.')
            && base.to_uppercase() == name
            && ext.len() >= 3
            && ext.bytes().all(|v| v.is_ascii_digit())
        {
            return Err(Error::conflict(ent.path()));
        }
    }
    Ok(())
}
/// Prevent two cooperating writers publishing different lengths of one set.
/// create_new never opens a pre-existing file and Windows removes our lock when
/// its only handle is closed, even if the process is interrupted.
#[cfg(windows)]
fn claim_parts(out: &Path) -> Result<fs::File> {
    use crate::digest::sha256_hex;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    let hash = sha256_hex(key(&out.file_name().unwrap().to_string_lossy()).as_bytes());
    let lock = out.with_file_name(format!(".taba-{hash}.lock"));
    fs::File::options()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&lock)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists || lock.exists() {
                Error::new(Code::Conflict, "同名分卷正在提交，或有待核对的锁文件").at(lock)
            } else {
                Error::io(e, lock)
            }
        })
}
fn split_volumes(tmp: &Stage, path: &Path, chunk: u64, c: &Control) -> Result<Vec<PathBuf>> {
    let len = fs::metadata(path)?.len();
    let n = len.div_ceil(chunk);
    if n > 4096 {
        return Err(Error::invalid("超过 4096 卷限制，请增大分卷容量"));
    }
    check_space(path.parent().unwrap(), len)?;
    c.stage("拆分分卷", Some(len))?;
    let mut result = vec![];
    let mut input = tmp.open_owned(path, false)?;
    let mut buf = vec![0u8; 262144];
    for i in 1..=n {
        let part = path.with_extension(format!("7z.{i:03}"));
        let mut file = tmp.create(&part)?;
        let mut remaining = chunk.min(len - (i - 1) * chunk);
        while remaining > 0 {
            let count = remaining.min(buf.len() as u64) as usize;
            input.read_exact(&mut buf[..count])?;
            file.write_all(&buf[..count])?;
            remaining -= count as u64;
            c.update(|p| {
                p.done += count as u64;
                p.bytes += count as u64;
                p.items = i - 1
            })?;
        }
        file.sync_all()?;
        drop(file);
        tmp.seal(&part)?;
        result.push(part)
    }
    Ok(result)
}
pub fn create(
    output: &Path,
    sources: &[PathBuf],
    opts: &CreateOptions,
    c: &Control,
) -> Result<Report> {
    create_checked(output, sources, opts, c, None)
}
pub(crate) fn create_checked(
    output: &Path,
    sources: &[PathBuf],
    opts: &CreateOptions,
    c: &Control,
    expected_rar: Option<&Path>,
) -> Result<Report> {
    create_guarded(output, sources, opts, c, expected_rar, |_| Ok(()))
}

/// Recheck the listing that authorized the operation after enumeration
/// and again at publication. The encoder also pins every descendant.
pub fn create_guarded(
    output: &Path,
    sources: &[PathBuf],
    opts: &CreateOptions,
    c: &Control,
    expected_rar: Option<&Path>,
    verify: impl Fn(&Control) -> Result<()>,
) -> Result<Report> {
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = expected_rar;
    let mut out = normal(output)?;
    opts.validate(&out)?;
    if out.extension().is_none() {
        out.set_extension(opts.format.extension());
    }
    let name = out
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| Error::invalid("无效的压缩文件名"))?;
    validate_component(name)?;
    let dir = out
        .parent()
        .ok_or_else(|| Error::invalid("请填写完整的输出路径"))?;
    c.stage("检查目标文件和分卷", None)?;
    // Check an existing destination before enumerating potentially large source trees.
    // Never create a missing destination until gather() has ruled out recursion.
    let parent = nearest(dir)?;
    let _parent_guard = DirGuard::take(&parent, false)?;
    if parent == dir {
        check_new_name(&out, opts.volume.is_some(), c)?;
    }
    c.stage("检查建包来源", None)?;
    let files = gather(sources, &out, c)?;
    verify(c)?;
    let total = files.iter().map(|v| v.size).fold(0u64, u64::saturating_add);
    if total == 0 && opts.password.is_some() && !opts.encrypt_names {
        return Err(Error::invalid(
            "空文件和目录没有可加密的数据，请使用 7z 文件名加密或添加非空文件",
        ));
    }
    check_space(&parent, total.saturating_add(65536)).map_err(|e| e.space_at(&out))?;
    #[cfg(target_os = "linux")]
    let parent_id = stamp(&parent)?.id;
    // Compress and verify on the same volume without creating any missing
    // destination directories. Revalidate every ancestor when publishing.
    Stage::write(&parent, |tmp| {
        let password = opts.password.as_ref().map(|s| s.as_str());
        let parts = if opts.format == Format::Rar {
            #[cfg(any(windows, target_os = "linux"))]
            {
                rar::encode(tmp, &files, opts, c, expected_rar)?
            }
            #[cfg(not(any(windows, target_os = "linux")))]
            {
                return Err(Error::new(Code::Unsupported, "此平台暂不能创建 RAR"));
            }
        } else {
            let stage = tmp.path().join(format!("taba.{}", opts.format.extension()));
            c.stage("压缩", Some(total))?;
            Run {
                mode: Mode::Create,
                format: opts.format,
                items: &files,
                parts: &[],
                stamps: &[],
                test_entries: &[],
                password,
                output: Some(&stage),
                stage: Some(tmp),
                settings: Some(opts),
            }
            .execute(c)?;
            tmp.seal(&stage)?;
            confirm_sources(&files, c)?;
            if let Some(v) = opts.volume {
                split_volumes(tmp, &stage, v, c)?
            } else {
                vec![stage]
            }
        };
        confirm_sources(&files, c)?;
        let a = list(&parts[0], password, c)?;
        let wanted = files
            .iter()
            .map(|v| (&*v.path, (v.dir, v.size)))
            .collect::<HashMap<_, _>>();
        if !(a.format == opts.format || (opts.format == Format::Rar && a.format == Format::Rar5))
            || a.warnings != 0
            || a.entries.len() != wanted.len()
            || a.entries
                .iter()
                .any(|v| wanted.get(v.path.as_str()) != Some(&(v.dir(), v.size.unwrap_or(0))))
        {
            return Err(Error::new(Code::Corrupt, "新包目录与来源不符，已停止交付").at(&out));
        }
        if a.header_encrypted != opts.encrypt_names
            || a.entries
                .iter()
                .any(|e| !e.dir() && e.size.unwrap_or(0) > 0 && e.encrypted != password.is_some())
        {
            return Err(
                Error::new(Code::Unsupported, "引擎未应用预期加密方式，已停止交付").at(&out),
            );
        }
        test(&a, password, c)?;
        confirm_sources(&files, c)?;
        let methods = a
            .entries
            .iter()
            .filter(|e| !e.dir() && !e.method.is_empty())
            .map(|e| e.method.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut report = Report {
            compression: Some(Compression {
                methods,
                dictionary_limit: opts.dictionary,
                encrypted: a.encrypted(),
                header_encrypted: a.header_encrypted,
                volume_count: parts.len(),
            }),
            ..Report::default()
        };
        verify(c)?;
        c.stage("交付压缩包", Some(parts.len() as u64))?;
        // Existing destination directories can be large. Keep the final
        // sibling scan cancellable there. For a new directory its creation
        // already belongs to the non-interruptible publication step.
        #[cfg(target_os = "linux")]
        if stamp(&parent)?.id != parent_id {
            return Err(Error::new(Code::Changed, "输出目录已被替换").at(&parent));
        }
        let new_dir = parent != dir;
        if new_dir {
            c.commit()?;
        }
        let _guard = DirGuard::take(dir, new_dir)?;
        #[cfg(target_os = "linux")]
        let _group = {
            _parent_guard.verify(&parent)?;
            _guard.verify(dir)?;
            let f = fs::File::open(_guard.anchor())?;
            f.try_lock()
                .map_err(|_| Error::new(Code::Conflict, "目标目录已有任务正在提交").at(dir))?;
            f
        };
        #[cfg(windows)]
        let _group = if opts.format == Format::Seven
            || (opts.format == Format::Rar && opts.volume.is_some())
        {
            Some(claim_parts(&out)?)
        } else {
            None
        };
        check_new_name(&out, opts.volume.is_some(), c)?;
        if !new_dir {
            c.commit()?;
        }
        // First volume is published last. New targets can never replace other files.
        for (i, part) in parts.iter().enumerate().rev() {
            let target = if opts.format == Format::Rar && opts.volume.is_some() {
                let suffix = part
                    .file_name()
                    .and_then(|p| p.to_str())
                    .and_then(|s| s.strip_prefix("taba."))
                    .ok_or_else(|| Error::invalid("RAR 卷名不符合预期"))?;
                out.with_extension(suffix)
            } else if opts.volume.is_some() {
                dir.join(format!("{name}.{:03}", i + 1))
            } else {
                out.clone()
            };
            if let Err(mut e) = tmp.publish_to(part, &target, Some(&_guard)) {
                report.failed.push(target.display().to_string());
                e.partial = Some(Box::new(report));
                return Err(e);
            }
            report.completed.push(target.display().to_string());
        }
        report.completed.reverse();
        Ok(report)
    })
    .map_err(|e| e.space_at(&out))
}

#[cfg(test)]
#[test]
fn duplicate_roots_identify_both_sources() {
    let root = tempfile::tempdir().unwrap();
    let paths = ["one", "two"].map(|name| root.path().join(name).join("same"));
    for path in &paths {
        fs::create_dir_all(path).unwrap();
    }
    let err = gather(&paths, &root.path().join("out.rar"), &Control::default())
        .err()
        .unwrap();
    assert_eq!(err.code, Code::Ambiguous);
    for path in paths {
        assert!(err.message.contains(&path.display().to_string()));
    }
}
