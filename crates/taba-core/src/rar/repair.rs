//! 单卷修复与 REV 单缺卷重建。引擎只接触暂存副本，未经独立测试不发布。
use super::*;

pub fn check_repair_target(output: &Path) -> Result<()> {
    if !output
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("rar"))
    {
        return Err(Error::option("repair.target"));
    }
    if existing(output)?.is_some() {
        return Err(Error::msg(Code::Conflict, "error.repair").at(output));
    }
    Ok(())
}

pub fn repair(source: &Path, output: &Path, c: &Control) -> Result<Report> {
    let source = normal(source)?;
    let output = normal(output)?;
    check_repair_target(&output)?;
    Stage::reject_source(&source)?;
    #[cfg(target_os = "linux")]
    if source.extension().is_some_and(|v| v == "rev") {
        return reconstruct(&source, &output, c);
    }
    let before = stamp(&source)?;
    if volumes(&source, c)?.len() != 1 {
        return Err(Error::msg(Code::Unsupported, "repair.single"));
    }
    let mut input = File::open(&source).map_err(|e| Error::io(e, &source))?;
    if file_identity(&input, &source)? != before.id || !input.metadata()?.is_file() {
        return Err(Error::msg(Code::Changed, "repair.changed"));
    }
    let mut header = vec![0; before.size.min(128) as usize];
    input.read_exact(&mut header)?;
    crate::rar_group::check_repair_header(&header)?;
    std::io::Seek::rewind(&mut input)?;
    let dir = output
        .parent()
        .ok_or_else(|| Error::option("repair.destination"))?;
    let guard = DirGuard::take(dir, false)?;
    if fs2::available_space(dir)? < before.size.saturating_mul(3) {
        return Err(Error::msg(Code::Space, "repair.space"));
    }
    let engine = locate(false)?;
    if !engine.features.repair {
        return Err(Error::msg(Code::Unsupported, "repair.capability"));
    }
    Stage::write(dir, |stage| {
        c.begin("stage.copy_repair", Some(before.size))?;
        let copy = stage.path().join("source.rar");
        let mut out = stage.create(&copy)?;
        let mut buffer = vec![0u8; 256 * 1024];
        let mut copied = 0u64;
        loop {
            c.check()?;
            let n = input.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            copied += n as u64;
            if copied > before.size {
                return Err(Error::msg(Code::Changed, "repair.growth"));
            }
            out.write_all(&buffer[..n])?;
            c.update(|p| p.done = copied)?;
        }
        out.sync_all()?;
        drop(out);
        stage.seal(&copy)?;
        if copied == 0 || copied != before.size || stamp(&source)? != before {
            return Err(Error::msg(Code::Changed, "repair.empty"));
        }
        c.begin("stage.repair", None)?;
        let roots = Roots::at(stage)?;
        let mut cmd = engine.command("r", &roots);
        cmd.args(["-p-", "-y", "--", "source.rar"]);
        let candidate = run_copy(&engine, cmd, stage, c)?;
        let candidate = &candidate;
        c.begin("stage.repair_test", None)?;
        let archive = list(candidate, None, c)?;
        if !matches!(archive.format, Format::Rar | Format::Rar5)
            || archive.parts.len() != 1
            || archive.entries.is_empty()
            || archive.warnings != 0
        {
            return Err(Error::msg(Code::Corrupt, "repair.list"));
        }
        test(&archive, None, c)?;
        archive.check_source()?;
        if stamp(&source)? != before {
            return Err(Error::msg(Code::Changed, "repair.modified"));
        }
        engine.unchanged()?;
        c.commit()?;
        stage.publish_to(candidate, &output, Some(&guard))?;
        Ok(Report {
            completed: vec![output.display().to_string()],
            ..Report::default()
        })
    })
}

fn run_copy(engine: &Engine, cmd: Command, stage: &Stage, c: &Control) -> Result<PathBuf> {
    let original = fs::read_dir(stage_dir(stage)?)?
        .map(|item| item.map(|v| v.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    let result = engine.run(cmd, None, stage, c, false);
    // 即使取消或引擎失败，也登记本次生成的独立文件，交由 Stage 统一清理。
    let mut products = Vec::new();
    for item in fs::read_dir(stage_dir(stage)?)? {
        let entry = item?;
        if original.contains(&entry.file_name()) {
            continue;
        }
        let meta = entry.metadata()?;
        if !meta.is_file() || reparse(&meta) {
            return Err(Error::msg(Code::UnsafePath, "repair.unexpected"));
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.nlink() != 1 {
                return Err(Error::msg(Code::UnsafePath, "repair.link"));
            }
        }
        let path = stage.path().join(entry.file_name());
        stage.record(&path, stamp(&path)?.id)?;
        stage.seal(&path)?;
        products.push(path);
    }
    result?;
    let [candidate] = products.as_slice() else {
        return Err(Error::msg(Code::Ambiguous, "repair.multiple"));
    };
    Ok(candidate.clone())
}

/// 只交付一个实际重建的缺卷。原始目录不会传给外部引擎。
#[cfg(target_os = "linux")]
fn reconstruct(source: &Path, output: &Path, c: &Control) -> Result<Report> {
    use std::os::unix::{fs::OpenOptionsExt, process::CommandExt};
    let invalid = || Error::option("repair.volume");
    let (stem, number) = source
        .file_stem()
        .and_then(|v| v.to_str())
        .and_then(|v| v.rsplit_once(".part"))
        .ok_or_else(invalid)?;
    let valid = |s: &str| {
        !s.is_empty()
            && s.len() <= 4
            && s.bytes().all(|b| b.is_ascii_digit())
            && s.parse::<u32>().is_ok_and(|n| (1..=4096).contains(&n))
    };
    if stem.is_empty() || !valid(number) {
        return Err(invalid());
    }
    let prefix = format!("{stem}.part");
    let rev = format!("taba.part{number}.rev");
    let mut inputs = vec![(source.to_owned(), rev.clone(), stamp(source)?)];
    let mut total = inputs[0].2.size;
    let mut largest = total;
    let mut signature = [0; 8];
    let open = |path: &Path| {
        File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|e| Error::io(e, path))
    };
    open(source)?.read_exact(&mut signature)?;
    if &signature != b"Rar!\x1aRev" {
        return Err(Error::msg(Code::Unsupported, "repair.signature"));
    }
    for entry in fs::read_dir(source.parent().ok_or_else(invalid)?)? {
        c.check()?;
        let path = entry?.path();
        let Some(digits) = path
            .file_name()
            .and_then(|v| v.to_str())
            .and_then(|v| v.strip_prefix(&prefix))
            .and_then(|v| v.strip_suffix(".rar"))
        else {
            continue;
        };
        if !valid(digits) || inputs.len() > 4096 {
            return Err(invalid());
        }
        let before = stamp(&path)?;
        largest = largest.max(before.size);
        total = total.checked_add(before.size).ok_or_else(invalid)?;
        inputs.push((path.clone(), format!("taba.part{digits}.rar"), before));
    }
    if inputs.len() < 2 {
        return Err(Error::msg(Code::MissingVolume, "repair.neighbor"));
    }
    let dir = output.parent().ok_or_else(invalid)?;
    let guard = DirGuard::take(dir, false)?;
    check_space(dir, total.saturating_add(largest.saturating_mul(2)))?;
    let engine = locate(false)?;
    if !engine.features.reconstruct {
        return Err(Error::msg(Code::Unsupported, "repair.reconstruct"));
    }
    Stage::write(dir, |stage| {
        c.begin("stage.copy_rev", Some(total))?;
        let mut buffer = vec![0; 256 * 1024];
        for (path, name, before) in &inputs {
            let mut file = open(path)?;
            if file_identity(&file, path)? != before.id || !file.metadata()?.is_file() {
                return Err(Error::msg(Code::Changed, "code.Changed"));
            }
            let copy = stage.path().join(name);
            let mut dest = stage.create(&copy)?;
            let mut remaining = before.size;
            while remaining != 0 {
                c.check()?;
                let n = remaining.min(buffer.len() as u64) as usize;
                file.read_exact(&mut buffer[..n])?;
                dest.write_all(&buffer[..n])?;
                remaining -= n as u64;
                c.update(|p| p.done += n as u64)?;
            }
            dest.sync_all()?;
            drop(dest);
            stage.seal(&copy)?;
        }
        c.begin("stage.rebuild", None)?;
        let roots = Roots::at(stage)?;
        let mut cmd = engine.command("rc", &roots);
        cmd.args(["-p-", "-o-", "--", &rev]);
        // 只限制子进程，恢复卷中声明的大小不能改变预算。
        unsafe {
            cmd.pre_exec(move || {
                let limit = libc::rlimit {
                    rlim_cur: largest,
                    rlim_max: largest,
                };
                if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let candidate = run_copy(&engine, cmd, stage, c)?;
        let suffix = candidate
            .file_name()
            .and_then(|v| v.to_str())
            .and_then(|v| v.strip_prefix("taba.part"))
            .ok_or_else(invalid)?;
        let expected = format!("{prefix}{suffix}");
        if output.file_name().and_then(|v| v.to_str()) != Some(&expected) {
            return Err(Error::localized(
                Code::InvalidOption,
                "error.save_as",
                [("name", expected.to_string())],
            ));
        }
        c.begin("stage.rev_test", None)?;
        let archive = list(&candidate, None, c)?;
        if archive.format != Format::Rar5
            || archive.parts.len() != inputs.len()
            || !archive.parts.contains(&candidate)
            || archive.entries.is_empty()
            || archive.warnings != 0
        {
            return Err(Error::msg(Code::Corrupt, "repair.incomplete"));
        }
        test(&archive, None, c)?;
        archive.check_source()?;
        for (path, name, before) in &inputs {
            stage.seal(&stage.path().join(name))?;
            if stamp(path)? != *before {
                return Err(Error::msg(Code::Changed, "repair.stale"));
            }
        }
        engine.unchanged()?;
        c.commit()?;
        stage.publish_to(&candidate, output, Some(&guard))?;
        Ok(Report {
            completed: vec![output.display().to_string()],
            ..Report::default()
        })
    })
}
