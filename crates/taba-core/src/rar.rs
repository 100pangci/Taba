//! RARLAB RAR：只允许新建，不对用户提供的归档执行更新命令。
use crate::{engine::FileItem, *};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

mod discovery;
mod inputs;
pub use discovery::probe;
use discovery::{Engine, locate};
fn configured() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))?;
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(base.join("taba/settings.json"))
        .ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let v: Value = serde_json::from_reader(f.take(1024 * 1024)).ok()?;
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
    for entry in fs::read_dir(stage.checked_dir()?.anchor())? {
        let e = entry?;
        if let Some(n) = e.file_name().to_str().and_then(number) {
            let m = match e.metadata() {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            if !m.is_file() || m.nlink() != 1 {
                return Err(Error::new(Code::UnsafePath, "临时卷不是独立普通文件"));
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
struct Running(Option<Child>);
impl Running {
    // 只观察由当前 Child 持有的进程。退出事件留给 try_wait 回收。
    fn stop(&self, c: &Control) -> Result<bool> {
        self.signal(libc::SIGSTOP)?;
        let pid = self.0.as_ref().unwrap().id();
        let start = Instant::now();
        loop {
            c.sample(|_| {})?;
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let rc = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid,
                    &mut info,
                    libc::WNOHANG | libc::WSTOPPED | libc::WEXITED | libc::WNOWAIT,
                )
            };
            if rc < 0 {
                return Err(io::Error::last_os_error().into());
            }
            if unsafe { info.si_pid() } != 0 {
                return Ok(info.si_code == libc::CLD_STOPPED);
            }
            if start.elapsed() > Duration::from_secs(10) {
                return Err(Error::new(Code::Io, "等待 RAR 暂停确认超时"));
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
    fn signal(&self, sig: i32) -> Result<()> {
        let pid = self.0.as_ref().unwrap().id() as i32;
        if unsafe { libc::kill(-pid, sig) } != 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::ESRCH) {
                return Err(e.into());
            }
        }
        Ok(())
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.0.is_some() {
            let _ = self.signal(libc::SIGKILL);
            if let Some(mut child) = self.0.take() {
                let _ = child.wait();
            }
        }
    }
}
impl Engine {
    fn command(&self, verb: &str, dir: &File, stage: &DirGuard) -> Command {
        // 执行已探测的打开句柄，不在执行前重新解析路径或 PATH。
        let mut cmd = Command::new(format!("/proc/self/fd/{}", self.file.as_raw_fd()));
        cmd.arg0("rar")
            .arg(verb)
            .args(["-cfg-", "-@", "-ds"])
            .env_clear()
            .env("LC_ALL", "C.UTF-8")
            .env("HOME", stage.anchor())
            .env("TMPDIR", stage.anchor())
            .current_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .stdout(Stdio::null());
        let output_fd = stage.leaf().as_raw_fd();
        let parent = std::process::id() as libc::pid_t;
        // 子进程不使用提交端的控制终端；worker 被强制停止时也不留下压缩进程。
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(output_fd, libc::F_SETFD, 0) < 0
                    || libc::setsid() < 0
                    || libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0
                {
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
        cmd
    }
    fn run(
        &self,
        mut cmd: Command,
        pass: Option<&Secret>,
        stage: &Stage,
        c: &Control,
        creating: bool,
    ) -> Result<Vec<u8>> {
        c.check()?;
        let mut task = Running(Some(cmd.spawn().map_err(|e| Error::io(e, &self.path))?));
        let child = task.0.as_mut().unwrap();
        let mut pipe = child.stdin.take().unwrap();
        if let Some(pass) = pass {
            pipe.write_all(pass.as_bytes())?;
            pipe.write_all(b"\n")?;
        }
        drop(pipe);
        let output = child.stdout.take().map(|mut out| {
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
            if let Some(status) = task.0.as_mut().unwrap().try_wait()? {
                task.0.take();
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
                if !task.stop(c)? {
                    continue;
                }
                c.check()?;
                task.signal(libc::SIGCONT)?;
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
            thread::sleep(Duration::from_millis(40));
        }
    }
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
    let guard = tmp.checked_dir()?;
    let inputs = inputs::Tree::build(tmp, files, c)?;
    let output = guard.anchor().join("taba.rar");
    let mut cmd = engine.command("a", &inputs.root, guard);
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
    tmp.checked_dir()?;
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
        let mut cmd = engine.command(verb, guard.leaf(), tmp.checked_dir()?);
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
            let text = String::from_utf8_lossy(&info);
            let flags = text
                .lines()
                .find_map(|line| {
                    line.trim_start()
                        .strip_prefix("Details:")
                        .map(str::trim)
                        .filter(|s| s.starts_with("RAR"))
                })
                .ok_or_else(|| Error::new(Code::Unsupported, "无法确认 RAR 固实或恢复记录标记"))?;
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
pub(crate) fn selected_path() -> Result<PathBuf> {
    Ok(locate(false)?.path)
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
