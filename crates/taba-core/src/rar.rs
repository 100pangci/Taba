//! RARLAB RAR：只允许新建，不对用户提供的归档执行更新命令。
use crate::{engine::FileItem, *};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

mod discovery;
mod inputs;
mod repair;
mod runner;
#[cfg(target_os = "linux")]
pub use crate::rar_group::recovery_target;
use discovery::{Engine, locate};
pub use discovery::{ProbeIdentity, probe, probe_snapshot, probe_with};
pub use repair::{check_repair_target, repair};
use runner::Process;

/// 引擎的运行环境。当前目录与暂存锚点在两平台上表示不同。
struct Roots {
    /// 引擎的当前目录。
    work: PathBuf,
    /// 暂存目录锚点，同时作为 HOME 与 TMPDIR。
    stage: PathBuf,
    /// Linux 上 exec 之后仍要解析暂存锚点，保留该描述符。
    #[cfg(target_os = "linux")]
    keep: Option<File>,
}

impl Roots {
    #[cfg(target_os = "linux")]
    fn anchor(fd: std::os::fd::RawFd) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{fd}"))
    }
    /// 以暂存目录为当前目录，用于完整性测试。
    #[cfg(target_os = "linux")]
    fn at(stage: &Stage) -> Result<Self> {
        use std::os::fd::AsRawFd;
        let guard = stage.checked_dir()?;
        let keep = guard.leaf().try_clone()?;
        let fd = keep.as_raw_fd();
        Ok(Self {
            work: Self::anchor(fd),
            stage: Self::anchor(fd),
            keep: Some(keep),
        })
    }
    #[cfg(windows)]
    fn at(stage: &Stage) -> Result<Self> {
        let path = stage.path().to_path_buf();
        Ok(Self {
            work: path.clone(),
            stage: path,
        })
    }
    /// 以输入树根为当前目录，用于压缩。
    #[cfg(target_os = "linux")]
    fn in_inputs(stage: &Stage, tree: &inputs::Tree) -> Result<Self> {
        use std::os::fd::AsRawFd;
        let guard = stage.checked_dir()?;
        let keep = guard.leaf().try_clone()?;
        let fd = keep.as_raw_fd();
        Ok(Self {
            work: Self::anchor(tree.root.as_raw_fd()),
            stage: Self::anchor(fd),
            keep: Some(keep),
        })
    }
    #[cfg(windows)]
    fn in_inputs(stage: &Stage, tree: &inputs::Tree) -> Result<Self> {
        Ok(Self {
            work: tree.root.clone(),
            stage: stage.path().to_path_buf(),
        })
    }
    fn stage(&self) -> &Path {
        &self.stage
    }
}

/// 暂存目录。Linux 走已打开的目录描述符，Windows 走路径并核对不是重解析点。
fn stage_dir(stage: &Stage) -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        Ok(stage.checked_dir()?.anchor())
    }
    #[cfg(windows)]
    {
        let meta = fs::symlink_metadata(stage.path()).map_err(|e| Error::io(e, stage.path()))?;
        if !meta.is_dir() || reparse(&meta) {
            return Err(Error::new(Code::Changed, "暂存目录发生变化，已停止交付").at(stage.path()));
        }
        Ok(stage.path().to_path_buf())
    }
}

/// 设置文件位置。Windows 便携设置与可执行文件放在一起。
fn settings_path() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let base = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))?;
        Some(base.join("taba/settings.json"))
    }
    #[cfg(windows)]
    {
        let exe = env::current_exe().ok()?;
        Some(exe.parent()?.join("taba.settings.json"))
    }
}

pub(crate) fn settings() -> Option<Value> {
    let path = settings_path()?;
    let mut options = File::options();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::*;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let f = options.open(path).ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    serde_json::from_reader(f.take(1024 * 1024)).ok()
}
fn configured() -> Option<PathBuf> {
    let v = settings()?;
    Some(PathBuf::from(
        v["rar_engine"].as_str().filter(|p| !p.is_empty())?,
    ))
}

pub(crate) fn check_names(out: &Path, c: &Control) -> Result<()> {
    let parent = out
        .parent()
        .ok_or_else(|| Error::invalid("无效 RAR 位置"))?;
    if existing(parent)?.is_none() {
        return Ok(());
    }
    let stem = out
        .file_stem()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::invalid("无效 RAR 名称"))?
        .to_lowercase();
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    for entry in fs::read_dir(parent)? {
        c.check()?;
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let name = name.to_lowercase();
        if let Some(tail) = name.strip_prefix(&stem)
            && (tail == ".rar"
                || tail
                    .strip_prefix(".part")
                    .and_then(|s| s.strip_suffix(".rar"))
                    .is_some_and(numeric)
                || tail
                    .strip_prefix(".r")
                    .is_some_and(|s| s.len() == 2 && numeric(s)))
        {
            return Err(Error::conflict(entry.path()));
        }
    }
    Ok(())
}

fn number(name: &str) -> Option<u32> {
    if name == "taba.rar" {
        return Some(0);
    }
    let digits = name.strip_prefix("taba.part")?.strip_suffix(".rar")?;
    if digits.bytes().all(|b| b.is_ascii_digit()) {
        digits.parse().ok().filter(|v| *v > 0)
    } else {
        None
    }
}

fn members(stage: &Stage) -> Result<Vec<(u32, PathBuf, u64)>> {
    let mut parts = Vec::new();
    for entry in fs::read_dir(stage_dir(stage)?)? {
        let e = entry?;
        if let Some(n) = e.file_name().to_str().and_then(number) {
            let m = match e.metadata() {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            if !m.is_file() || reparse(&m) {
                return Err(Error::new(Code::UnsafePath, "临时卷不是独立普通文件"));
            }
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::fs::MetadataExt;
                if m.nlink() != 1 {
                    return Err(Error::new(Code::UnsafePath, "临时卷不是独立普通文件"));
                }
            }
            parts.push((n, stage.path().join(e.file_name()), m.len()));
            if parts.len() > 4096 {
                return Err(Error::new(Code::Limit, "RAR 超过 4096 卷，请增大容量"));
            }
        }
    }
    parts.sort_by_key(|p| p.0);
    Ok(parts)
}

impl Engine {
    /// 引擎程序。Linux 执行已探测的打开句柄，Windows 执行核对过的绝对路径。
    fn program(&self) -> PathBuf {
        discovery::program_path(&self.file, &self.path)
    }
    /// 生成引擎命令。不在执行前重新解析路径或搜索 PATH。
    fn command(&self, verb: &str, roots: &Roots) -> Command {
        let mut cmd = Command::new(self.program());
        cmd.arg(verb)
            .args(["-cfg-", "-@", "-ds"])
            .env_clear()
            .env("LC_ALL", "C.UTF-8")
            .env("HOME", &roots.stage)
            .env("TMPDIR", &roots.stage)
            .current_dir(&roots.work)
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .stdout(Stdio::null());
        #[cfg(target_os = "linux")]
        {
            use std::os::{fd::AsRawFd, unix::process::CommandExt};
            cmd.arg0("rar");
            let keep = roots.keep.as_ref().map(|f| f.as_raw_fd());
            let parent = std::process::id() as libc::pid_t;
            // 子进程不使用提交端的控制终端；worker 被强制停止时也不留下压缩进程。
            unsafe {
                cmd.pre_exec(move || {
                    // 暂存锚点要在 exec 之后仍可解析，保留描述符并清除 close-on-exec。
                    if let Some(fd) = keep
                        && libc::fcntl(fd, libc::F_SETFD, 0) < 0
                    {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::setsid() < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::getppid() != parent {
                        return Err(io::Error::from_raw_os_error(libc::ECANCELED));
                    }
                    libc::umask(0o077);
                    let lim = libc::rlimit {
                        rlim_cur: 0,
                        rlim_max: 0,
                    };
                    if libc::setrlimit(libc::RLIMIT_CORE, &lim) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::{
                CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
            };
            cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
            cmd.env("USERPROFILE", &roots.stage);
            cmd.env("TEMP", &roots.stage);
            cmd.env("TMP", &roots.stage);
            // 清空环境后仍要保留系统根目录，否则部分系统调用找不到安装位置。
            if let Some(root) = env::var_os("SystemRoot") {
                cmd.env("SystemRoot", root);
            }
        }
        cmd
    }
    fn run(
        &self,
        cmd: Command,
        pass: Option<&Secret>,
        stage: &Stage,
        c: &Control,
        creating: bool,
    ) -> Result<Vec<u8>> {
        c.check()?;
        #[cfg(windows)]
        if pass.is_some() {
            return Err(Error::new(
                Code::Unsupported,
                "Windows 外部 RAR 的安全口令输入尚未验证，已禁用",
            ));
        }
        // 探测之后程序被替换时立即停止，不再执行。
        self.unchanged()?;
        let mut task = Process::spawn(cmd, &self.path)?;
        if let Some(pass) = pass {
            // The validated input plus newline fits in one empty Linux pipe
            // even if the program never reads its standard input.
            validate_password(pass)?;
            let mut pipe = task
                .stdin()
                .ok_or_else(|| Error::new(Code::Internal, "RAR 引擎缺少标准输入"))?;
            pipe.write_all(pass.as_bytes())?;
            pipe.write_all(b"\n")?;
        }
        // 关闭标准输入，引擎不会等待更多输入。
        drop(task.stdin());
        #[cfg(target_os = "linux")]
        let mut output = runner::Output::new(task.stdout())?;
        #[cfg(windows)]
        let output = task.stdout().map(|mut out| {
            thread::spawn(move || -> io::Result<Vec<u8>> {
                let mut prefix = Vec::new();
                (&mut out).take(1024).read_to_end(&mut prefix)?;
                io::copy(&mut out, &mut io::sink())?;
                Ok(prefix)
            })
        });
        let mut previous = 0;
        let mut last = Instant::now();
        loop {
            if let Some(status) = task.try_wait()? {
                #[cfg(target_os = "linux")]
                let text = output.finish()?;
                #[cfg(windows)]
                let text = match output {
                    Some(t) => t
                        .join()
                        .map_err(|_| Error::new(Code::Io, "读取 RAR 引擎状态失败"))??,
                    None => vec![],
                };
                c.check()?;
                if status.success() {
                    return Ok(text);
                }
                let (code, msg) = match status.code() {
                    Some(1) => (Code::Io, "RAR 返回读取警告，已停止交付"),
                    Some(3) => (Code::Corrupt, "RAR 校验失败"),
                    Some(5) => (Code::Io, "RAR 写入失败，请检查磁盘空间与权限"),
                    Some(6) => (Code::Io, "RAR 无法打开输入文件"),
                    Some(7) => (Code::InvalidOption, "RAR 不支持该参数组合"),
                    Some(8) => (Code::Limit, "RAR 可用内存不足"),
                    Some(9) => (Code::Permission, "RAR 无法创建临时文件"),
                    Some(10) => (Code::NotFound, "RAR 未找到指定来源"),
                    Some(11) => (Code::WrongPassword, "RAR 密码错误"),
                    Some(255) => (Code::Cancelled, "RAR 已取消"),
                    _ => (Code::Io, "RAR 引擎异常退出"),
                };
                return Err(Error::new(code, msg));
            }
            // check() 会在暂停时阻塞。先停进程组再进入确认暂停的检查点。
            if c.snapshot().phase == Phase::Pausing {
                if !task.suspend(c)? {
                    continue;
                }
                c.check()?;
                task.resume()?;
                last = Instant::now();
            }
            if creating {
                let parts = members(stage)?;
                let bytes = parts.iter().map(|p| p.2).sum::<u64>();
                if bytes > previous {
                    last = Instant::now();
                    previous = bytes;
                }
                c.sample(|p| {
                    p.bytes = p.bytes.max(bytes);
                    p.done = bytes;
                    p.items = parts.len() as u64;
                })?;
            } else {
                c.sample(|_| {})?;
            }
            if last.elapsed() > Duration::from_secs(3600) {
                return Err(Error::new(Code::Io, "RAR 长时间未完成，请检查磁盘和引擎"));
            }
            #[cfg(target_os = "linux")]
            output.wait_for_data()?;
            #[cfg(windows)]
            thread::sleep(Duration::from_millis(40));
        }
    }
}

/// 引擎报告的归档格式。
fn details(text: &str) -> Result<String> {
    text.lines()
        .find_map(|line| {
            line.trim_start()
                .strip_prefix("Details:")
                .map(str::trim)
                .filter(|s| s.starts_with("RAR"))
        })
        .map(str::to_owned)
        .ok_or_else(|| Error::new(Code::Unsupported, "无法确认 RAR 固实或恢复记录标记"))
}

fn compress(
    engine: &Engine,
    tmp: &Stage,
    files: &[FileItem],
    opts: &CreateOptions,
    c: &Control,
) -> Result<Vec<PathBuf>> {
    let f = &engine.features;
    for (requested, available, label) in [
        (opts.solid, f.solid, "固实"),
        (opts.volume.is_some(), f.volumes, "分卷"),
        (opts.recovery_percent.is_some(), f.recovery, "恢复记录"),
        (opts.encrypt_names, f.headers, "文件名加密"),
        (opts.password.is_some(), f.password, "内容加密"),
    ] {
        if requested && !available {
            return Err(Error::new(
                Code::Unsupported,
                format!("当前 rar 未提供{label}选项"),
            ));
        }
    }
    let inputs = inputs::Tree::build(tmp, files, c)?;
    let roots = Roots::in_inputs(tmp, &inputs)?;
    let output = roots.stage().join("taba.rar");
    let mut cmd = engine.command("a", &roots);
    cmd.args(["-r", "-ol-", "-idq", "-o-", "-mt4"]);
    cmd.arg(match opts.level {
        Level::Store => "-m0",
        Level::Fastest => "-m1",
        Level::Fast => "-m2",
        Level::Normal => "-m3",
        Level::Good => "-m4",
        Level::Max => "-m5",
    });
    if opts.solid {
        cmd.arg("-s");
    }
    if let Some(v) = opts.volume {
        cmd.arg(format!("-v{v}b"));
    }
    if let Some(p) = opts.recovery_percent {
        cmd.arg(format!("-rr{p}p"));
    }
    if opts.password.is_some() {
        cmd.arg(if opts.encrypt_names { "-hp" } else { "-p" });
    }
    cmd.arg("--").arg(output).arg("*");
    stage_dir(tmp)?;
    c.stage("RAR 官方引擎压缩（已输出字节）", None)?;
    let result = engine.run(cmd, opts.password.as_ref(), tmp, c, true);
    drop(inputs);
    let entries = members(tmp)?;
    for (_, part, _) in &entries {
        let id = stamp(part)?.id;
        tmp.record(part, id)?;
        tmp.open_owned(part, false)?.sync_all()?;
        tmp.seal(part)?;
    }
    result?;
    let mut parts = Vec::new();
    for (i, (n, p, bytes)) in entries.iter().enumerate() {
        let invalid = if let Some(limit) = opts.volume {
            (*n != i as u32 + 1 && !(entries.len() == 1 && *n == 0))
                || *bytes > limit
                || (i + 1 < entries.len() && *bytes != limit)
        } else {
            *n != 0 || entries.len() != 1
        };
        if invalid || *bytes == 0 {
            return Err(Error::new(Code::Corrupt, "RAR 输出卷名、编号或长度不符"));
        }
        parts.push(p.clone());
    }
    let first = parts
        .first()
        .ok_or_else(|| Error::new(Code::Corrupt, "RAR 未生成新包"))?;
    c.stage("从首卷执行官方 RAR 完整性测试", None)?;
    for verb in ["t", "lt"] {
        if verb == "lt" && !opts.solid && opts.recovery_percent.is_none() {
            continue;
        }
        let roots = Roots::at(tmp)?;
        let mut cmd = engine.command(verb, &roots);
        if verb == "lt" {
            cmd.stdout(Stdio::piped());
        } else {
            cmd.arg("-idq");
        }
        if opts.password.is_some() {
            cmd.arg("-p");
        }
        cmd.arg("--").arg(first.file_name().unwrap());
        let info = engine.run(cmd, opts.password.as_ref(), tmp, c, false)?;
        if verb == "lt" {
            let flags = details(&String::from_utf8_lossy(&info))?;
            if flags.contains("recovery record") != opts.recovery_percent.is_some()
                || flags.contains("encrypted headers") != opts.encrypt_names
                || opts.solid && !flags.contains("solid")
            {
                return Err(Error::new(
                    Code::Unsupported,
                    "RAR 恢复记录、固实或文件头加密未按要求生效",
                ));
            }
        }
    }
    Ok(parts)
}

#[cfg(target_os = "linux")]
pub(crate) fn selected_path() -> Result<PathBuf> {
    Ok(locate(false)?.path)
}

/// 官方引擎的完整性测试结果。
#[derive(Clone, Debug)]
pub struct Verification {
    /// 被测试的首卷。
    pub path: PathBuf,
    /// 卷组内的卷数。
    pub volumes: usize,
    /// 引擎报告的格式。
    pub format: Format,
}

/// 用官方 RAR 引擎测试归档。首卷连同后续卷按原名复制进暂存，引擎只接触暂存副本。
pub fn verify(path: &Path, password: Option<&str>, c: &Control) -> Result<Verification> {
    let engine = locate(false)?;
    let parts = crate::volumes(path, c)?;
    let first = parts
        .first()
        .cloned()
        .ok_or_else(|| Error::new(Code::NotFound, "找不到可测试的归档").at(path))?;
    let dir = first
        .parent()
        .ok_or_else(|| Error::invalid("缺少压缩包所在目录"))?;
    let size = parts.iter().try_fold(65536u64, |s, p| {
        fs::metadata(p)
            .map(|m| s.saturating_add(m.len()))
            .map_err(|e| Error::io(e, p))
    })?;
    check_space(dir, size)?;
    let _guard = DirGuard::take(dir, false)?;
    let details = Stage::scratch(dir, |work| {
        // 引擎在暂存副本上运行，不直接打开用户目录里的分卷。
        c.stage("复制待测卷组", Some(size))?;
        let mut buffer = vec![0u8; 256 * 1024];
        let mut names = Vec::with_capacity(parts.len());
        for part in &parts {
            c.check()?;
            let before = stamp(part)?;
            let copy = work.path().join(part.file_name().unwrap());
            let mut source = File::open(part).map_err(|e| Error::io(e, part))?;
            if file_identity(&source, part)? != before.id || !source.metadata()?.is_file() {
                return Err(Error::new(Code::Changed, "待测卷已变化").at(part));
            }
            let mut dest = work.create(&copy)?;
            let mut done = 0u64;
            loop {
                c.check()?;
                let n = source.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                dest.write_all(&buffer[..n])?;
                done = done.saturating_add(n as u64);
                c.update(|p| p.done += n as u64)?;
            }
            dest.sync_all()?;
            drop(dest);
            if done == 0 || stamp(part)? != before {
                return Err(Error::new(Code::Changed, "复制后卷组不符").at(part));
            }
            names.push(copy.file_name().unwrap().to_owned());
        }
        let name = names[0].clone();
        let roots = Roots::at(work)?;
        let secret = password.map(|p| Secret::new(p.to_owned()));
        let mut cmd = engine.command("t", &roots);
        cmd.arg("-idq");
        if password.is_some() {
            cmd.arg("-p");
        }
        cmd.arg("--").arg(&name);
        engine.run(cmd, secret.as_ref(), work, c, false)?;

        let roots = Roots::at(work)?;
        let mut cmd = engine.command("lt", &roots);
        cmd.stdout(Stdio::piped());
        if password.is_some() {
            cmd.arg("-p");
        }
        cmd.arg("--").arg(&name);
        let info = engine.run(cmd, secret.as_ref(), work, c, false)?;
        let flags = details(&String::from_utf8_lossy(&info))?;
        Ok(flags)
    })?;
    let format = if details.contains("RAR 5") {
        Format::Rar5
    } else {
        Format::Rar
    };
    Ok(Verification {
        path: first,
        volumes: parts.len(),
        format,
    })
}

pub(crate) fn encode(
    stage: &Stage,
    files: &[FileItem],
    opts: &CreateOptions,
    c: &Control,
    expected: Option<&Path>,
) -> Result<Vec<PathBuf>> {
    let engine = locate(false)?;
    if expected.is_some_and(|p| p != engine.path) {
        return Err(Error::new(
            Code::Changed,
            "后台与提交端的 rar 路径不一致，请在设置中选择同一系统绝对路径后重试",
        ));
    }
    let Some(cache) = opts.cache_dir.as_deref() else {
        return compress(&engine, stage, files, opts, c);
    };
    let cache = normal(cache)?;
    let _guard = DirGuard::take(&cache, false)?;
    if files.iter().any(|f| f.dir && cache.starts_with(&f.disk)) {
        return Err(Error::new(Code::UnsafePath, "缓存目录不能位于来源内"));
    }
    check_space(
        &cache,
        files.iter().fold(65536u64, |s, f| s.saturating_add(f.size)),
    )?;
    Stage::scratch(&cache, |work| {
        let parts = compress(&engine, work, files, opts, c)?;
        c.stage("校验并复制 RAR 到目标盘", None)?;
        let mut result = vec![];
        let mut buffer = vec![0u8; 256 * 1024];
        for path in parts {
            let to = stage.path().join(path.file_name().unwrap());
            let mut source = work.open_owned(&path, false)?;
            let expected_len = source.metadata()?.len();
            let mut dest = stage.create(&to)?;
            let mut h = Sha256::new();
            loop {
                c.check()?;
                let n = source.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                dest.write_all(&buffer[..n])?;
                h.update(&buffer[..n]);
                c.update(|p| {
                    p.bytes += n as u64;
                    p.done += n as u64
                })?;
            }
            if dest.metadata()?.len() != expected_len {
                return Err(Error::new(Code::Changed, "缓存卷长度发生变化"));
            }
            work.open_owned(&path, false)?;
            dest.sync_all()?;
            drop(dest);
            stage.seal(&to)?;
            let expected: [u8; 32] = h.finalize().into();
            if crate::extract::hash_open(&stage.open_owned(&to, false)?, c)? != expected {
                return Err(Error::new(Code::Corrupt, "缓存卷复制后校验不符"));
            }
            result.push(to)
        }
        Ok(result)
    })
}
