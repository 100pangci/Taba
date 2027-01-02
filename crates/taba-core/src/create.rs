mod removal;
pub use removal::CreationWithRemoval;
mod matrix;
pub use matrix::compression_matrix;
mod preset;
pub use preset::Preset;
mod retire;
pub use retire::*;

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
            if single_directory
                || p.extension()
                    .is_some_and(|suffix| suffix.eq_ignore_ascii_case(format.output_extension()))
            {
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
    format!("{stem}.{}", format.output_extension())
}

#[cfg(test)]
#[test]
fn suggestions_never_put_a_single_archive_on_top_of_itself() {
    for (source, format, expected) in [
        ("printer.INF", Format::Zip, "printer.zip"),
        ("printer.ZIP", Format::Zip, "printer.ZIP.zip"),
        ("printer.7z", Format::Seven, "printer.7z.7z"),
    ] {
        assert_eq!(suggested_name(&[source.into()], false, format), expected);
    }
}
pub(crate) fn gather(paths: &[PathBuf], output: &Path, c: &Control) -> Result<Vec<FileItem>> {
    gather_named(paths, None, output, c)
}
pub(crate) fn gather_named(
    paths: &[PathBuf],
    names: Option<&[String]>,
    output: &Path,
    c: &Control,
) -> Result<Vec<FileItem>> {
    inventory(paths, names, Some(output), c)
}

/// Enumerate input paths for creation or file management. Only creation has
/// a single output file to exclude. Transfers check every planned destination.
pub(crate) fn inventory(
    paths: &[PathBuf],
    names: Option<&[String]>,
    output: Option<&Path>,
    c: &Control,
) -> Result<Vec<FileItem>> {
    if paths.is_empty() || names.is_some_and(|labels| labels.len() != paths.len()) {
        return Err(Error::option("create.source"));
    }
    let mut seen = HashMap::new();
    let mut files = Vec::new();
    let mut budget = IndexBudget::default();
    let mut stack = Vec::new();
    for (i, p) in paths.iter().enumerate().rev() {
        c.check()?;
        let p = normal(p)?;
        let leaf = p
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::option("create.drive").at(&p))?
            .to_string();
        if let Some(output) = output
            && (key(&p.to_string_lossy()) == key(&output.to_string_lossy())
                || key(&output.to_string_lossy())
                    .starts_with(&format!("{}/", key(&p.to_string_lossy()))))
        {
            return Err(Error::msg(Code::UnsafePath, "create.inside").at(output));
        }
        let _check = DirGuard::take(p.parent().unwrap(), false)?;
        for ancestor in p.parent().unwrap().ancestors() {
            Stage::reject_source(ancestor)?;
        }
        let name = names.map_or(leaf, |labels| labels[i].clone());
        relative(&name)?;
        stack.push((p, name))
    }
    while let Some((disk, path)) = stack.pop() {
        IndexBudget::path_depth(&path)?;
        budget.charge(path.len())?;
        c.check()?;
        relative(&path)?;
        if let Some(first) = seen.insert(key(&path), files.len()) {
            let prior: &FileItem = &files[first];
            return Err(Error::localized(
                Code::Ambiguous,
                "error.duplicate",
                [
                    ("first", prior.disk.display().to_string()),
                    ("second", disk.display().to_string()),
                ],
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
                    .map_err(|_| Error::msg(Code::UnsafePath, "create.unicode").at(&disk))?;
                stack.push((e.path(), join_entry(&path, &name)))
            }
        } else if !m.is_file() {
            return Err(Error::msg(Code::UnsafePath, "create.type").at(disk));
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
/// Include parents of matching members in a single pass. None means that
/// every entry is selected, so unfiltered operations need no second index.
pub(crate) fn selected_paths(
    files: &[FileItem],
    filter: &NameFilter,
    c: &Control,
) -> Result<Option<std::collections::HashSet<String>>> {
    if filter.is_empty() {
        return Ok(None);
    }
    let mut selected = std::collections::HashSet::new();
    for file in files {
        c.check()?;
        if filter.matches(&file.path) {
            let mut path = file.path.as_str();
            while !path.is_empty() && selected.insert(path.to_owned()) {
                path = parent_entry(path);
            }
        }
    }
    Ok(Some(selected))
}

fn filtered_inventory(
    sources: &[PathBuf],
    names: Option<&[String]>,
    output: &Path,
    filter: &NameFilter,
    c: &Control,
) -> Result<Vec<FileItem>> {
    let mut files = match names {
        Some(_) => gather_named(sources, names, output, c)?,
        None => gather(sources, output, c)?,
    };
    if let Some(selected) = selected_paths(&files, filter, c)? {
        files.retain(|v| selected.contains(&v.path));
        for (index, file) in files.iter_mut().enumerate() {
            file.index = index as u32;
        }
        if files.is_empty() {
            return Err(Error::msg(Code::MissingEntry, "create.filter_empty"));
        }
    }
    Ok(files)
}

/// A bounded, read-only sample. Publication always enumerates the inputs again.
pub fn creation_preview(
    sources: &[PathBuf],
    names: Option<&[String]>,
    output: &Path,
    filter: &NameFilter,
    c: &Control,
) -> Result<(usize, Vec<String>)> {
    let files = filtered_inventory(sources, names, output, filter, c)?;
    Ok((
        files.len(),
        files.into_iter().take(12).map(|f| f.path).collect(),
    ))
}

pub(crate) fn confirm_sources(files: &[FileItem], c: &Control) -> Result<()> {
    for file in files {
        c.check()?;
        let s = stamp(&file.disk)?;
        if file.source_id != s.id
            || file.source_change != s.changed
            || (!file.dir && file.size != s.size)
            || file.mtime != s.modified.unwrap_or(0)
        {
            return Err(Error::msg(Code::Changed, "create.changed").at(&file.disk));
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
    if Format::for_path(out) == Some(Format::Rar)
        || out
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sfx") || ext.eq_ignore_ascii_case("exe"))
    {
        return rar::check_names(out, c);
    }
    // The base name is claimed by the whole 7z set. Do not let a
    // concurrently created single archive shadow already published parts.
    if !split && Format::for_path(out) != Some(Format::Seven) {
        return Ok(());
    }
    let parent = out.parent().ok_or_else(|| Error::option("create.target"))?;
    if existing(parent)?.is_none() {
        return Ok(());
    }
    let name = out
        .file_name()
        .ok_or_else(|| Error::option("create.filename"))?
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
                Error::msg(Code::Conflict, "create.lock").at(lock)
            } else {
                Error::io(e, lock)
            }
        })
}
fn split_volumes(tmp: &Stage, path: &Path, chunk: u64, c: &Control) -> Result<Vec<PathBuf>> {
    let len = fs::metadata(path)?.len();
    let n = len.div_ceil(chunk);
    if n > 4096 {
        return Err(Error::option("create.limit"));
    }
    check_space(path.parent().unwrap(), len)?;
    c.begin("stage.split", Some(len))?;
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
fn encode(
    tmp: &Stage,
    target: &Path,
    items: &[FileItem],
    opts: &CreateOptions,
    archive_name: &str,
    c: &Control,
) -> Result<()> {
    let size = items
        .iter()
        .fold(0_u64, |sum, f| sum.saturating_add(f.size));
    c.begin_with_item("stage.compress", Some(size), archive_name)?;
    Run {
        mode: Mode::Create,
        format: opts.format,
        items,
        parts: &[],
        stamps: &[],
        test_entries: &[],
        password: opts.password.as_ref().map(|s| s.as_str()),
        output: Some(target),
        stage: Some(tmp),
        settings: Some(opts),
    }
    .execute(c)?;
    tmp.seal(target)?;
    confirm_sources(items, c)
}

// The stream writers accept exactly one file. Stage and seal that file
// on the output volume, then open the result through the normal compound
// reader. Neither pass ever publishes the intermediate TAR.
fn encode_tar_stream(
    tmp: &Stage,
    target: &Path,
    items: &[FileItem],
    opts: &CreateOptions,
    archive_name: &str,
    c: &Control,
) -> Result<()> {
    let disk = tmp.path().join("contents.tar");
    let tar = CreateOptions {
        format: Format::Tar,
        ..Default::default()
    };
    encode(tmp, &disk, items, &tar, archive_name, c)?;
    let version = stamp(&disk)?;
    check_space(tmp.path(), version.size.saturating_add(65536))?;
    let input = FileItem {
        disk,
        path: "contents.tar".into(),
        size: version.size,
        mtime: version.modified.unwrap_or(0),
        source_id: version.id,
        source_change: version.changed,
        ..Default::default()
    };
    encode(tmp, target, &[input], opts, archive_name, c)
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
    create_named(output, sources, opts, c, expected_rar, None, verify)
}
pub(crate) fn create_named(
    output: &Path,
    sources: &[PathBuf],
    opts: &CreateOptions,
    c: &Control,
    expected_rar: Option<&Path>,
    names: Option<&[String]>,
    verify: impl Fn(&Control) -> Result<()>,
) -> Result<Report> {
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = expected_rar;
    let mut out = normal(output)?;
    opts.validate(&out)?;
    if out.extension().is_none() {
        out.set_extension(opts.output_extension());
    }
    let name = out
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| Error::option("create.filename"))?;
    validate_component(name)?;
    let dir = out.parent().ok_or_else(|| Error::option("create.target"))?;
    #[cfg(any(windows, target_os = "linux"))]
    let _reservation = crate::queue::reserve(if opts.volume.is_some() { dir } else { &out }, c)?;
    c.begin("stage.output", None)?;
    // Check an existing destination before enumerating potentially large source trees.
    // Never create a missing destination until gather() has ruled out recursion.
    let parent = nearest(dir)?;
    let _parent_guard = DirGuard::take(&parent, false)?;
    if parent == dir {
        check_new_name(&out, opts.volume.is_some(), c)?;
    }
    c.begin("stage.prepare", None)?;
    let filter = NameFilter::new(&opts.include, &opts.exclude)?;
    let files = filtered_inventory(sources, names, &out, &filter, c)?;
    verify(c)?;
    let total = files.iter().map(|v| v.size).fold(0u64, u64::saturating_add);
    if total == 0 && opts.password.is_some() && !opts.encrypt_names {
        return Err(Error::option("create.empty"));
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
                rar::encode(tmp, &files, opts, name, c, expected_rar)?
            }
            #[cfg(not(any(windows, target_os = "linux")))]
            {
                return Err(Error::msg(Code::Unsupported, "create.platform"));
            }
        } else {
            let stage = tmp
                .path()
                .join(format!("taba.{}", opts.format.output_extension()));
            if opts.format.tar_stream() {
                encode_tar_stream(tmp, &stage, &files, opts, name, c)?;
            } else {
                encode(tmp, &stage, &files, opts, name, c)?;
            }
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
        let valid_format = if opts.format.tar_stream() {
            a.format == Format::Tar && a.backing.is_some()
        } else {
            a.format == opts.format || (opts.format == Format::Rar && a.format == Format::Rar5)
        };
        if !valid_format
            || a.warnings != 0
            || a.entries.len() != wanted.len()
            || a.entries
                .iter()
                .any(|v| wanted.get(v.path.as_str()) != Some(&(v.dir(), v.size.unwrap_or(0))))
        {
            return Err(Error::msg(Code::Corrupt, "create.mismatch").at(&out));
        }
        if a.header_encrypted != opts.encrypt_names
            || a.entries
                .iter()
                .any(|e| !e.dir() && e.size.unwrap_or(0) > 0 && e.encrypted != password.is_some())
        {
            return Err(Error::msg(Code::Unsupported, "create.encryption").at(&out));
        }
        test(&a, password, c)?;
        confirm_sources(&files, c)?;
        let mut checked = Vec::new();
        if opts.test_after {
            for path in &parts {
                let identity = stamp(path)?;
                checked.push((identity.id, source_digest(path, &identity, c)?));
            }
        }
        let mut methods: Vec<String> = a
            .entries
            .iter()
            .filter(|e| !e.dir() && !e.method.is_empty())
            .map(|e| e.method.to_string())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        if a.format == Format::Tar {
            methods.push(opts.format.output_extension().to_ascii_uppercase());
        }
        let mut report = Report {
            compression: Some(Compression {
                methods,
                dictionary_limit: opts.dictionary,
                encrypted: a.encrypted(),
                header_encrypted: a.header_encrypted,
                volume_count: parts
                    .iter()
                    .filter(|part| {
                        !part
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("rev"))
                    })
                    .count(),
            }),
            ..Report::default()
        };
        verify(c)?;
        c.begin("stage.deliver", Some(parts.len() as u64))?;
        // Existing destination directories can be large. Keep the final
        // sibling scan cancellable there. For a new directory its creation
        // already belongs to the non-interruptible publication step.
        #[cfg(target_os = "linux")]
        if stamp(&parent)?.id != parent_id {
            return Err(Error::msg(Code::Changed, "create.replaced").at(&parent));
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
                .map_err(|_| Error::msg(Code::Conflict, "create.busy").at(dir))?;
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
        let mut published = Vec::with_capacity(parts.len());
        for (i, part) in parts.iter().enumerate().rev() {
            let target = if opts.format == Format::Rar && opts.volume.is_some() {
                let suffix = part
                    .file_name()
                    .and_then(|p| p.to_str())
                    .and_then(|s| s.strip_prefix("taba."))
                    .ok_or_else(|| Error::option("create.rar_name"))?;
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
            published.push(target);
        }
        report.completed.reverse();
        if opts.test_after {
            published.reverse();
            let verify_output = || -> Result<()> {
                c.after_publication()?;
                for (path, (id, digest)) in published.iter().zip(checked) {
                    let version = stamp(path)?;
                    if version.id != id || source_digest(path, &version, c)? != digest {
                        return Err(Error::msg(Code::Changed, "create.changed").at(path));
                    }
                }
                let archive = list(&published[0], password, c)?;
                test(&archive, password, c)?;
                archive.check_source_with(c)
            };
            if let Err(mut e) = verify_output() {
                report.failed.push(
                    e.path
                        .clone()
                        .unwrap_or_else(|| report.completed[0].clone()),
                );
                e.partial = Some(Box::new(report));
                return Err(e);
            }
        }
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

#[cfg(test)]
#[test]
fn compression_stage_publishes_output_name_before_first_engine_callback() {
    use std::{thread, time::Instant};

    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.bin");
    fs::write(&source, b"synthetic compression progress sample").unwrap();
    let output = root.path().join("prepared.zip");
    let options = CreateOptions {
        format: Format::Zip,
        ..Default::default()
    };

    let control = Control::default();
    control.pause_at_bytes(Language::Chinese.text("stage.compress"), 0);
    let worker_control = control.clone();
    let worker = thread::spawn(move || create(&output, &[source], &options, &worker_control));
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    let progress = loop {
        let progress = control.snapshot();
        if progress.stage_id == Some("stage.compress")
            && matches!(progress.phase, Phase::Pausing | Phase::Paused)
        {
            break progress;
        }
        if worker.is_finished() || Instant::now() >= deadline {
            control.cancel();
            let _ = worker.join();
            panic!("compression stage did not pause");
        }
        thread::sleep(std::time::Duration::from_millis(1));
    };

    control.resume();
    worker.join().unwrap().unwrap();
    assert_eq!(progress.item, "prepared.zip");
}
