//! Per-user Linux transport. No archive or scheduling policy lives here.
use crate::*;
use std::{
    env, fs, io,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::Duration,
};
pub(super) type Stream = UnixStream;

fn uid() -> u32 {
    unsafe { libc::geteuid() }
}
pub(super) fn private(dir: PathBuf) -> Result<PathBuf> {
    if !dir.is_absolute() {
        return Err(Error::option("service.absolute"));
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let m = dir.symlink_metadata()?;
    if !m.is_dir() || m.uid() != uid() || m.mode() & 0o077 != 0 || dir.canonicalize()? != dir {
        return Err(Error::msg(Code::Permission, "service.permissions"));
    }
    Ok(dir)
}
fn xdg(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}
pub(super) fn state_path() -> Result<PathBuf> {
    Ok(xdg("XDG_STATE_HOME")
        .or_else(|| xdg("HOME").map(|h| h.join(".local/state")))
        .ok_or_else(|| Error::option("service.state"))?
        .join("taba"))
}
pub(super) fn state() -> Result<PathBuf> {
    private(state_path()?)
}
pub(super) fn runtime_root() -> Result<Option<PathBuf>> {
    xdg("XDG_RUNTIME_DIR").map(private).transpose()
}
pub(super) fn runtime() -> Result<PathBuf> {
    let d = if let Some(r) = runtime_root()? {
        private(r.join("taba"))?
    } else {
        private(PathBuf::from(format!("/tmp/taba-{}", uid())))?
    };
    Ok(d)
}
fn socket() -> Result<PathBuf> {
    let d = runtime()?;
    let hash = sha256_hex(state()?.as_os_str().as_encoded_bytes());
    Ok(d.join(format!("v1-{}.sock", &hash[..16])))
}
fn peer(s: &UnixStream) -> Result<()> {
    let mut u: libc::ucred = unsafe { std::mem::zeroed() };
    let mut n = std::mem::size_of_val(&u) as libc::socklen_t;
    // SO_PEERCRED 由内核在连接时记录，不信任报文中的身份。
    if unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut u as *mut libc::ucred).cast(),
            &mut n,
        )
    } != 0
        || u.uid != uid()
    {
        return Err(Error::msg(Code::Permission, "service.identity"));
    }
    s.set_read_timeout(Some(Duration::from_secs(4)))?;
    s.set_write_timeout(Some(Duration::from_secs(4)))?;
    Ok(())
}
fn start() -> Result<()> {
    // A portable binary can be renamed. Re-launch the current executable
    // without selecting a different build from the same directory.
    let exe = env::current_exe()?;
    let running = fs::metadata("/proc/self/exe")?;
    let path = fs::symlink_metadata(&exe)?;
    if !path.is_file() || (path.dev(), path.ino()) != (running.dev(), running.ino()) {
        return Err(Error::msg(Code::Changed, "engine.changed").at(&exe));
    }
    let mut service = Command::new("/usr/bin/systemd-run");
    service.args([
        "--user",
        "--quiet",
        "--collect",
        "--service-type=exec",
        "--property=UMask=0077",
        "--property=LimitCORE=0",
        "--property=StandardOutput=null",
        "--property=StandardError=null",
    ]);
    for key in [
        "XDG_STATE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_RUNTIME_DIR",
        "TABA_RAR",
        "HOME",
    ] {
        if let Some(p) = xdg(key) {
            service.arg(format!("--setenv={key}={}", p.display()));
        }
    }
    if xdg("XDG_RUNTIME_DIR").is_some()
        && service
            .arg(&exe)
            .arg("__worker")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    {
        return Ok(());
    }
    let mut cmd = Command::new(exe);
    cmd.arg("__worker")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    thread::spawn(move || child.wait());
    Ok(())
}
pub(super) fn connect() -> Result<UnixStream> {
    let p = socket()?;
    for i in 0..100 {
        if let Ok(m) = p.symlink_metadata()
            && (!m.file_type().is_socket() || m.uid() != uid() || m.mode() & 0o077 != 0)
        {
            return Err(Error::msg(Code::Permission, "service.socket"));
        }
        match UnixStream::connect(&p) {
            Ok(s) => {
                peer(&s)?;
                return Ok(s);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) => {}
            Err(e) => return Err(e.into()),
        }
        if i == 0 {
            start()?
        }
        thread::sleep(Duration::from_millis(30));
    }
    Err(Error::msg(Code::Io, "service.connect"))
}

pub(super) struct Listener {
    listener: UnixListener,
    path: PathBuf,
    identity: (u64, u64),
}
impl Listener {
    pub(super) fn bind() -> Result<Self> {
        let path = socket()?;
        if let Ok(m) = path.symlink_metadata() {
            if !m.file_type().is_socket() || m.uid() != uid() {
                return Err(Error::option("service.busy"));
            }
            fs::remove_file(&path)?
        }
        let listener = UnixListener::bind(&path)?;
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let meta = path.symlink_metadata()?;
        Ok(Self {
            listener,
            path,
            identity: (meta.dev(), meta.ino()),
        })
    }
    pub(super) fn accept(&mut self) -> Result<Option<Stream>> {
        match self.listener.accept() {
            Ok((stream, _)) => {
                // A rejected peer cannot terminate a worker doing useful work.
                if peer(&stream).is_err() {
                    return Ok(None);
                }
                Ok(Some(stream))
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        if self
            .path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket() && (m.dev(), m.ino()) == self.identity)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
