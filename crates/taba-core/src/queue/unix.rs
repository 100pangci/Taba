//! Per-user Linux transport. No archive or scheduling policy lives here.
pub(super) use crate::directories::{runtime_root, state_path};
use crate::{directories::Area, *};
use std::{
    env, fs, io,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};
pub(super) type Stream = UnixStream;

fn uid() -> u32 {
    unsafe { libc::geteuid() }
}
pub(super) fn private(dir: PathBuf) -> Result<PathBuf> {
    Area::State.private(dir)
}
pub(super) fn state() -> Result<PathBuf> {
    private(state_path()?)
}

#[cfg(feature = "integration")]
fn runtime() -> Result<PathBuf> {
    let path = match runtime_root()? {
        Some(root) => root.join("taba"),
        None => PathBuf::from(format!("/tmp/taba-{}", uid())),
    };
    let dir = Area::Runtime.private(path)?;
    Area::Runtime.writable(&dir)?;
    Ok(dir)
}

// Only an existing, verified session root gets a compatibility endpoint.
// New clients always reconnect through the state directory, even after the
// original login directory has disappeared.
fn session_socket(state: &Path, create: bool) -> Result<Option<PathBuf>> {
    let Some(root) = runtime_root()? else {
        return Ok(None);
    };
    let dir = root.join("taba");
    if create {
        Area::Runtime.private(dir.clone())?;
        Area::Runtime.writable(&dir)?;
    } else if !Area::Runtime.inspect(&dir, true)? {
        return Ok(None);
    }
    let hash = sha256_hex(state.as_os_str().as_encoded_bytes());
    Ok(Some(dir.join(format!("v1-{}.sock", &hash[..16]))))
}

// Old workers take LOCK_EX. New workers and foreground clients hold LOCK_SH
// against those workers, with an additional exclusive OFD byte for election.
pub(super) fn compatible(lock: &fs::File, path: &Path) -> Result<()> {
    lock.try_lock_shared().map_err(|e| match e {
        fs::TryLockError::WouldBlock => Error::msg(Code::Conflict, "service.legacy").at(path),
        fs::TryLockError::Error(e) => Area::State.error(path, e.into()),
    })
}

pub(super) fn foreground_lease(state: &Path) -> Result<Option<fs::File>> {
    let dir = state.join("jobs-v1");
    if !Area::State.inspect(&dir, true)? {
        return Ok(None);
    }
    let path = dir.join("lock");
    let lock = match super::journal::open_private(&path, false) {
        Ok(lock) => lock,
        Err(e) if e.code == Code::NotFound => return Ok(None),
        Err(e) => return Err(Area::State.error(&path, e)),
    };
    compatible(&lock, &path)?;
    Ok(Some(lock))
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
fn start(state: &Path, session: bool) -> Result<()> {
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
    // The user manager may have a different HOME or XDG_STATE_HOME.
    // Pass the resolved state root without lossy conversion or expansion.
    service.arg("--expand-environment=no");
    let state_home = state.parent().expect("state has a parent");
    for key in [
        "XDG_STATE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_RUNTIME_DIR",
        "TABA_RAR",
        "HOME",
    ] {
        let mut argument = std::ffi::OsString::from(format!("--setenv={key}="));
        if key == "XDG_STATE_HOME" {
            argument.push(state_home);
        } else if let Some(value) = env::var_os(key) {
            argument.push(value);
        } else {
            service.arg(format!("--property=UnsetEnvironment={key}"));
            continue;
        }
        service.arg(argument);
    }
    if session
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
// Pin the parent and use a short address even for a deep NAS home. Keep the
// original path for diagnostics. The descriptor stays live through unlink.
struct Address {
    path: PathBuf,
    dir: DirGuard,
    area: Area,
}
impl Address {
    fn new(path: PathBuf, area: Area) -> Result<Self> {
        let parent = path.parent().expect("socket parent");
        let dir = DirGuard::take(parent, false).map_err(|e| area.error(parent, e))?;
        Ok(Self { path, dir, area })
    }
    fn short(&self) -> PathBuf {
        self.dir.anchor().join(self.path.file_name().unwrap())
    }
    fn error(&self, e: io::Error) -> Error {
        self.area.error(&self.path, e.into())
    }
    fn socket(&self) -> Result<Option<fs::Metadata>> {
        match self.short().symlink_metadata() {
            Ok(m)
                if m.file_type().is_socket()
                    && m.uid() == uid()
                    && m.mode() & 0o077 == 0
                    && m.nlink() == 1 =>
            {
                Ok(Some(m))
            }
            Ok(_) => Err(self
                .area
                .error(&self.path, Error::msg(Code::Permission, "service.socket"))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(self.error(e)),
        }
    }
    fn connect(&self) -> Result<Option<UnixStream>> {
        if self.socket()?.is_none() {
            return Ok(None);
        }
        match UnixStream::connect(self.short()) {
            Ok(s) => {
                peer(&s).map_err(|e| e.at(&self.path))?;
                Ok(Some(s))
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(self.error(e)),
        }
    }
}

pub(super) fn connect(action: &str) -> Result<UnixStream> {
    let root = state()?;
    let dir = private(root.join("jobs-v1"))?;
    if matches!(action, "submit" | "retry") {
        Area::State.writable(&dir)?;
    }
    let address = Address::new(dir.join("worker.sock"), Area::State)?;
    if let Some(stream) = address.connect()? {
        return Ok(stream);
    }
    Area::State.writable(&dir)?;
    fs::read_dir(&dir).map_err(|e| Area::State.error(&dir, e.into()))?;
    let path = dir.join("lock");
    let lock = super::journal::open_lock(&path).map_err(|e| Area::State.error(&path, e))?;
    if let Err(e) = compatible(&lock, &path) {
        // An older process coordinates targets only inside its own session.
        // Permit inspection on its original authenticated endpoint, never a
        // submission, password, answer, retry or power request.
        if e.code == Code::Conflict
            && matches!(action, "list" | "show" | "status")
            && let Some(socket) = session_socket(&root, false)?
            && let Some(stream) = Address::new(socket, Area::Runtime)?.connect()?
        {
            return Ok(stream);
        }
        return Err(e);
    }
    // Serialize only the launch decision. The worker must be able to acquire
    // its own lifetime lock before the submitting client exits.
    if super::reservation::worker_lock(&lock, true, &path)? {
        if let Some(stream) = address.connect()? {
            return Ok(stream);
        }
        let session = session_socket(&root, true)?;
        if let Some(path) = &session {
            Address::new(path.clone(), Area::Runtime)?.socket()?;
        }
        start(&root, session.is_some())?;
    }
    for _ in 0..100 {
        if let Some(stream) = address.connect()? {
            return Ok(stream);
        }
        thread::sleep(Duration::from_millis(30));
    }
    Err(Error::msg(Code::Io, "service.connect").at(&address.path))
}

struct Endpoint {
    listener: UnixListener,
    address: Address,
    identity: (u64, u64),
}
impl Endpoint {
    fn bind(address: Address) -> Result<Self> {
        let path = address.short();
        if let Some(stale) = address.socket()? {
            // Only the elected worker may reclaim a refused, unchanged socket.
            if address.connect()?.is_some()
                || !address
                    .socket()?
                    .is_some_and(|m| (m.dev(), m.ino()) == (stale.dev(), stale.ino()))
            {
                return Err(Error::option("service.busy").at(&address.path));
            }
            fs::remove_file(&path).map_err(|e| address.error(e))?;
        }
        let listener = UnixListener::bind(&path).map_err(|e| address.error(e))?;
        let meta = path.symlink_metadata().map_err(|e| address.error(e))?;
        let endpoint = Self {
            listener,
            address,
            identity: (meta.dev(), meta.ino()),
        };
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|e| endpoint.address.error(e))?;
        endpoint.listener.set_nonblocking(true)?;
        Ok(endpoint)
    }
    fn accept(&self) -> Result<Option<Stream>> {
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
impl Drop for Endpoint {
    fn drop(&mut self) {
        if self
            .address
            .socket()
            .is_ok_and(|meta| meta.is_some_and(|m| (m.dev(), m.ino()) == self.identity))
        {
            let _ = fs::remove_file(self.address.short());
        }
    }
}

pub(super) struct Listener {
    worker: Endpoint,
    session: Option<Endpoint>,
}
impl Listener {
    pub(super) fn bind() -> Result<Self> {
        let root = state()?;
        let session = session_socket(&root, true)?
            .map(|path| Endpoint::bind(Address::new(path, Area::Runtime)?))
            .transpose()?;
        let worker = Endpoint::bind(Address::new(root.join("jobs-v1/worker.sock"), Area::State)?)?;
        Ok(Self { worker, session })
    }
    pub(super) fn accept(&mut self) -> Result<Option<Stream>> {
        match self.worker.accept()? {
            None if let Some(other) = &self.session => other.accept(),
            stream => Ok(stream),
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
        let path = Area::Runtime.private(runtime()?.join("integration"))?;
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
