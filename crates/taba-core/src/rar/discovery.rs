use super::*;
use std::sync::Mutex;

#[cfg(target_os = "linux")]
use std::os::{
    fd::OwnedFd,
    unix::{fs::MetadataExt, net::UnixStream, process::CommandExt},
};

/// 引擎程序的身份。探测前后必须一致，避免执行被替换的程序。
#[derive(Clone, Debug, PartialEq)]
struct Identity(u64, u64, u64, i64, i64);

#[cfg(target_os = "linux")]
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

#[cfg(windows)]
fn identity(file: &File) -> Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(Error::io(
            std::io::Error::last_os_error(),
            crate::Language::Chinese.text("discovery.engine"),
        ));
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    let size = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
    let written = (i64::from(info.ftLastWriteTime.dwHighDateTime) << 32)
        | i64::from(info.ftLastWriteTime.dwLowDateTime);
    Ok(Identity(
        u64::from(info.dwVolumeSerialNumber),
        index,
        size,
        written,
        0,
    ))
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Features {
    version: String,
    pub solid: bool,
    pub recovery: bool,
    pub volumes: bool,
    pub dictionary: bool,
    pub threads: bool,
    pub headers: bool,
    pub password: bool,
    pub repair: bool,
    pub reconstruct: bool,
    pub reconstruct_multiple: bool,
    pub recovery_volumes: bool,
    pub sfx: bool,
    pub sfx_reason: Option<&'static str>,
    sfx_switch: bool,
    licensed: bool,
}

struct Cached {
    identity: Identity,
    path: PathBuf,
    source: Origin,
    features: Features,
}
static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

struct Budget<'a> {
    control: &'a Control,
    deadline: Instant,
    timed_out: std::cell::Cell<bool>,
}
impl Budget<'_> {
    fn check(&self, start: Instant, bytes: usize) -> Result<()> {
        self.control.check()?;
        if Instant::now() >= self.deadline || start.elapsed() >= Duration::from_secs(8) {
            self.timed_out.set(true);
            return Err(Error::msg(Code::Limit, "discovery.timeout"));
        }
        if bytes > 128 * 1024 {
            return Err(Error::msg(Code::Limit, "discovery.flood"));
        }
        Ok(())
    }
}

pub(super) struct Engine {
    pub path: PathBuf,
    requested: PathBuf,
    pub file: File,
    source: Origin,
    pub features: Features,
    identity: Identity,
}

/// Kept in the UI process only. A later menu must not bind old capabilities
/// to whatever executable now lives at the same path.
#[derive(Clone, PartialEq)]
pub struct ProbeIdentity {
    path: PathBuf,
    requested: PathBuf,
    source: Origin,
    identity: Identity,
}

impl ProbeIdentity {
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Validate the selected installation and its permissions, without
    /// executing it. Only used on activation and form submission.
    pub fn current(&self) -> bool {
        if !candidates()
            .iter()
            .any(|(p, source)| p == &self.requested && *source == self.source)
        {
            return false;
        }
        let explicit = self.source.explicit();
        trusted(&self.requested, explicit).is_ok_and(|(path, file)| {
            path == self.path && identity(&file).is_ok_and(|id| id == self.identity)
        })
    }
}

impl Engine {
    /// 引擎程序在探测之后被替换时立即停止，不再执行。
    pub(super) fn unchanged(&self) -> Result<()> {
        let expected = ProbeIdentity {
            path: self.path.clone(),
            requested: self.requested.clone(),
            source: self.source,
            identity: self.identity.clone(),
        };
        if identity(&self.file)? != self.identity || !expected.current() {
            return Err(Error::msg(Code::Changed, "discovery.changed").at(&self.path));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn program_name() -> &'static str {
    "rar"
}

#[cfg(windows)]
fn program_name() -> &'static str {
    "rar.exe"
}

/// 受管理员管理的安装目录。只有这些目录里的程序会被自动执行。
#[cfg(target_os = "linux")]
fn system_dirs() -> Vec<PathBuf> {
    ["/usr/local/bin", "/usr/bin", "/opt/rar"]
        .iter()
        .map(|d| Path::new(d).join("rar"))
        .collect()
}

#[cfg(windows)]
fn system_dirs() -> Vec<PathBuf> {
    let mut out = vec![];
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Registry::*;
    let key: Vec<u16> = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\WinRAR.exe"
        .encode_utf16()
        .chain([0])
        .collect();
    for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let mut text = vec![0u16; 32768];
        let mut bytes = (text.len() * 2) as u32;
        // 仅读取 App Paths 的默认字符串，不执行 WinRAR.exe 或解释命令行。
        let status = unsafe {
            RegGetValueW(
                hive,
                key.as_ptr(),
                std::ptr::null(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                text.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status == 0
            && let Some(end) = text.iter().position(|v| *v == 0)
        {
            let path = PathBuf::from(std::ffi::OsString::from_wide(&text[..end]));
            if path.is_absolute() {
                out.push(path.with_file_name("Rar.exe"));
            }
        }
    }
    for key in ["ProgramFiles", "ProgramFiles(x86)"] {
        let Some(base) = env::var_os(key) else {
            continue;
        };
        let base = PathBuf::from(base);
        if !base.is_absolute() {
            continue;
        }
        out.push(base.join("RARLab").join("RAR").join("rar.exe"));
        out.push(base.join("WinRAR").join("rar.exe"));
    }
    out
}

/// Windows 上自动探测只接受受管理员管理的安装目录。
#[cfg(windows)]
fn trusted_root(path: &Path) -> bool {
    for key in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "SystemRoot",
    ] {
        let Some(base) = env::var_os(key) else {
            continue;
        };
        let base = PathBuf::from(base);
        if !base.is_absolute() {
            continue;
        }
        if path.starts_with(&base) {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    Config,
    Environment,
    SearchPath,
    System,
}
impl Origin {
    fn explicit(self) -> bool {
        matches!(self, Self::Config | Self::Environment)
    }
    fn id(self) -> &'static str {
        match self {
            Self::Config => "settings.engine_group",
            Self::System => "discovery.system",
            Self::Environment => "TABA_RAR",
            Self::SearchPath => "PATH",
        }
    }
}
fn candidates() -> Vec<(PathBuf, Origin)> {
    if let Some(p) = env::var_os("TABA_RAR") {
        return vec![(p.into(), Origin::Environment)];
    }
    if let Some(p) = configured() {
        return vec![(p, Origin::Config)];
    }
    let mut paths: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .map(|p| (p.join(program_name()), Origin::SearchPath))
        .collect();
    paths.extend(system_dirs().into_iter().map(|p| (p, Origin::System)));
    paths
}

// 逐段解析链接。自动搜索只信任管理员所有的安装目录。
#[cfg(target_os = "linux")]
fn trusted(path: &Path, _explicit: bool) -> Result<(PathBuf, File)> {
    use std::path::Component;
    let reject = || Error::msg(Code::UnsafePath, "discovery.owner").at(path);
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

/// Windows 上只接受普通文件，且不是重解析点。自动探测限定在受管理员管理的
/// 安装目录；设置或环境变量指定的路径由用户自行负责。
#[cfg(windows)]
fn trusted(path: &Path, explicit: bool) -> Result<(PathBuf, File)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    let reject = |id| Error::msg(Code::UnsafePath, id).at(path);
    if !path.is_absolute() {
        return Err(reject("discovery.absolute"));
    }
    if !path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("rar.exe"))
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(reject("discovery.official"));
    }
    let meta = fs::symlink_metadata(path).map_err(|e| Error::io(e, path))?;
    if !meta.is_file() || reparse(&meta) {
        return Err(reject("discovery.regular"));
    }
    if !explicit && !trusted_root(path) {
        return Err(reject("discovery.managed"));
    }
    if !explicit {
        for ancestor in path.ancestors().skip(1) {
            if reparse(&fs::symlink_metadata(ancestor)?) {
                return Err(reject("discovery.reparse"));
            }
        }
    }
    let (_, stamp) = crate::stamped_metadata(path)?;
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| Error::io(e, path))?;
    if crate::file_identity(&file, path)? != stamp.id {
        return Err(reject("discovery.check"));
    }
    Ok((path.to_owned(), file))
}

#[cfg(target_os = "linux")]
fn run(budget: &Budget, program: &Path, dir: &Path, args: &[&str]) -> Result<String> {
    budget.check(Instant::now(), 0)?;
    let (mut rx, tx) = UnixStream::pair()?;
    rx.set_nonblocking(true)?;
    let mut cmd = Command::new(program);
    cmd.arg0("rar")
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("LC_ALL", "C.UTF-8")
        .env("HOME", dir)
        .stdin(Stdio::null())
        .stdout(OwnedFd::from(tx.try_clone()?))
        .stderr(OwnedFd::from(tx));
    let parent = std::process::id() as libc::pid_t;
    unsafe {
        cmd.pre_exec(move || {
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
            Ok(())
        });
    }
    let mut child = Process::spawn(cmd, program)?;
    let start = Instant::now();
    let mut data = vec![];
    let mut b = [0; 8192];
    let mut eof = false;
    let mut exit = None;
    loop {
        budget.check(start, data.len())?;
        // A descendant may still hold the socket after the leader exits.
        if exit.is_none() {
            exit = child.try_wait()?;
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
        if eof && let Some(status) = exit {
            if !status.success() && args[0] != "-?" {
                return Err(Error::option("discovery.sample"));
            }
            return Ok(String::from_utf8_lossy(&data).into_owned());
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Windows 上把标准输出与标准错误合并读取，限时结束，避免探测挂死。
#[cfg(windows)]
fn run(budget: &Budget, program: &Path, dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(dir)
        .env_clear()
        .env("LC_ALL", "C.UTF-8")
        .env("HOME", dir)
        .env("TEMP", dir)
        .env("TMP", dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(root) = env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    budget.check(Instant::now(), 0)?;
    let mut child = Process::spawn(cmd, program)?;
    let (tx, rx) = std::sync::mpsc::sync_channel(4);
    fn collect<T: Read + Send + 'static>(
        stream: Option<T>,
        tx: std::sync::mpsc::SyncSender<io::Result<Vec<u8>>>,
    ) {
        if let Some(mut stream) = stream {
            thread::spawn(move || {
                let mut buf = [0; 8192];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if tx.send(Ok(buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            break;
                        }
                    }
                }
            });
        }
    }
    collect(child.stdout(), tx.clone());
    collect(child.stderr(), tx);
    let start = Instant::now();
    let mut data = Vec::new();
    loop {
        budget.check(start, data.len())?;
        match rx.recv_timeout(Duration::from_millis(5)) {
            Ok(chunk) => data.extend(chunk?),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(status) = child.try_wait()? {
                    if !status.success() && args[0] != "-?" {
                        return Err(Error::option("discovery.sample"));
                    }
                    return Ok(String::from_utf8_lossy(&data).into_owned());
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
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
                .is_some_and(|v| v.split(['[', '<', '=']).next() == Some(key))
        })
    };
    if banner.next() != Some("RAR") || !help.contains("Roshal") || !has("a") || !has("t") {
        return Err(Error::option("discovery.commands"));
    }
    let version = banner
        .next()
        .filter(|v| {
            v.starts_with(|c: char| c.is_ascii_digit())
                && v.len() <= 32
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".-,".contains(c))
        })
        .unwrap_or_else(|| crate::Language::Chinese.text("form.unknown"))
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
        repair: has("r"),
        reconstruct: has("rc"),
        reconstruct_multiple: false,
        recovery_volumes: has("rv"),
        volumes: help.lines().any(|l| l.trim_start().starts_with("v<")),
        dictionary: has("md"),
        threads: has("mt"),
        sfx: false,
        sfx_reason: Some("rar.sfx_license"),
        sfx_switch: has("sfx"),
        licensed: help
            .lines()
            .any(|line| line.trim_start().starts_with("Registered to ")),
    })
}

fn probe_option(
    budget: &Budget,
    program: &Path,
    root: &Path,
    name: &str,
    switch: &str,
) -> Result<()> {
    let dir = root.join(name);
    fs::create_dir(&dir)?;
    let payload = b"Taba RAR option probe";
    fs::write(dir.join("probe.txt"), payload)?;
    let args = [
        "a",
        "-cfg-",
        "-@",
        "-m3",
        "-idq",
        "-o-",
        switch,
        "--",
        "probe.rar",
        "probe.txt",
    ];
    run(budget, program, &dir, &args)?;
    run(
        budget,
        program,
        &dir,
        &["t", "-cfg-", "-idq", "--", "probe.rar"],
    )?;
    let archive = list(&dir.join("probe.rar"), None, budget.control)?;
    if archive.entries.len() != 1
        || preview_entry(&archive, "probe.txt", None, budget.control)?.text
            != String::from_utf8_lossy(payload)
    {
        return Err(Error::option("discovery.readback"));
    }
    Ok(())
}

fn sfx_module(path: &Path) -> bool {
    let mut candidates = Vec::new();
    if let Some(parent) = path.parent() {
        candidates.push(parent.join("default.sfx"));
    }
    #[cfg(unix)]
    {
        candidates.push(PathBuf::from("/usr/lib/default.sfx"));
        candidates.push(PathBuf::from("/usr/local/lib/default.sfx"));
    }
    candidates.iter().any(|candidate| {
        fs::symlink_metadata(candidate)
            .ok()
            .is_some_and(|meta| meta.is_file() && !reparse(&meta) && meta.len() > 0)
    })
}

fn probe_sfx(budget: &Budget, program: &Path, root: &Path) -> Result<()> {
    let dir = root.join("sfx-probe");
    fs::create_dir(&dir)?;
    let payload = "Taba RAR SFX probe";
    let name = if cfg!(windows) {
        "probe.exe"
    } else {
        "probe.sfx"
    };
    fs::write(dir.join("probe.txt"), payload)?;
    run(
        budget,
        program,
        &dir,
        &[
            "a",
            "-cfg-",
            "-@",
            "-m0",
            "-idq",
            "-o-",
            "-sfx",
            "--",
            name,
            "probe.txt",
        ],
    )?;
    let path = dir.join(name);
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || reparse(&meta) || meta.len() == 0 {
        return Err(Error::option("discovery.readback"));
    }
    run(budget, program, &dir, &["t", "-cfg-", "-idq", "--", name])?;
    let archive = list(&path, None, budget.control)?;
    if archive.entries.len() != 1
        || preview_entry(&archive, "probe.txt", None, budget.control)?.text != payload
    {
        return Err(Error::option("discovery.readback"));
    }
    Ok(())
}

fn probe_recovery_volumes(budget: &Budget, program: &Path, root: &Path) -> Result<()> {
    let dir = root.join("recovery-volumes");
    fs::create_dir(&dir)?;
    fs::write(dir.join("input.bin"), vec![0x5a; 201_000])?;
    run(
        budget,
        program,
        &dir,
        &[
            "a",
            "-cfg-",
            "-@",
            "-m0",
            "-idq",
            "-o-",
            "-v64k",
            "-rv1",
            "--",
            "vol.rar",
            "input.bin",
        ],
    )?;
    let data = (1..=4).all(|index| {
        fs::symlink_metadata(dir.join(format!("vol.part{index}.rar")))
            .ok()
            .is_some_and(|meta| meta.is_file() && !reparse(&meta) && meta.len() > 0)
    });
    let recovery = fs::symlink_metadata(dir.join("vol.part1.rev"))
        .ok()
        .is_some_and(|meta| meta.is_file() && !reparse(&meta) && meta.len() > 0);
    if !data || !recovery {
        return Err(Error::option("discovery.readback"));
    }
    Ok(())
}

/// A successful return from rc does not prove that any files were
/// reconstructed. Exercise the two capabilities separately and compare each
/// generated byte in a bounded, known fixture. Never pass a password here.
fn probe_reconstruction(
    budget: &Budget,
    program: &Path,
    root: &Path,
    missing: &[usize],
) -> Result<()> {
    let dir = root.join(format!("recovery-{}", missing.len()));
    fs::create_dir(&dir)?;
    fs::write(dir.join("input.bin"), vec![0x5a; 201_000])?;
    let recovery = if missing.len() == 1 { "-rv1" } else { "-rv2" };
    run(
        budget,
        program,
        &dir,
        &[
            "a",
            "-cfg-",
            "-@",
            "-m0",
            "-idq",
            "-o-",
            "-v64k",
            recovery,
            "--",
            "vol.rar",
            "input.bin",
        ],
    )?;
    let paths = (1..=4)
        .map(|i| dir.join(format!("vol.part{i}.rar")))
        .collect::<Vec<_>>();
    let read = |p: &PathBuf| -> Result<Vec<u8>> {
        let before = stamp(p)?;
        if before.size == 0 || before.size > 65536 {
            return Err(Error::option("discovery.readback"));
        }
        let mut b = vec![0; before.size as usize];
        open_snapshot(p, &before)?.read_exact(&mut b)?;
        Ok(b)
    };
    let expected = paths.iter().map(read).collect::<Result<Vec<_>>>()?;
    for &index in missing {
        fs::remove_file(&paths[index])?;
    }
    run(
        budget,
        program,
        &dir,
        &[
            "rc",
            "-cfg-",
            "-@",
            "-idq",
            "-p-",
            "-o-",
            "--",
            "vol.part1.rev",
        ],
    )?;
    for (path, before) in paths.iter().zip(expected) {
        if read(path)? != before {
            return Err(Error::option("discovery.readback"));
        }
    }
    let archive = list(&paths[0], None, budget.control)?;
    if archive.parts.len() != 4 || archive.entries.len() != 1 || archive.warnings != 0 {
        return Err(Error::option("discovery.readback"));
    }
    test(&archive, None, budget.control)
}

fn inspect(
    file: &File,
    path: &Path,
    source: Origin,
    force: bool,
    budget: &Budget,
) -> Result<Features> {
    let id = identity(file)?;
    if !force
        && let Some(before) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && before.identity == id
        && before.path == path
        && before.source == source
    {
        return Ok(before.features.clone());
    }
    let program = &program_path(file, path);
    #[allow(unused_mut)]
    let mut builder = tempfile::Builder::new();
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(PermissionsExt::from_mode(0o700));
    }
    let tmp = builder.tempdir()?;
    let dir = tmp.path();
    let help = run(budget, program, dir, &["-?"])?;
    let mut features = parse(&help)?;
    let payload = "Taba RAR probe";
    fs::write(dir.join("probe.txt"), payload)?;
    run(
        budget,
        program,
        dir,
        &["a", "-cfg-", "-@", "-o-", "--", "probe.rar", "probe.txt"],
    )?;
    run(budget, program, dir, &["t", "-cfg-", "--", "probe.rar"])?;
    let c = budget.control;
    let a = list(&dir.join("probe.rar"), None, c)?;
    if !matches!(a.format, Format::Rar | Format::Rar5)
        || a.entries.len() != 1
        || preview_entry(&a, "probe.txt", None, c)?.text != payload
        || identity(file)? != id
    {
        return Err(Error::option("discovery.readback"));
    }
    if features.dictionary {
        features.dictionary = probe_option(budget, program, dir, "dictionary", "-md128k").is_ok();
        budget.check(Instant::now(), 0)?;
    }
    if features.threads {
        features.threads = probe_option(budget, program, dir, "threads", "-mt1").is_ok();
        budget.check(Instant::now(), 0)?;
    }
    if features.recovery_volumes {
        features.recovery_volumes = probe_recovery_volumes(budget, program, dir).is_ok();
        budget.check(Instant::now(), 0)?;
    }
    if features.reconstruct {
        let exercise = |missing: &[usize]| -> Result<bool> {
            let ok = probe_reconstruction(budget, program, dir, missing).is_ok();
            budget.check(Instant::now(), 0)?;
            Ok(ok)
        };
        features.reconstruct = exercise(&[1])?;
        features.reconstruct_multiple = exercise(&[0, 3])?;
    }
    features.sfx_reason = if !features.sfx_switch {
        Some("rar.sfx_switch")
    } else if help.contains("Trial version") {
        Some("rar.sfx_trial")
    } else if !features.licensed {
        Some("rar.sfx_license")
    } else if !sfx_module(path) {
        Some("rar.sfx_module")
    } else if probe_sfx(budget, program, dir).is_ok() {
        features.sfx = true;
        None
    } else {
        Some("rar.sfx_probe")
    };
    budget.check(Instant::now(), 0)?;
    // 帮助声明不等于已验证的安全输入通道。Windows 暂不接受外部 RAR 口令。
    #[cfg(windows)]
    let features = Features {
        password: false,
        headers: false,
        ..features
    };
    budget.check(Instant::now(), 0)?;
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Cached {
        identity: id,
        path: path.to_owned(),
        source,
        features: features.clone(),
    });
    Ok(features)
}

/// 探测时执行的就是这一个打开句柄。Windows 上按路径执行，
/// 执行前后都要核对程序身份。
pub(super) fn program_path(file: &File, path: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let _ = path;
        PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
    }
    #[cfg(windows)]
    {
        let _ = file;
        path.to_owned()
    }
}

pub(super) fn locate(force: bool) -> Result<Engine> {
    locate_with(force, &Control::default(), &mut "failed")
}
pub(super) fn locate_with(
    force: bool,
    control: &Control,
    state: &mut &'static str,
) -> Result<Engine> {
    let budget = Budget {
        control,
        timed_out: std::cell::Cell::new(false),
        deadline: Instant::now() + Duration::from_secs(15),
    };
    let mut problem = None;
    for (p, source) in candidates() {
        if let Err(e) = budget.check(Instant::now(), 0) {
            if budget.timed_out.get() {
                *state = "timeout";
            }
            return Err(e);
        }
        let explicit = source.explicit();
        let (path, file) = match trusted(&p, explicit) {
            Ok(pair) => pair,
            Err(e) if explicit => {
                *state = "invalid_path";
                return Err(Error::localized(
                    e.code,
                    "rar.path_invalid",
                    [("path", p.display().to_string())],
                )
                .label("source", source.id())
                .caused_by(e));
            }
            Err(_) => continue,
        };
        match inspect(&file, &path, source, force, &budget) {
            Ok(features) => {
                let identity = identity(&file)?;
                return Ok(Engine {
                    path,
                    requested: p,
                    file,
                    source,
                    features,
                    identity,
                });
            }
            Err(e) => {
                if budget.timed_out.get() {
                    *state = "timeout";
                    return Err(e);
                }
                problem = Some(
                    Error::localized(
                        e.code,
                        "rar.path_issue",
                        [("path", path.display().to_string())],
                    )
                    .label("source", source.id())
                    .caused_by(e),
                );
            }
        }
    }
    Err(problem.unwrap_or_else(|| {
        *state = "not_found";
        Error::msg(Code::NotFound, "rar.missing")
    }))
}

pub fn probe() -> Value {
    probe_with(&Control::default(), true)
}
pub fn probe_with(control: &Control, force: bool) -> Value {
    probe_snapshot(control, force).0
}

pub fn probe_snapshot(control: &Control, force: bool) -> (Value, Option<ProbeIdentity>) {
    let probe = probe_info(control, force);
    (probe.value, probe.identity)
}

/// Additional presentation metadata never enters the JSON protocol.
pub struct ProbeInfo {
    pub value: Value,
    pub identity: Option<ProbeIdentity>,
    pub source_id: Option<&'static str>,
    pub error: Option<Error>,
}
impl From<(Value, Option<ProbeIdentity>)> for ProbeInfo {
    fn from((value, identity): (Value, Option<ProbeIdentity>)) -> Self {
        Self {
            value,
            identity,
            source_id: None,
            error: None,
        }
    }
}
pub fn probe_info(control: &Control, force: bool) -> ProbeInfo {
    let mut state = "failed";
    match locate_with(force, control, &mut state) {
        Ok(e) => {
            let f = e.features;
            let value = json!({"state":"available","path":e.path,"source":crate::Language::Chinese.text(e.source.id()),"available":true,"version":f.version,"official":false,"message":crate::Language::Chinese.text("rar.message"),"create":true,"volumes":f.volumes,"recovery_record":f.recovery,"solid":f.solid,"dictionary":f.dictionary,"threads":f.threads,"encrypt_names":f.headers,"password":f.password,"repair":f.repair,"reconstruct_one":f.reconstruct,"reconstruct_multiple":f.reconstruct_multiple,"recovery_volumes":f.recovery_volumes,"sfx":f.sfx,"sfx_reason":f.sfx_reason,"delete":false});
            ProbeInfo {
                value,
                source_id: Some(e.source.id()),
                error: None,
                identity: Some(ProbeIdentity {
                    path: e.path,
                    requested: e.requested,
                    source: e.source,
                    identity: e.identity,
                }),
            }
        }
        Err(e) => ProbeInfo {
            value: json!({"state":state,"available":false,"create":false,"official":false,"error":e.code,"message":e.message}),
            identity: None,
            source_id: None,
            error: Some(e),
        },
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
        assert!(trusted(&p, false).is_err());
        assert!(trusted(Path::new("rar"), false).is_err());
    }
    #[test]
    fn banner_variants() {
        for (v, expected) in [("10.2.42", "10.2.42"), ("版", "未知")] {
            let s = format!(
                "  RAR    {v}   Alexander Roshal\n a 添加\n t 测试\n hp[密码] 加密\n mt<threads> 设置线程数"
            );
            let f = parse(&s).unwrap();
            assert_eq!(f.version, expected);
            assert!(f.headers);
            assert!(f.threads);
            assert!(!f.solid);
            assert!(parse(&s.replace("RAR", "UNRAR")).is_err());
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn probe_bounds_inherited_sockets_flood_and_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    for script in [
        "sleep 15 & exit 0",
        "yes flood & wait",
        "sleep 15 & wait",
        "trap '' TERM; sleep 15 & wait",
    ] {
        let control = Control::default();
        let start = Instant::now();
        let timeout = script.starts_with("trap");
        let budget = Budget {
            control: &control,
            deadline: start
                + if timeout {
                    Duration::from_millis(150)
                } else {
                    Duration::from_secs(2)
                },
            timed_out: false.into(),
        };
        let trigger = control.clone();
        let cancel = script.starts_with("sleep") && script.ends_with("wait");
        let worker = cancel.then(|| {
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(100));
                trigger.cancel();
            })
        });
        let result = run(&budget, Path::new("/bin/sh"), dir.path(), &["-c", script]);
        if let Some(h) = worker {
            h.join().unwrap();
        }
        assert_eq!(result.is_ok(), script.ends_with("exit 0"));
        assert_eq!(budget.timed_out.get(), timeout);
        if cancel {
            assert_eq!(result.unwrap_err().code, Code::Cancelled);
        } else if timeout || script.starts_with("yes") {
            assert_eq!(result.unwrap_err().code, Code::Limit);
        }
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
