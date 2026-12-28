use super::*;
use std::{
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::Mutex,
};

#[derive(Clone, Debug, PartialEq)]
struct Identity(u64, u64, u64, i64, i64);
fn identity(file: &File) -> Result<Identity> {
    let m = file.metadata()?;
    Ok(Identity(
        m.dev(),
        m.ino(),
        m.len(),
        m.ctime(),
        m.ctime_nsec(),
    ))
}
#[derive(Clone)]
pub(super) struct Features {
    version: String,
    pub solid: bool,
    pub recovery: bool,
    pub volumes: bool,
    pub headers: bool,
    pub password: bool,
}
static CACHE: Mutex<Option<(Identity, Features)>> = Mutex::new(None);
pub(super) struct Engine {
    pub path: PathBuf,
    pub file: File,
    source: &'static str,
    pub features: Features,
}
fn candidates() -> Vec<(PathBuf, &'static str)> {
    if let Some(p) = env::var_os("TABA_RAR") {
        return vec![(p.into(), "TABA_RAR")];
    }
    if let Some(p) = configured() {
        return vec![(p, "设置")];
    }
    let mut paths: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .map(|p| (p.join("rar"), "PATH"))
        .collect();
    for d in ["/usr/local/bin", "/usr/bin", "/opt/rar"] {
        paths.push((Path::new(d).join("rar"), "系统目录"))
    }
    paths
}
// 逐段解析链接。自动搜索只信任管理员所有的安装目录。
fn trusted(path: &Path) -> Result<(PathBuf, File)> {
    use std::path::Component;
    let reject = || {
        Error::new(
            Code::UnsafePath,
            "需要 root 所有且组和其他用户不可写的系统 RAR 绝对路径",
        )
        .at(path)
    };
    if !path.is_absolute() {
        return Err(reject());
    }
    let mut pending = path.to_owned();
    'resolve: for _ in 0..40 {
        let mut dest = PathBuf::new();
        let mut parts = pending.components();
        while let Some(part) = parts.next() {
            match part {
                Component::ParentDir => {
                    dest.pop();
                    continue;
                }
                Component::CurDir => continue,
                _ => dest.push(part),
            }
            let m = dest.symlink_metadata().map_err(|e| Error::io(e, &dest))?;
            if m.uid() != 0 {
                return Err(reject());
            }
            if m.is_symlink() {
                let link = fs::read_link(&dest)?;
                dest.pop();
                let rest = parts.as_path().to_owned();
                pending = dest.join(link);
                if !rest.as_os_str().is_empty() {
                    pending.push(rest);
                }
                continue 'resolve;
            }
            if m.mode() & 0o022 != 0 {
                return Err(reject());
            }
        }
        let m = dest.symlink_metadata()?;
        if !m.is_file()
            || m.mode() & 0o111 == 0
            || m.mode() & 0o6000 != 0
            || dest.parent() == env::current_dir().ok().as_deref()
        {
            return Err(reject());
        }
        let file = linux::open(&dest, libc::O_RDONLY | libc::O_NONBLOCK)?;
        let actual = file.metadata()?;
        if (
            actual.dev(),
            actual.ino(),
            actual.ctime(),
            actual.ctime_nsec(),
        ) != (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
        {
            return Err(reject());
        }
        return Ok((dest, file));
    }
    Err(reject())
}
fn run(file: &File, dir: &Path, args: &[&str]) -> Result<String> {
    let (mut rx, tx) = UnixStream::pair()?;
    rx.set_nonblocking(true)?;
    let mut cmd = Command::new(format!("/proc/self/fd/{}", file.as_raw_fd()));
    cmd.arg0("rar")
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("LC_ALL", "C.UTF-8")
        .env("HOME", dir)
        .stdin(Stdio::null())
        .stdout(OwnedFd::from(tx.try_clone()?))
        .stderr(OwnedFd::from(tx));
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::umask(0o077);
            Ok(())
        });
    }
    let mut child = Running(Some(cmd.spawn()?));
    drop(cmd);
    let start = Instant::now();
    let mut data = vec![];
    let mut b = [0; 8192];
    let mut eof = false;
    loop {
        if start.elapsed() > Duration::from_secs(8) || data.len() > 128 * 1024 {
            return Err(Error::new(Code::Limit, "RAR 探测超时或输出过多"));
        }
        match rx.read(&mut b) {
            Ok(0) => eof = true,
            Ok(n) => {
                data.extend_from_slice(&b[..n]);
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
        if eof && let Some(status) = child.0.as_mut().unwrap().try_wait()? {
            child.0.take();
            if !status.success() && args[0] != "-?" {
                return Err(Error::invalid("RAR 小样创建或测试失败"));
            }
            return Ok(String::from_utf8_lossy(&data).into_owned());
        }
        thread::sleep(Duration::from_millis(5));
    }
}
fn parse(help: &str) -> Result<Features> {
    let mut banner = help
        .lines()
        .find(|s| !s.trim().is_empty())
        .unwrap_or("")
        .split_whitespace();
    let has = |key: &str| {
        help.lines().any(|l| {
            l.split_whitespace()
                .next()
                .is_some_and(|v| v.split('[').next() == Some(key))
        })
    };
    if banner.next() != Some("RAR") || !help.contains("Roshal") || !has("a") || !has("t") {
        return Err(Error::invalid("未识别 RARLAB rar 的创建和测试命令"));
    }
    let version = banner
        .next()
        .filter(|v| {
            v.starts_with(|c: char| c.is_ascii_digit())
                && v.len() <= 32
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".-,".contains(c))
        })
        .unwrap_or("未知")
        .to_string();
    Ok(Features {
        version,
        solid: help.lines().any(|l| l.trim_start().starts_with("s[="))
            || help
                .lines()
                .any(|l| l.split_whitespace().next() == Some("s")),
        recovery: has("rr"),
        headers: has("hp"),
        password: has("p"),
        volumes: help.lines().any(|l| l.trim_start().starts_with("v<")),
    })
}
fn inspect(file: &File, force: bool) -> Result<Features> {
    let id = identity(file)?;
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if !force
        && let Some((before, f)) = cache.as_ref()
        && *before == id
    {
        return Ok(f.clone());
    }
    *cache = None;
    let tmp = tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir()?;
    let dir = tmp.path();
    let features = parse(&run(file, dir, &["-?"])?)?;
    let payload = "Taba RAR probe";
    fs::write(dir.join("probe.txt"), payload)?;
    run(
        file,
        dir,
        &["a", "-cfg-", "-@", "-o-", "--", "probe.rar", "probe.txt"],
    )?;
    run(file, dir, &["t", "-cfg-", "--", "probe.rar"])?;
    let c = Control::default();
    let a = list(&dir.join("probe.rar"), None, &c)?;
    if !matches!(a.format, Format::Rar | Format::Rar5)
        || a.entries.len() != 1
        || preview_entry(&a, "probe.txt", None, &c)?.text != payload
        || identity(file)? != id
    {
        return Err(Error::invalid("RAR 独立读回不符或程序发生变化"));
    }
    *cache = Some((id, features.clone()));
    Ok(features)
}
pub(super) fn locate(force: bool) -> Result<Engine> {
    let mut problem = None;
    for (p, source) in candidates() {
        let explicit = matches!(source, "设置" | "TABA_RAR");
        let (path, file) = match trusted(&p) {
            Ok(pair) => pair,
            Err(e) if explicit => {
                return Err(Error::new(
                    e.code,
                    format!(
                        "{source} 指定路径不可用（{}）。{}。清空设置或移除 TABA_RAR 恢复自动探测",
                        p.display(),
                        e.message
                    ),
                ));
            }
            Err(_) => continue,
        };
        match inspect(&file, force) {
            Ok(features) => {
                return Ok(Engine {
                    path,
                    file,
                    source,
                    features,
                });
            }
            Err(e) => {
                problem = Some(Error::new(
                    e.code,
                    format!(
                        "{} ({source})：{}，请检查安装或清空路径恢复自动探测",
                        path.display(),
                        e.message
                    ),
                ));
            }
        }
    }
    Err(problem.unwrap_or_else(|| {
        Error::new(
            Code::NotFound,
            "找不到可信的系统 rar，请独立安装 RARLAB rar 或在设置中选择绝对路径",
        )
    }))
}
pub fn probe() -> Value {
    match locate(true) {
        Ok(e) => {
            let f = e.features;
            json!({"path":e.path,"source":e.source,"available":true,"version":f.version,"official":false,"message":"小样创建、测试与独立读回通过，未验证发行签名","create":true,"volumes":f.volumes,"recovery_record":f.recovery,"solid":f.solid,"encrypt_names":f.headers,"password":f.password,"delete":false})
        }
        Err(e) => {
            json!({"available":false,"create":false,"official":false,"error":e.code,"message":e.message})
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_invalidates_identity() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("rar");
        fs::write(&p, b"one").unwrap();
        let first = File::open(&p).unwrap();
        let key = identity(&first).unwrap();
        fs::write(d.path().join("next"), b"two").unwrap();
        fs::rename(d.path().join("next"), &p).unwrap();
        assert_ne!(key, identity(&File::open(&p).unwrap()).unwrap());
        let mut text = String::new();
        (&first).read_to_string(&mut text).unwrap();
        assert_eq!(text, "one");
        assert!(trusted(&p).is_err());
        assert!(trusted(Path::new("rar")).is_err());
    }
    #[test]
    fn banner_variants() {
        for (v, expected) in [("10.2.42", "10.2.42"), ("版", "未知")] {
            let s = format!("  RAR    {v}   Alexander Roshal\n a 添加\n t 测试\n hp[密码] 加密");
            let f = parse(&s).unwrap();
            assert_eq!(f.version, expected);
            assert!(f.headers);
            assert!(!f.solid);
            assert!(parse(&s.replace("RAR", "UNRAR")).is_err());
        }
    }
}
