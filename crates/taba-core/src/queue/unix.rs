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

#[cfg(feature = "integration")]
mod desktop_transport {
    use super::*;
    use std::{
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        sync::atomic::{AtomicBool, Ordering},
    };

    fn desktop_directory() -> Result<fs::File> {
        let path = private(runtime()?.join("integration"))?;
        let directory = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(&path)
            .map_err(|error| Error::io(error, &path))?;
        let link = path
            .symlink_metadata()
            .map_err(|error| Error::io(error, &path))?;
        let metadata = directory
            .metadata()
            .map_err(|error| Error::io(error, &path))?;
        if !link.file_type().is_dir()
            || !metadata.is_dir()
            || link.uid() != uid()
            || link.mode() & 0o077 != 0
            || (link.dev(), link.ino()) != (metadata.dev(), metadata.ino())
        {
            return Err(Error::msg(Code::Permission, "integration.unavailable").at(path));
        }
        Ok(directory)
    }

    fn desktop_path(directory: &fs::File, name: &str) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}/{}", directory.as_raw_fd(), name))
    }

    fn desktop_names(key: &str) -> (String, String) {
        let digest = sha256_hex(key.as_bytes());
        let name = &digest[..32];
        (
            format!("desktop-{name}.sock"),
            format!("desktop-{name}.lock"),
        )
    }

    fn desktop_lock(path: &PathBuf) -> Result<Option<fs::File>> {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(path)
            .map_err(|error| Error::io(error, path))?;
        let link = path
            .symlink_metadata()
            .map_err(|error| Error::io(error, path))?;
        let metadata = file.metadata().map_err(|error| Error::io(error, path))?;
        if !link.file_type().is_file()
            || !metadata.is_file()
            || link.uid() != uid()
            || link.mode() & 0o077 != 0
            || link.nlink() != 1
            || (link.dev(), link.ino()) != (metadata.dev(), metadata.ino())
        {
            return Err(Error::msg(Code::Permission, "integration.unavailable").at(path));
        }
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(file));
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
            Ok(None)
        } else {
            Err(Error::io(error, path))
        }
    }

    fn remove_desktop_socket(path: &PathBuf, identity: (u64, u64)) {
        if path.symlink_metadata().is_ok_and(|metadata| {
            metadata.file_type().is_socket()
                && metadata.uid() == uid()
                && (metadata.dev(), metadata.ino()) == identity
        }) {
            let _ = fs::remove_file(path);
        }
    }

    pub struct DesktopControl {
        path: PathBuf,
        identity: (u64, u64),
        wake: UnixStream,
        _directory: fs::File,
        stopped: AtomicBool,
    }

    impl DesktopControl {
        pub fn stop(&self) {
            if self.stopped.swap(true, Ordering::AcqRel) {
                return;
            }
            remove_desktop_socket(&self.path, self.identity);
            let _ = (&self.wake).write_all(&[1]);
        }
    }

    impl Drop for DesktopControl {
        fn drop(&mut self) {
            self.stop();
        }
    }

    pub struct DesktopListener {
        listener: UnixListener,
        path: PathBuf,
        identity: (u64, u64),
        wake: UnixStream,
        _directory: fs::File,
        _lock: fs::File,
    }

    impl DesktopListener {
        pub fn try_bind(key: &str) -> Result<Option<(Self, DesktopControl)>> {
            let directory = desktop_directory()?;
            let (socket_name, lock_name) = desktop_names(key);
            let path = desktop_path(&directory, &socket_name);
            let lock_path = desktop_path(&directory, &lock_name);
            let Some(lock) = desktop_lock(&lock_path)? else {
                return Ok(None);
            };
            if let Ok(metadata) = path.symlink_metadata() {
                if !metadata.file_type().is_socket()
                    || metadata.uid() != uid()
                    || metadata.mode() & 0o077 != 0
                {
                    return Err(Error::msg(Code::Permission, "integration.unavailable").at(&path));
                }
                fs::remove_file(&path).map_err(|error| Error::io(error, &path))?;
            }
            let listener = UnixListener::bind(&path).map_err(|error| Error::io(error, &path))?;
            if let Err(error) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)) {
                let _ = fs::remove_file(&path);
                return Err(Error::io(error, &path));
            }
            if let Err(error) = listener.set_nonblocking(true) {
                let _ = fs::remove_file(&path);
                return Err(Error::io(error, &path));
            }
            let metadata = path
                .symlink_metadata()
                .map_err(|error| Error::io(error, &path))?;
            if !metadata.file_type().is_socket()
                || metadata.uid() != uid()
                || metadata.mode() & 0o077 != 0
            {
                let identity = (metadata.dev(), metadata.ino());
                remove_desktop_socket(&path, identity);
                return Err(Error::msg(Code::Permission, "integration.unavailable").at(&path));
            }
            let identity = (metadata.dev(), metadata.ino());
            let (wake, control_wake) =
                UnixStream::pair().map_err(|error| Error::io(error, &path))?;
            let control_directory = directory
                .try_clone()
                .map_err(|error| Error::io(error, &path))?;
            let control_path = desktop_path(&control_directory, &socket_name);
            let endpoint = Self {
                listener,
                path: path.clone(),
                identity,
                wake,
                _directory: directory,
                _lock: lock,
            };
            let control = DesktopControl {
                path: control_path,
                identity,
                wake: control_wake,
                _directory: control_directory,
                stopped: AtomicBool::new(false),
            };
            Ok(Some((endpoint, control)))
        }

        pub fn accept(&mut self) -> Result<Option<Stream>> {
            loop {
                let mut descriptors = [
                    libc::pollfd {
                        fd: self.listener.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: self.wake.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                let result =
                    unsafe { libc::poll(descriptors.as_mut_ptr(), descriptors.len() as _, -1) };
                if result < 0 {
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(Error::io(error, &self.path));
                }
                if descriptors[1].revents != 0 {
                    return Ok(None);
                }
                if descriptors[0].revents & libc::POLLIN != 0 {
                    match self.listener.accept() {
                        Ok((stream, _)) => {
                            if peer(&stream).is_err() {
                                continue;
                            }
                            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
                            stream.set_write_timeout(Some(Duration::from_secs(3)))?;
                            return Ok(Some(stream));
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                        Err(error) => return Err(Error::io(error, &self.path)),
                    }
                }
                if descriptors[0].revents != 0 {
                    return Err(Error::msg(Code::Io, "integration.unavailable").at(&self.path));
                }
            }
        }
    }

    impl Drop for DesktopListener {
        fn drop(&mut self) {
            remove_desktop_socket(&self.path, self.identity);
        }
    }

    pub fn desktop_connect(key: &str) -> Result<Stream> {
        let directory = desktop_directory()?;
        let (socket_name, _) = desktop_names(key);
        let path = desktop_path(&directory, &socket_name);
        if let Ok(metadata) = path.symlink_metadata()
            && (!metadata.file_type().is_socket()
                || metadata.uid() != uid()
                || metadata.mode() & 0o077 != 0)
        {
            return Err(Error::msg(Code::Permission, "integration.unavailable").at(&path));
        }
        let stream = UnixStream::connect(&path).map_err(|error| Error::io(error, &path))?;
        peer(&stream)?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        Ok(stream)
    }
}

#[cfg(feature = "integration")]
pub(super) use desktop_transport::{DesktopControl, DesktopListener, desktop_connect};
