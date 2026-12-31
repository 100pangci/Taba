//! 单卷修复与 REV 卷组重建。引擎只接触暂存副本，未经独立测试不发布。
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
    repair_with(source, output, false, None, c)
}
pub fn repair_with(
    source: &Path,
    output: &Path,
    group: bool,
    plan: Option<&RecoveryPlan>,
    c: &Control,
) -> Result<Report> {
    let source = normal(source)?;
    let output = normal(output)?;
    #[cfg(any(windows, target_os = "linux"))]
    let _reservation = crate::queue::reserve(&output, c)?;
    if existing(&output)?.is_some() {
        return Err(Error::conflict(&output));
    }
    let scanned;
    let plan = match plan {
        Some(plan) => Some(plan),
        None => {
            scanned = recovery_plan(&source, c)?;
            scanned.as_ref()
        }
    };
    if let Some(plan) = plan {
        return reconstruct(&source, &output, group, plan, c);
    }
    if group {
        return Err(Error::msg(Code::Unsupported, "recovery.no_material"));
    }
    check_repair_target(&output)?;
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
    let engine = discovery::locate_with(false, c, &mut "failed")?;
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
        let products = run_products(&engine, cmd, stage, c)?;
        let [candidate] = products.as_slice() else {
            return Err(Error::msg(Code::Ambiguous, "repair.multiple"));
        };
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
        archive.check_source_with(c)?;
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

fn run_products(engine: &Engine, cmd: Command, stage: &Stage, c: &Control) -> Result<Vec<PathBuf>> {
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
    Ok(products)
}
fn reconstruct(
    source: &Path,
    output: &Path,
    group: bool,
    plan: &RecoveryPlan,
    c: &Control,
) -> Result<Report> {
    plan.check()?;
    let exact_name =
        plan.single() && output.file_name().and_then(|s| s.to_str()) == Some(&plan.missing[0]);
    let single = !group
        && (exact_name
            || output
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("rar")));
    if single {
        if !plan.single() {
            return Err(Error::option("recovery.group_only"));
        }
        if !exact_name {
            return Err(Error::localized(
                Code::InvalidOption,
                "error.save_as",
                [("name", plan.missing[0].clone())],
            ));
        }
    }
    let target = delivery::Target::new(output, plan.required_bytes)?;
    let dir = target.parent();
    let guard = DirGuard::take(dir, false)?;
    let engine = discovery::locate_with(false, c, &mut "failed")?;
    if plan.legacy.is_some() && !engine.features.recovery_volumes
        || !(if plan.needed() == 1 {
            engine.features.reconstruct
        } else {
            engine.features.reconstruct_multiple
        })
    {
        return Err(Error::msg(Code::Unsupported, "recovery.tool"));
    }
    plan.current(source, c)?;
    Stage::write(dir, |stage| {
        c.begin(
            "stage.copy_rev",
            Some(plan.input.iter().map(|v| v.before.size).sum()),
        )?;
        let mut buffer = vec![0; 256 * 1024];
        let mut missing = vec![true; plan.data_count];
        let mut rev = None;
        for part in &plan.input {
            let mut file = open_snapshot(&part.path, &part.before)?;
            let name = plan.staged_name(part.index, part.rev);
            let copy = stage.path().join(&name);
            if part.rev {
                rev.get_or_insert(name);
            } else {
                missing[part.index] = false;
            }
            let mut dest = stage.create(&copy)?;
            let mut remaining = part.before.size;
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
        plan.current(source, c)?;
        c.begin("stage.rebuild", None)?;
        let roots = Roots::at(stage)?;
        let mut cmd = engine.command("rc", &roots);
        cmd.args([
            "-p-",
            "-o-",
            "--",
            &rev.ok_or_else(|| Error::msg(Code::MissingVolume, "recovery.no_material"))?,
        ]);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            let largest = plan
                .expected
                .iter()
                .map(|p| p.bytes)
                .max()
                .or_else(|| plan.legacy.as_ref().map(|v| v.size))
                .unwrap()
                .saturating_add(1);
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
        }
        let products = run_products(&engine, cmd, stage, c)?;
        let paths = (0..plan.data_count)
            .map(|i| stage.path().join(plan.staged_name(i, false)))
            .collect::<Vec<_>>();
        if products.len() != plan.needed()
            || paths
                .iter()
                .enumerate()
                .any(|(i, p)| missing[i] != products.contains(p))
        {
            return Err(Error::msg(Code::Corrupt, "repair.incomplete"));
        }
        c.begin(
            "recovery.match",
            Some(plan.expected.iter().map(|p| p.bytes).sum()),
        )?;
        for (path, expected) in paths.iter().zip(&plan.expected) {
            c.check()?;
            stage.seal(path)?;
            let before = stamp(path)?;
            if before.size != expected.bytes
                || crate::rar_group::recovery::checksum(
                    &mut open_snapshot(path, &before)?,
                    expected.bytes,
                    c,
                )? != expected.crc
            {
                return Err(Error::msg(Code::Corrupt, "recovery.verify"));
            }
        }
        if let Some(spec) = &plan.legacy {
            verify_legacy(&engine, plan, spec, stage, &paths, c)?;
        }
        c.begin("stage.rev_test", None)?;
        let archive = list(&paths[0], None, c)?;
        if archive.format != plan.format
            || archive.parts != paths
            || archive.entries.is_empty()
            || archive.warnings != 0
        {
            return Err(Error::msg(Code::Corrupt, "repair.incomplete"));
        }
        validate_index_with_control(&archive, c)?;
        test(&archive, None, c)?;
        archive.check_source_with(c)?;
        let before = || {
            plan.current(source, c)?;
            engine.unchanged()
        };
        let mut report = Report::default();
        if single {
            before()?;
            c.commit()?;
            stage.publish_to(&products[0], output, Some(&guard))?;
            report.completed.push(output.display().to_string());
        } else {
            let mut tree = target.start(stage)?;
            for (file, name) in paths.iter().zip(&plan.names) {
                c.check()?;
                tree.put(file, name)?;
                report
                    .completed
                    .push(output.join(name).display().to_string());
            }
            tree.publish(c, before)?;
        }
        Ok(report)
    })
}

/// Older REV trailers do not identify the data set. Generate fresh REV
/// files in a separate private directory and compare every supplied byte.
fn verify_legacy(
    engine: &Engine,
    plan: &RecoveryPlan,
    spec: &crate::rar_group::recovery::legacy::Legacy,
    stage: &Stage,
    paths: &[PathBuf],
    c: &Control,
) -> Result<()> {
    use crate::rar_group::recovery::legacy::valid_data;
    let mismatch = || Error::msg(Code::Corrupt, "recovery.verify");
    c.begin("recovery.match", None)?;
    Stage::scratch(stage.path(), |independent| {
        let mut a = vec![0; 256 * 1024];
        let mut b = vec![0; 256 * 1024];
        for (i, path) in paths.iter().enumerate() {
            c.check()?;
            stage.seal(path)?;
            let before = stamp(path)?;
            if !valid_data(path, &before, i, plan.data_count, spec, c)? {
                return Err(mismatch());
            }
            let mut f = stage.open_owned(path, false)?;
            let destination = independent.path().join(plan.staged_name(i, false));
            let mut copy = independent.create(&destination)?;
            let mut left = before.size;
            while left != 0 {
                c.check()?;
                let amount = left.min(a.len() as u64) as usize;
                f.read_exact(&mut a[..amount])?;
                copy.write_all(&a[..amount])?;
                left -= amount as u64;
            }
            copy.sync_all()?;
            drop(copy);
            independent.seal(&destination)?;
        }
        let roots = Roots::at(independent)?;
        let mut cmd = engine.command(&format!("rv{}", spec.count), &roots);
        cmd.args(["-p-", "-o-", "--", &plan.staged_name(0, false)]);
        let parity = run_products(engine, cmd, independent, c)?;
        if parity.len() != spec.count {
            return Err(mismatch());
        }
        for part in plan.input.iter().filter(|part| part.rev) {
            let name = plan.staged_name(part.index, true);
            let original = stage.path().join(&name);
            let regenerated = independent.path().join(name);
            stage.seal(&original)?;
            if !parity.contains(&regenerated) || stamp(&regenerated)?.size != part.before.size {
                return Err(mismatch());
            }
            let mut input = stage.open_owned(&original, false)?;
            let mut result = independent.open_owned(&regenerated, false)?;
            let mut left = part.before.size;
            while left != 0 {
                c.check()?;
                let amount = left.min(a.len() as u64) as usize;
                input.read_exact(&mut a[..amount])?;
                result.read_exact(&mut b[..amount])?;
                if a[..amount] != b[..amount] {
                    return Err(mismatch());
                }
                left -= amount as u64;
            }
        }
        Ok(())
    })
}
