//! RAR 引擎子进程。两平台只在启动、暂停与终止上不同，
//! 其余行为（口令管道、退出码含义、进度采样）保持一致。
use super::*;
use std::{
    process::{Child, Command, ExitStatus},
    thread,
    time::{Duration, Instant},
};

/// 引擎子进程。Linux 用进程组与父进程死亡信号，Windows 用作业对象。
pub(super) struct Process {
    child: Option<Child>,
    /// 作业对象在句柄关闭时结束引擎，父进程被强杀也不留下压缩进程。
    #[cfg(windows)]
    job: Option<Job>,
}

impl Process {
    pub fn spawn(mut cmd: Command, path: &Path) -> Result<Self> {
        let child = cmd.spawn().map_err(|e| Error::io(e, path))?;
        #[cfg(windows)]
        let job = Job::attach(&child);
        Ok(Self {
            child: Some(child),
            #[cfg(windows)]
            job,
        })
    }
    pub fn stdin(&mut self) -> Option<std::process::ChildStdin> {
        self.child.as_mut()?.stdin.take()
    }
    pub fn stdout(&mut self) -> Option<std::process::ChildStdout> {
        self.child.as_mut()?.stdout.take()
    }
    pub fn try_wait(&mut self) -> Result<Option<ExitStatus>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(None);
        };
        child
            .try_wait()
            .map_err(|e| Error::io(e, "RAR 引擎"))
    }
    /// 暂停引擎。返回 false 表示进程已经结束，无法再暂停。
    pub fn suspend(&self, c: &Control) -> Result<bool> {
        let Some(child) = self.child.as_ref() else {
            return Ok(false);
        };
        platform::suspend(child, c)
    }
    /// 恢复被暂停的引擎。
    pub fn resume(&self) -> Result<()> {
        let Some(child) = self.child.as_ref() else {
            return Ok(());
        };
        platform::resume(child)
    }
    fn terminate(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.terminate();
        // 作业对象随句柄关闭而结束引擎。
        #[cfg(windows)]
        drop(self.job.take());
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    fn group(pid: i32, sig: i32) -> Result<()> {
        if unsafe { libc::kill(-pid, sig) } != 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::ESRCH) {
                return Err(e.into());
            }
        }
        Ok(())
    }
    pub(super) fn suspend(child: &Child, c: &Control) -> Result<bool> {
        let pid = child.id() as i32;
        group(pid, libc::SIGSTOP)?;
        let start = Instant::now();
        loop {
            c.sample(|_| {})?;
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let rc = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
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
    pub(super) fn resume(child: &Child) -> Result<()> {
        group(child.id() as i32, libc::SIGCONT)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;

    /// ntdll 的未公开入口只用于挂起与恢复引擎进程。
    fn entry(handle: HANDLE, name: &[u8]) -> Option<unsafe extern "system" fn(HANDLE) -> i32> {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        let mut module: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        let module = unsafe { GetModuleHandleW(module.as_ptr()) };
        if module.is_null() {
            return None;
        }
        let proc = unsafe { GetProcAddress(module, name.as_ptr()) }?;
        Some(unsafe { std::mem::transmute(proc) })
    }
    pub(super) fn suspend(child: &Child, c: &Control) -> Result<bool> {
        c.sample(|_| {})?;
        let handle = child.as_raw_handle() as HANDLE;
        let Some(f) = entry(handle, b"NtSuspendProcess\0") else {
            return Err(Error::new(
                Code::Unsupported,
                "当前系统无法暂停 RAR 引擎，请等待任务完成",
            ));
        };
        if unsafe { f(handle) } < 0 {
            return Err(Error::new(Code::Io, "暂停 RAR 引擎失败"));
        }
        Ok(true)
    }
    pub(super) fn resume(child: &Child) -> Result<()> {
        let handle = child.as_raw_handle() as HANDLE;
        let Some(f) = entry(handle, b"NtResumeProcess\0") else {
            return Err(Error::new(Code::Unsupported, "当前系统无法恢复 RAR 引擎"));
        };
        if unsafe { f(handle) } < 0 {
            return Err(Error::new(Code::Io, "恢复 RAR 引擎失败"));
        }
        Ok(())
    }
}

#[cfg(windows)]
struct Job(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Job {
    /// 尽力把引擎放进作业对象。父进程被强杀时引擎随之结束。
    fn attach(child: &Child) -> Option<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::System::JobObjects::*;
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) != 0
                && AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) != 0;
            if !ok {
                CloseHandle(job);
                return None;
            }
            Some(Job(job))
        }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
