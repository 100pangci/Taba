//! 仅修复可识别的单卷。引擎只接触暂存副本，未经独立测试不发布。
use super::*;

pub fn repair(source: &Path, output: &Path, c: &Control) -> Result<Report> {
    let source = normal(source)?;
    let output = normal(output)?;
    if !output
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("rar"))
    {
        return Err(Error::invalid("修复目标须为新的 .rar 文件"));
    }
    if existing(&output)?.is_some() {
        return Err(Error::new(Code::Conflict, "目标已存在，修复不会替换文件").at(output));
    }
    Stage::reject_source(&source)?;
    let before = stamp(&source)?;
    if volumes(&source, c)?.len() != 1 {
        return Err(Error::new(
            Code::Unsupported,
            "当前仅支持单卷 RAR 修复，不重建分卷",
        ));
    }
    let mut input = File::open(&source).map_err(|e| Error::io(e, &source))?;
    if file_identity(&input, &source)? != before.id || !input.metadata()?.is_file() {
        return Err(Error::new(Code::Changed, "修复来源已变化"));
    }
    let mut header = vec![0; before.size.min(128) as usize];
    input.read_exact(&mut header)?;
    crate::rar_group::check_repair_header(&header)?;
    std::io::Seek::rewind(&mut input)?;
    let dir = output
        .parent()
        .ok_or_else(|| Error::invalid("缺少目标目录"))?;
    let guard = DirGuard::take(dir, false)?;
    if fs2::available_space(dir)? < before.size.saturating_mul(3) {
        return Err(Error::new(
            Code::Space,
            "目标目录空间不足，需容纳副本、修复结果与临时文件",
        ));
    }
    let engine = locate(false)?;
    if !engine.features.repair {
        return Err(Error::new(Code::Unsupported, "RAR 工具未声明修复能力"));
    }
    Stage::write(dir, |stage| {
        c.stage("复制待修复归档", Some(before.size))?;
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
                return Err(Error::new(Code::Changed, "复制时源包变大"));
            }
            out.write_all(&buffer[..n])?;
            c.update(|p| p.done = copied)?;
        }
        out.sync_all()?;
        drop(out);
        stage.seal(&copy)?;
        if copied == 0 || copied != before.size || stamp(&source)? != before {
            return Err(Error::new(Code::Changed, "源包为空或已变化"));
        }
        let original = fs::read_dir(stage_dir(stage)?)?
            .map(|item| item.map(|v| v.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        c.stage("在副本上执行 RAR 修复", None)?;
        let roots = Roots::at(stage)?;
        let mut cmd = engine.command("r", &roots);
        cmd.args(["-p-", "-y", "--", "source.rar"]);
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
                return Err(Error::new(Code::UnsafePath, "修复引擎返回异常产物"));
            }
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.nlink() != 1 {
                    return Err(Error::new(Code::UnsafePath, "修复结果存在硬链接"));
                }
            }
            let path = stage.path().join(entry.file_name());
            stage.record(&path, stamp(&path)?.id)?;
            stage.seal(&path)?;
            products.push(path);
        }
        result?;
        let [candidate] = products.as_slice() else {
            return Err(Error::new(
                Code::Ambiguous,
                "无法确定唯一的修复产物，未交付",
            ));
        };
        c.stage("独立验证修复结果", None)?;
        let archive = list(candidate, None, c)?;
        if !matches!(archive.format, Format::Rar | Format::Rar5)
            || archive.parts.len() != 1
            || archive.entries.is_empty()
            || archive.warnings != 0
        {
            return Err(Error::new(Code::Corrupt, "修复产物无法完整列举，未交付"));
        }
        test(&archive, None, c)?;
        archive.check_source()?;
        if stamp(&source)? != before {
            return Err(Error::new(Code::Changed, "修复期间源文件发生变化"));
        }
        c.commit()?;
        stage.publish_to(candidate, &output, Some(&guard))?;
        Ok(Report {
            completed: vec![output.display().to_string()],
            ..Report::default()
        })
    })
}
