use super::*;
#[cfg(feature = "integration")]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle, process::CommandExt},
    process::{Command, Stdio},
    ptr, slice, thread,
    time::Duration,
};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_DWORD, RRF_RT_REG_DWORD, RegGetValueW,
};
#[cfg(feature = "integration")]
use windows_sys::Win32::System::StationsAndDesktops::{
    GetProcessWindowStation, GetThreadDesktop, GetUserObjectInformationW, UOI_NAME,
};
#[cfg(feature = "integration")]
use windows_sys::Win32::{
    Foundation::ERROR_ACCESS_DENIED,
    System::Threading::{SetEvent, WaitForMultipleObjects},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND,
        ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
        ERROR_PIPE_NOT_CONNECTED, GENERIC_ALL, GENERIC_EXECUTE, GENERIC_READ, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SE_FILE_OBJECT,
        },
        CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, EqualSid, GetAclInformation,
        GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetTokenInformation,
        INHERIT_ONLY_ACE, INHERITED_ACE, IsValidAcl, IsValidSid, NO_PROPAGATE_INHERIT_ACE,
        OBJECT_INHERIT_ACE, OWNER_SECURITY_INFORMATION, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES,
        TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        CreateDirectoryW, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_FIRST_PIPE_INSTANCE,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_OVERLAPPED, FILE_GENERIC_EXECUTE,
        FILE_GENERIC_READ, FILE_READ_ATTRIBUTES, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, READ_CONTROL,
        ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
            GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
        },
        Threading::{
            CREATE_NO_WINDOW, CreateEventW, GetCurrentProcess, OpenProcess, OpenProcessToken,
            PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
        },
    },
};
#[cfg(test)]
use windows_sys::Win32::{
    Security::{
        Authorization::SetSecurityInfo, PROTECTED_DACL_SECURITY_INFORMATION,
        UNPROTECTED_DACL_SECURITY_INFORMATION,
    },
    Storage::FileSystem::WRITE_DAC,
};

const MAX_IO: usize = 64 * 1024;
const IO_TIMEOUT_MS: u32 = 4_000;
#[cfg(feature = "integration")]
const DESKTOP_IO_TIMEOUT_MS: u32 = 3_000;
const PIPE_ATTEMPTS: usize = 100;

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct Sid {
    _storage: Vec<usize>,
    value: windows_sys::Win32::Security::PSID,
}

fn sid_text(value: windows_sys::Win32::Security::PSID) -> io::Result<String> {
    let mut text = ptr::null_mut();
    if value.is_null() || unsafe { IsValidSid(value) } == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid user SID",
        ));
    }
    if unsafe { ConvertSidToStringSidW(value, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = unsafe {
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(slice::from_raw_parts(text, len))
    };
    unsafe {
        LocalFree(text.cast());
    }
    Ok(result)
}

impl Sid {
    fn text(&self) -> io::Result<String> {
        sid_text(self.value)
    }

    fn same_as(&self, other: &Sid) -> bool {
        unsafe { EqualSid(self.value, other.value) != 0 }
    }
}

fn token_sid(token: HANDLE) -> io::Result<Sid> {
    let mut bytes = 0;
    unsafe {
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut bytes);
    }
    if bytes == 0 {
        return Err(io::Error::last_os_error());
    }
    let words = (bytes as usize).div_ceil(std::mem::size_of::<usize>());
    let mut storage = vec![0usize; words];
    if unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            storage.as_mut_ptr().cast(),
            bytes,
            &mut bytes,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let value = unsafe { (*(storage.as_ptr().cast::<TOKEN_USER>())).User.Sid };
    if value.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "missing process user SID",
        ));
    }
    Ok(Sid {
        _storage: storage,
        value,
    })
}

fn process_sid(process: HANDLE) -> io::Result<Sid> {
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = Handle(token);
    token_sid(token.0)
}

fn current_sid() -> io::Result<Sid> {
    process_sid(unsafe { GetCurrentProcess() })
}

fn sid_for_process(pid: u32) -> io::Result<Sid> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    let process = Handle(process);
    process_sid(process.0)
}

fn check_process_sid(pipe: HANDLE, server: bool, expected: &Sid) -> io::Result<()> {
    let mut pid = 0;
    let ok = unsafe {
        if server {
            GetNamedPipeServerProcessId(pipe, &mut pid)
        } else {
            GetNamedPipeClientProcessId(pipe, &mut pid)
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let actual = sid_for_process(pid)?;
    if !expected.same_as(&actual) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "named pipe peer SID mismatch",
        ));
    }
    Ok(())
}

struct SecurityDescriptor(windows_sys::Win32::Security::PSECURITY_DESCRIPTOR);

impl SecurityDescriptor {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let wide = sddl.encode_utf16().chain([0]).collect::<Vec<_>>();
        let mut descriptor = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                1,
                &mut descriptor,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }

    fn for_pipe(sid: &Sid) -> io::Result<Self> {
        Self::from_sddl(&format!("D:P(A;;GA;;;{})", sid.text()?))
    }

    fn for_jobs_directory(sid: &Sid) -> io::Result<Self> {
        let sid = sid.text()?;
        Self::from_sddl(&format!("O:{sid}D:P(A;OICI;GA;;;{sid})"))
    }

    fn dacl(&self) -> io::Result<ptr::NonNull<ACL>> {
        let mut present = 0;
        let mut defaulted = 0;
        let mut acl = std::mem::MaybeUninit::uninit();
        // SAFETY: the output pointer is defined only on success with a present DACL.
        if unsafe {
            GetSecurityDescriptorDacl(self.0, &mut present, acl.as_mut_ptr(), &mut defaulted)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if present == 0 {
            return Err(invalid_dacl());
        }
        let acl = ptr::NonNull::new(unsafe { acl.assume_init() }).ok_or_else(invalid_dacl)?;
        if unsafe { IsValidAcl(acl.as_ptr()) } == 0 {
            return Err(invalid_dacl());
        }
        Ok(acl)
    }

    fn acl_bytes(&self) -> io::Result<(&[u8], u32)> {
        let acl = self.dacl()?;
        let mut info = ACL_SIZE_INFORMATION::default();
        if unsafe {
            GetAclInformation(
                acl.as_ptr(),
                (&raw mut info).cast(),
                std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let size = info.AclBytesInUse as usize;
        if !(std::mem::size_of::<ACL>()..=u16::MAX as usize).contains(&size) {
            return Err(invalid_dacl());
        }
        // SAFETY: this valid DACL belongs to the live descriptor. The OS
        // reports the initialized prefix including ACL, excluding unused space.
        let bytes = unsafe { slice::from_raw_parts(acl.as_ptr().cast::<u8>(), size) };
        Ok((bytes, info.AceCount))
    }
}

fn invalid_dacl() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "untrusted directory DACL")
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0.cast());
        }
    }
}

struct DirectorySecurity {
    descriptor: SecurityDescriptor,
    owner: String,
    dacl_protected: bool,
}

fn directory_security(handle: HANDLE) -> io::Result<DirectorySecurity> {
    let mut owner = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        if !descriptor.is_null() {
            unsafe {
                LocalFree(descriptor.cast());
            }
        }
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    if descriptor.is_null() {
        return Err(invalid_dacl());
    }
    let descriptor = SecurityDescriptor(descriptor);
    let mut control = 0u16;
    let mut revision = 0u32;
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(DirectorySecurity {
        descriptor,
        owner: sid_text(owner)?,
        dacl_protected: control & SE_DACL_PROTECTED != 0,
    })
}

impl DirectorySecurity {
    fn entries(&self) -> io::Result<Vec<windows_acl::Entry<'_>>> {
        let (bytes, count) = self.descriptor.acl_bytes()?;
        windows_acl::entries(&bytes[std::mem::size_of::<ACL>()..], count)
    }
}

fn validate_jobs_dacl(security: &DirectorySecurity, sid: &Sid) -> io::Result<()> {
    let entries = security.entries()?;
    let [ace] = entries.as_slice() else {
        return Err(invalid_dacl());
    };
    let file_all_access = windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
    if !security.dacl_protected
        || !ace.allow
        || ace.flags != (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE) as u8
        || (ace.mask != GENERIC_ALL && ace.mask != file_all_access)
        || sid_text(ace.sid.as_ptr().cast_mut().cast())? != sid.text()?
    {
        return Err(invalid_dacl());
    }
    Ok(())
}

fn validate_taba_dacl(security: &DirectorySecurity, sid: &Sid) -> io::Result<()> {
    let known_flags = (OBJECT_INHERIT_ACE
        | CONTAINER_INHERIT_ACE
        | NO_PROPAGATE_INHERIT_ACE
        | INHERIT_ONLY_ACE
        | INHERITED_ACE) as u8;
    let read_access = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE | GENERIC_READ | GENERIC_EXECUTE;
    let user = sid.text()?;
    for ace in security.entries()? {
        if ace.flags & !known_flags != 0 {
            return Err(invalid_dacl());
        }
        if !ace.allow || ace.mask & !read_access == 0 {
            continue;
        }
        let text = sid_text(ace.sid.as_ptr().cast_mut().cast())?;
        let trusted = text == user
            || matches!(text.as_str(), "S-1-5-18" | "S-1-5-32-544")
            || (text == "S-1-3-0" && ace.flags & INHERIT_ONLY_ACE as u8 != 0);
        if !trusted {
            return Err(invalid_dacl());
        }
    }
    Ok(())
}

fn open_directory(path: &Path, access: u32) -> io::Result<File> {
    File::options()
        .access_mode(access)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

fn ensure_directory_path(path: &Path) -> Result<()> {
    use std::path::Component;

    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(Error::option("service.absolute"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| Error::option("service.absolute"))?;
    for ancestor in parent.ancestors() {
        let (metadata, _) = crate::stamped_metadata(ancestor)?;
        if !metadata.is_dir() || crate::reparse(&metadata) {
            return Err(Error::msg(Code::Permission, "service.permissions").at(ancestor));
        }
    }
    Ok(())
}

fn create_directory(path: &Path, attributes: *const SECURITY_ATTRIBUTES) -> io::Result<bool> {
    let wide = crate::win_path(path);
    if unsafe { CreateDirectoryW(wide.as_ptr(), attributes) } != 0 {
        return Ok(true);
    }
    let error = unsafe { GetLastError() };
    if error == ERROR_ALREADY_EXISTS {
        Ok(false)
    } else {
        Err(io::Error::from_raw_os_error(error as i32))
    }
}

fn check_directory_handle(file: &File, path: &Path) -> Result<()> {
    let metadata = file.metadata().map_err(|e| Error::io(e, path))?;
    if !metadata.is_dir() || crate::reparse(&metadata) {
        return Err(Error::msg(Code::Permission, "service.permissions").at(path));
    }
    Ok(())
}

fn ensure_private_directory(
    path: &Path,
    sid: &Sid,
    validate_existing: fn(&DirectorySecurity, &Sid) -> io::Result<()>,
) -> Result<()> {
    let descriptor = SecurityDescriptor::for_jobs_directory(sid).map_err(|e| Error::io(e, path))?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    let created = create_directory(path, &attributes).map_err(|e| Error::io(e, path))?;
    let file = open_directory(path, FILE_READ_ATTRIBUTES | READ_CONTROL)
        .map_err(|e| Error::io(e, path))?;
    check_directory_handle(&file, path)?;
    let security = directory_security(file.as_raw_handle()).map_err(|e| Error::io(e, path))?;
    if security.owner != "S-1-5-32-544"
        && security.owner != sid.text().map_err(|e| Error::io(e, path))?
    {
        return Err(Error::msg(Code::Permission, "service.permissions").at(path));
    }
    let validate = if created {
        validate_jobs_dacl
    } else {
        validate_existing
    };
    validate(&security, sid).map_err(|e| Error::io(e, path))?;
    Ok(())
}

pub(super) fn private(dir: PathBuf) -> Result<PathBuf> {
    ensure_directory_path(&dir)?;
    let sid = current_sid().map_err(|e| Error::io(e, &dir))?;
    let leaf = dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Error::msg(Code::Permission, "service.permissions").at(&dir))?;
    if leaf.eq_ignore_ascii_case("jobs-v1") || leaf.eq_ignore_ascii_case("locks") {
        let parent_is_taba = dir
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("taba"));
        if !parent_is_taba {
            return Err(Error::msg(Code::Permission, "service.permissions").at(&dir));
        }
        ensure_private_directory(&dir, &sid, validate_jobs_dacl)?;
    } else if leaf.eq_ignore_ascii_case("taba") {
        ensure_private_directory(&dir, &sid, validate_taba_dacl)?;
    } else {
        return Err(Error::msg(Code::Permission, "service.permissions").at(&dir));
    }
    Ok(dir)
}

pub(super) fn state_path() -> Result<PathBuf> {
    let local = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| Error::option("service.state"))?;
    Ok(local.join("taba"))
}

pub(super) fn state() -> Result<PathBuf> {
    private(state_path()?)
}

pub(super) fn boot_id() -> Option<String> {
    let subkey = "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management\\PrefetchParameters"
        .encode_utf16()
        .chain([0])
        .collect::<Vec<_>>();
    let name = "BootId".encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut value = 0u32;
    let mut value_type = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            &mut value_type,
            (&raw mut value).cast(),
            &mut size,
        )
    };
    if status != 0 || value_type != REG_DWORD || size != 4 || value == 0 {
        return None;
    }
    boot_id_digest(value)
}

fn boot_id_digest(value: u32) -> Option<String> {
    (value != 0).then(|| crate::sha256_hex(&value.to_le_bytes()))
}

fn pipe_name(dir: &Path, sid: &Sid) -> Result<Vec<u16>> {
    let identity = format!(
        "{}\0{}",
        sid.text().map_err(|e| Error::io(e, dir))?,
        dir.as_os_str().to_string_lossy().to_lowercase()
    );
    let hash = crate::sha256_hex(identity.as_bytes());
    Ok(format!(r"\\.\pipe\Taba-v1-{}", &hash[..32])
        .encode_utf16()
        .chain([0])
        .collect())
}

#[cfg(feature = "integration")]
fn desktop_object_name(handle: HANDLE) -> io::Result<String> {
    let mut needed = 0;
    unsafe {
        GetUserObjectInformationW(handle, UOI_NAME, ptr::null_mut(), 0, &mut needed);
    }
    if needed < std::mem::size_of::<u16>() as u32 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0_u16; (needed as usize).div_ceil(std::mem::size_of::<u16>())];
    if unsafe {
        GetUserObjectInformationW(
            handle,
            UOI_NAME,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * std::mem::size_of::<u16>()) as u32,
            &mut needed,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let length = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16(&buffer[..length])
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(feature = "integration")]
fn desktop_scope() -> io::Result<String> {
    let mut session = 0;
    if unsafe {
        windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(
            std::process::id(),
            &mut session,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let station = unsafe { GetProcessWindowStation() };
    let thread_id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let desktop = unsafe { GetThreadDesktop(thread_id) };
    if station.is_null() || desktop.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(format!(
        "{session}\0{}\0{}",
        desktop_object_name(station)?,
        desktop_object_name(desktop)?
    ))
}

#[cfg(feature = "integration")]
fn desktop_pipe_name(key: &str, sid: &Sid) -> Result<Vec<u16>> {
    let identity = format!(
        "{}\0{}\0{}",
        sid.text()
            .map_err(|error| Error::io(error, "integration"))?,
        desktop_scope().map_err(|error| Error::io(error, "integration"))?,
        key
    );
    let digest = crate::sha256_hex(identity.as_bytes());
    Ok(format!(r"\\.\pipe\LOCAL\Taba-Gui-v1-{}", &digest[..32])
        .encode_utf16()
        .chain([0])
        .collect())
}

fn create_pipe(name: &[u16], sid: &Sid, first: bool) -> io::Result<Handle> {
    let mode = FILE_FLAG_OVERLAPPED
        | PIPE_ACCESS_DUPLEX
        | if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
    let descriptor = SecurityDescriptor::for_pipe(sid)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            MAX_IO as u32,
            MAX_IO as u32,
            0,
            &attributes,
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(Handle(pipe))
    }
}

fn open_pipe(name: &[u16]) -> io::Result<Handle> {
    let pipe = unsafe {
        CreateFileW(
            name.as_ptr(),
            windows_sys::Win32::Foundation::GENERIC_READ
                | windows_sys::Win32::Foundation::GENERIC_WRITE,
            0,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            ptr::null_mut(),
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(Handle(pipe))
    }
}

fn start_worker(state: &Path) -> io::Result<()> {
    let executable = env::current_exe()?;
    let (metadata, _) = crate::stamped_metadata(&executable)
        .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.message))?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "worker executable is not a regular file",
        ));
    }
    let mut command = Command::new(executable);
    // Redirecting stdio alone still passes other inheritable handles. In
    // particular, a caller waiting for EOF on a captured pipe would wait
    // until the idle worker exited. Do not pin its working directory either.
    command
        .arg("__worker")
        .current_dir(state)
        .inherit_handles(false)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    command.spawn()?;
    Ok(())
}

pub(super) fn connect() -> Result<Stream> {
    let dir = state()?;
    let sid = current_sid().map_err(|e| Error::io(e, &dir))?;
    let name = pipe_name(&dir, &sid)?;
    let mut launch_error = None;

    let mut started = false;
    for _ in 0..PIPE_ATTEMPTS {
        match open_pipe(&name) {
            Ok(pipe) => {
                check_process_sid(pipe.0, true, &sid).map_err(|e| Error::io(e, &dir))?;
                return Ok(Stream {
                    pipe,
                    timeout_ms: IO_TIMEOUT_MS,
                });
            }
            Err(error)
                if matches!(
                    error.raw_os_error().map(|value| value as u32),
                    Some(ERROR_FILE_NOT_FOUND) | Some(ERROR_PIPE_BUSY)
                ) =>
            {
                if !started && error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) {
                    started = true;
                    launch_error = start_worker(&dir).err();
                }
            }
            Err(error) => return Err(Error::io(error, &dir)),
        }
        thread::sleep(Duration::from_millis(30));
    }
    let error = launch_error.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::TimedOut, "worker pipe did not become ready")
    });
    Err(Error::io(error, dir))
}

struct Pending {
    event: Handle,
    overlapped: OVERLAPPED,
}

impl Pending {
    fn new() -> io::Result<Box<Self>> {
        let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Box::new(Self {
            event: Handle(event),
            overlapped: OVERLAPPED {
                hEvent: event,
                ..Default::default()
            },
        }))
    }
}

pub(super) struct Listener {
    name: Vec<u16>,
    sid: Sid,
    pipe: Handle,
    pending: Option<Box<Pending>>,
    connected: bool,
}

#[cfg(feature = "integration")]
struct DesktopEvent(Handle);

// This is an owned manual-reset event. SetEvent and WaitForMultipleObjects
// can run on different threads. The last Arc runs CloseHandle only after both.
#[cfg(feature = "integration")]
unsafe impl Send for DesktopEvent {}

#[cfg(feature = "integration")]
unsafe impl Sync for DesktopEvent {}

#[cfg(feature = "integration")]
#[derive(Clone)]
pub(super) struct DesktopControl {
    event: Arc<DesktopEvent>,
    stopped: Arc<AtomicBool>,
}

#[cfg(feature = "integration")]
impl DesktopControl {
    pub(super) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    pub(super) fn stop(&self) {
        if !self.stopped.swap(true, Ordering::AcqRel) {
            unsafe {
                SetEvent(self.event.0.0);
            }
        }
    }
}

impl Listener {
    pub(super) fn bind() -> Result<Self> {
        let dir = state()?;
        let sid = current_sid().map_err(|e| Error::io(e, &dir))?;
        let name = pipe_name(&dir, &sid)?;
        let pipe = create_pipe(&name, &sid, true).map_err(|e| Error::io(e, &dir))?;
        Ok(Self {
            name,
            sid,
            pipe,
            pending: None,
            connected: false,
        })
    }

    #[cfg(feature = "integration")]
    pub(super) fn try_bind_desktop(key: &str) -> Result<Option<(Self, DesktopControl)>> {
        let sid = current_sid().map_err(|error| Error::io(error, "integration"))?;
        let name = desktop_pipe_name(key, &sid)?;
        let pipe = match create_pipe(&name, &sid, true) {
            Ok(pipe) => pipe,
            Err(error)
                if matches!(
                    error.raw_os_error().map(|value| value as u32),
                    Some(ERROR_ACCESS_DENIED) | Some(ERROR_ALREADY_EXISTS)
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(Error::io(error, "integration")),
        };
        let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if event.is_null() {
            return Err(Error::io(io::Error::last_os_error(), "integration"));
        }
        let control = DesktopControl {
            event: Arc::new(DesktopEvent(Handle(event))),
            stopped: Arc::new(AtomicBool::new(false)),
        };
        Ok(Some((
            Self {
                name,
                sid,
                pipe,
                pending: None,
                connected: false,
            },
            control,
        )))
    }

    fn cancel_pending(&mut self) {
        let Some(pending) = self.pending.as_ref() else {
            return;
        };
        unsafe {
            CancelIoEx(self.pipe.0, &pending.overlapped);
            WaitForSingleObject(pending.event.0, u32::MAX);
        }
        self.pending = None;
    }

    // A disconnected instance is not listening until the next
    // ConnectNamedPipe. Always install a new listening instance before our
    // current handle is closed, including if the peer vanished on connect.
    fn replace_pipe(&mut self) -> Result<Handle> {
        self.cancel_pending();
        let next =
            create_pipe(&self.name, &self.sid, false).map_err(|e| Error::io(e, "named pipe"))?;
        self.connected = false;
        Ok(std::mem::replace(&mut self.pipe, next))
    }

    pub(super) fn accept(&mut self) -> Result<Option<Stream>> {
        let pipe = self.pipe.0;
        if !self.connected && self.pending.is_none() {
            let mut pending = Pending::new().map_err(|e| Error::io(e, "named pipe"))?;
            let result = unsafe { ConnectNamedPipe(pipe, &mut pending.overlapped) };
            if result != 0 {
                self.connected = true;
            } else {
                let error = unsafe { GetLastError() };
                if error == ERROR_IO_PENDING {
                    self.pending = Some(pending);
                    return Ok(None);
                }
                if error == ERROR_PIPE_CONNECTED {
                    self.connected = true;
                } else if matches!(
                    error,
                    ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA | ERROR_BROKEN_PIPE
                ) {
                    drop(self.replace_pipe()?);
                    return Ok(None);
                } else {
                    return Err(Error::io(
                        io::Error::from_raw_os_error(error as i32),
                        "named pipe",
                    ));
                }
            }
        }
        if !self.connected {
            let pending = self.pending.as_ref().unwrap();
            match unsafe { WaitForSingleObject(pending.event.0, 0) } {
                WAIT_TIMEOUT => return Ok(None),
                WAIT_OBJECT_0 => {
                    let mut transferred = 0;
                    if unsafe {
                        GetOverlappedResult(pipe, &pending.overlapped, &mut transferred, 0)
                    } == 0
                    {
                        let error = unsafe { GetLastError() };
                        drop(self.replace_pipe()?);
                        if matches!(
                            error,
                            ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA | ERROR_BROKEN_PIPE
                        ) {
                            return Ok(None);
                        }
                        return Err(Error::io(
                            io::Error::from_raw_os_error(error as i32),
                            "named pipe",
                        ));
                    }
                    self.pending = None;
                    self.connected = true;
                }
                _ => {
                    let error = io::Error::last_os_error();
                    self.cancel_pending();
                    return Err(Error::io(error, "named pipe"));
                }
            }
        }
        // Keep the first-instance guard effective for the entire lifetime
        // of the listener. A previous client may still be reading its reply.
        let pipe = self.replace_pipe()?;
        if check_process_sid(pipe.0, false, &self.sid).is_err() {
            unsafe {
                DisconnectNamedPipe(pipe.0);
            }
            return Ok(None);
        }
        Ok(Some(Stream {
            pipe,
            timeout_ms: IO_TIMEOUT_MS,
        }))
    }

    #[cfg(feature = "integration")]
    pub(super) fn accept_desktop(&mut self, control: &DesktopControl) -> Result<Option<Stream>> {
        if let Some(stream) = self.accept()? {
            return Ok(Some(Stream {
                timeout_ms: DESKTOP_IO_TIMEOUT_MS,
                ..stream
            }));
        }
        let Some(pending) = self.pending.as_ref() else {
            return Ok(None);
        };
        let handles = [control.event.0.0, pending.event.0];
        let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, u32::MAX) };
        if result == WAIT_OBJECT_0 {
            return Ok(None);
        }
        if result == WAIT_OBJECT_0 + 1 {
            return self.accept().map(|stream| {
                stream.map(|stream| Stream {
                    timeout_ms: DESKTOP_IO_TIMEOUT_MS,
                    ..stream
                })
            });
        }
        Err(Error::io(io::Error::last_os_error(), "integration"))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.cancel_pending();
    }
}

#[cfg(feature = "integration")]
pub(super) fn desktop_connect(key: &str) -> Result<Stream> {
    let sid = current_sid().map_err(|error| Error::io(error, "integration"))?;
    let name = desktop_pipe_name(key, &sid)?;
    let pipe = open_pipe(&name).map_err(|error| Error::io(error, "integration"))?;
    check_process_sid(pipe.0, true, &sid).map_err(|error| Error::io(error, "integration"))?;
    Ok(Stream {
        pipe,
        timeout_ms: DESKTOP_IO_TIMEOUT_MS,
    })
}

pub(super) struct Stream {
    pipe: Handle,
    timeout_ms: u32,
}

impl Stream {
    fn transfer(&self, buffer: *mut u8, length: usize, writing: bool) -> io::Result<usize> {
        let length = length.min(MAX_IO);
        if length == 0 {
            return Ok(0);
        }
        let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        let event = Handle(event);
        let mut overlapped = OVERLAPPED {
            hEvent: event.0,
            ..Default::default()
        };
        let mut transferred = 0;
        let result = unsafe {
            if writing {
                WriteFile(
                    self.pipe.0,
                    buffer.cast_const().cast(),
                    length as u32,
                    &mut transferred,
                    &mut overlapped,
                )
            } else {
                ReadFile(
                    self.pipe.0,
                    buffer.cast(),
                    length as u32,
                    &mut transferred,
                    &mut overlapped,
                )
            }
        };
        if result != 0 {
            return Ok(transferred as usize);
        }
        let error = unsafe { GetLastError() };
        if error != ERROR_IO_PENDING {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        match unsafe { WaitForSingleObject(event.0, self.timeout_ms) } {
            WAIT_OBJECT_0 => {
                if unsafe { GetOverlappedResult(self.pipe.0, &overlapped, &mut transferred, 0) }
                    == 0
                {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(transferred as usize)
                }
            }
            WAIT_TIMEOUT => {
                unsafe {
                    CancelIoEx(self.pipe.0, &overlapped);
                    WaitForSingleObject(event.0, u32::MAX);
                }
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "named pipe I/O timed out",
                ))
            }
            _ => {
                let error = io::Error::last_os_error();
                unsafe {
                    CancelIoEx(self.pipe.0, &overlapped);
                    WaitForSingleObject(event.0, u32::MAX);
                }
                Err(error)
            }
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.transfer(buffer.as_mut_ptr(), buffer.len(), false)
    }
}

impl Write for Stream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.transfer(buffer.as_ptr().cast_mut(), buffer.len(), true)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_PIPE: AtomicU64 = AtomicU64::new(0);

    fn test_listener() -> Listener {
        let sid = current_sid().unwrap();
        let suffix = NEXT_PIPE.fetch_add(1, Ordering::Relaxed);
        let name = format!(r"\\.\pipe\Taba-test-{}-{suffix}", std::process::id())
            .encode_utf16()
            .chain([0])
            .collect::<Vec<_>>();
        let pipe = create_pipe(&name, &sid, true).unwrap();
        Listener {
            name,
            sid,
            pipe,
            pending: None,
            connected: false,
        }
    }

    fn connect_test(listener: &Listener) -> Stream {
        open_pipe(&listener.name)
            .and_then(|pipe| {
                check_process_sid(pipe.0, true, &listener.sid)?;
                Ok(Stream {
                    pipe,
                    timeout_ms: IO_TIMEOUT_MS,
                })
            })
            .unwrap()
    }

    fn set_test_dacl(path: &Path, sddl: &str, protected: bool) {
        let descriptor = SecurityDescriptor::from_sddl(sddl).unwrap();
        let file = open_directory(path, FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC).unwrap();
        let dacl = descriptor.dacl().unwrap().as_ptr();
        let protection = if protected {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        let status = unsafe {
            SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | protection,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null_mut(),
            )
        };
        assert_eq!(status, 0);
    }

    fn dacl_snapshot(path: &Path) -> Vec<u8> {
        let file = open_directory(path, FILE_READ_ATTRIBUTES | READ_CONTROL).unwrap();
        let security = directory_security(file.as_raw_handle()).unwrap();
        security.descriptor.acl_bytes().unwrap().0.to_vec()
    }

    fn owner_snapshot(path: &Path) -> String {
        let file = open_directory(path, FILE_READ_ATTRIBUTES | READ_CONTROL).unwrap();
        let security = directory_security(file.as_raw_handle()).unwrap();
        security.owner
    }

    #[test]
    fn private_rejects_relative_paths() {
        assert!(private(PathBuf::from("relative-state")).is_err());
    }

    #[test]
    fn new_taba_directory_has_atomic_private_acl_and_preserves_it() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("taba");
        private(dir.clone()).unwrap();
        let sid = current_sid().unwrap();
        let file = open_directory(&dir, FILE_READ_ATTRIBUTES | READ_CONTROL).unwrap();
        let security = directory_security(file.as_raw_handle()).unwrap();
        assert_eq!(sid.text().unwrap(), security.owner);
        assert!(security.dacl_protected);
        validate_taba_dacl(&security, &sid).unwrap();
        let before = dacl_snapshot(&dir);
        let owner_before = owner_snapshot(&dir);
        assert_eq!(private(dir.clone()).unwrap(), dir);
        assert_eq!(dacl_snapshot(&dir), before);
        assert_eq!(owner_snapshot(&dir), owner_before);
    }

    #[test]
    fn existing_taba_accepts_inherited_default_acl_and_preserves_it() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("taba");
        let sid = current_sid().unwrap();
        let sddl = format!(
            "D:P(D;OICI;GW;;;AN)(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{})(A;OICI;FRFX;;;WD)(A;OICIIO;FA;;;CO)",
            sid.text().unwrap()
        );
        set_test_dacl(root.path(), &sddl, true);
        std::fs::create_dir(&dir).unwrap();
        let before = dacl_snapshot(&dir);
        let owner_before = owner_snapshot(&dir);
        let file = open_directory(&dir, FILE_READ_ATTRIBUTES | READ_CONTROL).unwrap();
        let security = directory_security(file.as_raw_handle()).unwrap();
        assert!(!security.dacl_protected);
        validate_taba_dacl(&security, &sid).unwrap();
        assert_eq!(private(dir.clone()).unwrap(), dir);
        assert_eq!(dacl_snapshot(&dir), before);
        assert_eq!(owner_snapshot(&dir), owner_before);
    }

    #[test]
    fn new_jobs_directory_has_only_the_current_user_oici_acl() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("taba");
        private(parent.clone()).unwrap();
        let dir = parent.join("jobs-v1");
        private(dir.clone()).unwrap();
        let sid = current_sid().unwrap();
        let file = open_directory(&dir, FILE_READ_ATTRIBUTES | READ_CONTROL).unwrap();
        let security = directory_security(file.as_raw_handle()).unwrap();
        assert_eq!(sid.text().unwrap(), security.owner);
        validate_jobs_dacl(&security, &sid).unwrap();
        let before = dacl_snapshot(&dir);
        assert_eq!(private(dir.clone()).unwrap(), dir);
        assert_eq!(dacl_snapshot(&dir), before);
    }

    #[test]
    fn new_locks_directory_has_the_same_private_acl_as_jobs() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("taba");
        private(parent.clone()).unwrap();
        let dir = parent.join("locks");
        private(dir.clone()).unwrap();
        let sid = current_sid().unwrap();
        let file = open_directory(&dir, FILE_READ_ATTRIBUTES | READ_CONTROL).unwrap();
        let security = directory_security(file.as_raw_handle()).unwrap();
        assert_eq!(sid.text().unwrap(), security.owner);
        validate_jobs_dacl(&security, &sid).unwrap();
    }

    #[test]
    fn existing_untrusted_jobs_dacl_is_rejected_without_rewriting_it() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("taba");
        private(parent.clone()).unwrap();
        let dir = parent.join("jobs-v1");
        private(dir.clone()).unwrap();
        set_test_dacl(&dir, "D:P(A;;GA;;;WD)", true);
        let before = dacl_snapshot(&dir);
        let owner_before = owner_snapshot(&dir);
        assert!(private(dir.clone()).is_err());
        assert_eq!(dacl_snapshot(&dir), before);
        assert_eq!(owner_snapshot(&dir), owner_before);
    }

    #[test]
    fn existing_taba_rejects_inherited_external_write_and_preserves_it() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("taba");
        private(dir.clone()).unwrap();
        set_test_dacl(
            &dir,
            &format!(
                "D:(A;;FA;;;{})(A;OICIIO;FA;;;WD)",
                current_sid().unwrap().text().unwrap()
            ),
            false,
        );
        let before = dacl_snapshot(&dir);
        let owner_before = owner_snapshot(&dir);
        assert!(private(dir.clone()).is_err());
        assert_eq!(dacl_snapshot(&dir), before);
        assert_eq!(owner_snapshot(&dir), owner_before);
    }

    #[test]
    fn boot_id_digest_rejects_zero_and_hashes_the_registry_value() {
        assert_eq!(boot_id_digest(0), None);
        let value = 0x1234_5678;
        assert_eq!(
            boot_id_digest(value),
            Some(crate::sha256_hex(&value.to_le_bytes()))
        );
    }

    #[test]
    fn accept_returns_none_while_idle() {
        let mut listener = test_listener();
        let start = std::time::Instant::now();
        assert!(listener.accept().unwrap().is_none());
        assert!(start.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn listener_accepts_another_client_before_the_previous_one_closes() {
        let mut listener = test_listener();
        let mut first = connect_test(&listener);
        let mut server = listener.accept().unwrap().unwrap();
        assert!(create_pipe(&listener.name, &listener.sid, true).is_err());
        let mut second = connect_test(&listener);
        let mut second_server = listener.accept().unwrap().unwrap();
        server.write_all(b"first").unwrap();
        second_server.write_all(b"later").unwrap();
        let mut bytes = [0; 5];
        second.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"later");
        first.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"first");
        for _ in 0..8 {
            drop(connect_test(&listener));
            drop(listener.accept().unwrap());
            assert!(create_pipe(&listener.name, &listener.sid, true).is_err());
        }
        let mut next = connect_test(&listener);
        let mut server = listener.accept().unwrap().unwrap();
        next.write_all(b"again").unwrap();
        server.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"again");
    }

    #[test]
    fn stream_transfers_bytes_and_checks_both_peers() {
        let mut listener = test_listener();
        assert!(listener.accept().unwrap().is_none());
        let mut client = connect_test(&listener);
        let mut server = None;
        for _ in 0..100 {
            if let Some(stream) = listener.accept().unwrap() {
                server = Some(stream);
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        let mut server = server.expect("pipe client was not accepted");
        let sent = b"synthetic worker request";
        client.write_all(sent).unwrap();
        let mut received = [0; 24];
        server.read_exact(&mut received).unwrap();
        assert_eq!(&received, sent);
        server.write_all(b"synthetic response").unwrap();
        let mut response = [0; 18];
        client.read_exact(&mut response).unwrap();
        assert_eq!(&response, b"synthetic response");
    }

    #[test]
    fn stream_read_times_out_after_four_seconds() {
        let mut listener = test_listener();
        assert!(listener.accept().unwrap().is_none());
        let _client = connect_test(&listener);
        let mut server = None;
        for _ in 0..100 {
            if let Some(stream) = listener.accept().unwrap() {
                server = Some(stream);
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        let mut server = server.expect("pipe client was not accepted");
        let mut byte = [0];
        let start = std::time::Instant::now();
        assert_eq!(
            server.read(&mut byte).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(start.elapsed() >= Duration::from_millis(3_900));
        assert!(start.elapsed() < Duration::from_secs(6));
    }
}
