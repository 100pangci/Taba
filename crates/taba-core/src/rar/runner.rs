//! RAR 引擎子进程。两平台只在启动、暂停与终止上不同，
//! 其余行为（口令管道、退出码含义、进度采样）保持一致。
use super::*;
use std::process::{Child, Command, ExitStatus};
#[cfg(target_os = "linux")]
use std::{
    os::fd::AsRawFd,
    thread,
    time::{Duration, Instant},
};

/// Only the header of `rar lt` is used. Drain the remainder while servicing
/// pause/cancel, even for a very long listing. A leaked writer cannot hold a
/// reader thread (or the temporary directory) past the leader's exit.
#[cfg(target_os = "linux")]
pub(super) struct Output {
    pipe: Option<std::process::ChildStdout>,
    prefix: Vec<u8>,
}

#[cfg(target_os = "linux")]
impl Output {
    const PREFIX: usize = 1024;

    pub(super) fn new(pipe: Option<std::process::ChildStdout>) -> io::Result<Self> {
        if let Some(ref stdout) = pipe {
            let fd = stdout.as_raw_fd();
            // SAFETY: the owned read end stays open for both fcntl calls.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self {
            pipe,
            prefix: Vec::new(),
        })
    }

    fn drain(&mut self) -> io::Result<()> {
        let Some(pipe) = &mut self.pipe else {
            return Ok(());
        };
        let mut bytes = [0; 16 * 1024];
        // Return to the control loop after at most 512 KiB even if the
        // producer never blocks. Total output size is not limited.
        for _ in 0..32 {
            match pipe.read(&mut bytes) {
                Ok(0) => {
                    self.pipe = None;
                    break;
                }
                Ok(n) => {
                    let keep = n.min(Self::PREFIX - self.prefix.len());
                    self.prefix.extend_from_slice(&bytes[..keep]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub(super) fn wait_for_data(&mut self) -> io::Result<()> {
        let Some(pipe) = &self.pipe else {
            thread::sleep(Duration::from_millis(40));
            return Ok(());
        };
        let mut item = libc::pollfd {
            fd: pipe.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one initialized pollfd, backed by the live pipe above.
        if unsafe { libc::poll(&mut item, 1, 40) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
        self.drain()
    }

    pub(super) fn finish(mut self) -> io::Result<Vec<u8>> {
        self.drain()?;
        Ok(self.prefix)
    }
}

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
        #[cfg(target_os = "linux")]
        if !platform::owns_group(&child) {
            let mut child = child;
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::new(Code::Io, "RAR 引擎未创建独立进程组"));
        }
        #[cfg(windows)]
        let job = match Job::attach(&child) {
            Some(job) => Some(job),
            None => {
                let mut child = child;
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::new(
                    Code::Unsupported,
                    "无法将 RAR 引擎纳入受控作业，已阻止启动",
                ));
            }
        };
        Ok(Self {
            child: Some(child),
            #[cfg(windows)]
            job,
        })
    }
    pub fn stdin(&mut self) -> Option<std::process::ChildStdin> {
        self.child.as_mut()?.stdin.take()
    }
    #[cfg(windows)]
    pub fn stderr(&mut self) -> Option<std::process::ChildStderr> {
        self.child.as_mut()?.stderr.take()
    }
    pub fn stdout(&mut self) -> Option<std::process::ChildStdout> {
        self.child.as_mut()?.stdout.take()
    }
    pub fn try_wait(&mut self) -> Result<Option<ExitStatus>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(None);
        };
        #[cfg(windows)]
        return child.try_wait().map_err(|e| Error::io(e, "RAR 引擎"));
        #[cfg(target_os = "linux")]
        {
            // Leave the leader waitable until the last group signal. Reaping it
            // first would allow its numeric PID to be reused by another task.
            if !platform::exited(child)? {
                return Ok(None);
            }
            platform::kill_group(child)?;
            let status = child.wait()?;
            self.child = None;
            Ok(Some(status))
        }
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
            #[cfg(target_os = "linux")]
            {
                if matches!(platform::exited(&child), Ok(false)) {
                    let _ = platform::signal(&child, libc::SIGTERM);
                    thread::sleep(Duration::from_millis(30));
                }
                let _ = platform::kill_group(&child);
            }
            #[cfg(windows)]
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

    pub(super) fn owns_group(child: &Child) -> bool {
        let pid = child.id() as i32;
        // Both call sites require setsid() before exec. A session leader
        // cannot move to another process group for the rest of its lifetime.
        unsafe {
            pid > 1
                && libc::getpgid(pid) == pid
                && libc::getsid(pid) == pid
                && libc::getpgrp() != pid
        }
    }
    pub(super) fn exited(child: &Child) -> Result<bool> {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        loop {
            let rc = unsafe {
                libc::waitid(
                    libc::P_PID,
                    child.id(),
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if rc == 0 {
                return Ok(unsafe { info.si_pid() } != 0);
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e.into());
            }
        }
    }
    pub(super) fn kill_group(child: &Child) -> Result<()> {
        signal(child, libc::SIGKILL)
    }
    pub(super) fn signal(child: &Child, sig: i32) -> Result<()> {
        let pid = child.id() as i32;
        // ECHILD also means this number is no longer pinned by our waitable
        // child. Do not signal a different session that recycled the number.
        exited(child)?;
        if !owns_group(child) {
            return Err(Error::new(Code::Io, "RAR 进程组已变化"));
        }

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
        signal(child, libc::SIGSTOP)?;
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
        signal(child, libc::SIGCONT)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;

    /// Windows 上暂停能力尚未验证。拒绝报告已暂停，避免任务状态与引擎状态分离。
    pub(super) fn suspend(_child: &Child, _c: &Control) -> Result<bool> {
        Err(Error::new(
            Code::Unsupported,
            "当前 Windows RAR 引擎暂停功能不可用，请等待任务完成",
        ))
    }
    pub(super) fn resume(_child: &Child) -> Result<()> {
        Err(Error::new(
            Code::Unsupported,
            "当前 Windows RAR 引擎恢复功能不可用",
        ))
    }
}

#[cfg(windows)]
struct Job(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Job {
    /// 尽力把引擎放进作业对象。父进程被强杀时引擎随之结束。
    fn attach(child: &Child) -> Option<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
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

#[cfg(all(test, target_os = "linux"))]
#[test]
fn cleanup_releases_inherited_pipe_without_signalling_other_tasks() {
    use std::os::unix::process::CommandExt;
    let spawn = |script: &str| {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script]).stdout(Stdio::piped());
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        Process::spawn(cmd, Path::new("/bin/sh")).unwrap()
    };
    let mut sentinel = spawn("exec sleep 15");
    // A pipe held by an unrelated process cannot be resolved by killing
    // our own group. Finishing the captured header must not wait for EOF.
    let mut held = spawn("printf 'header'; exec sleep 15");
    let mut output = Output::new(held.stdout()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while output.prefix.len() < 6 {
        assert!(Instant::now() < deadline);
        output.wait_for_data().unwrap();
    }
    assert_eq!(output.finish().unwrap(), b"header");
    assert!(held.try_wait().unwrap().is_none());
    drop(held);
    let mut flood = spawn("trap '' TERM; yes a & wait");
    let mut output = Output::new(flood.stdout()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while output.prefix.len() < Output::PREFIX {
        assert!(Instant::now() < deadline);
        output.wait_for_data().unwrap();
    }
    drop(flood);
    assert_eq!(output.finish().unwrap().len(), Output::PREFIX);
    assert!(Instant::now() < deadline);
    assert!(sentinel.try_wait().unwrap().is_none());
    for wait in [false, true] {
        let mut tree = spawn(if wait {
            "(trap '' TERM; sleep 15 & wait) & echo ok; exit 0"
        } else {
            "(trap '' TERM; sleep 15 & wait) & echo ok; wait"
        });
        let mut pipe = tree.stdout().unwrap();
        let mut marker = [0; 3];
        pipe.read_exact(&mut marker).unwrap();
        let start = Instant::now();
        if wait {
            while tree.try_wait().unwrap().is_none() {
                assert!(start.elapsed() < Duration::from_secs(2));
                thread::yield_now();
            }
        }
        drop(tree);
        assert_eq!(pipe.read(&mut marker).unwrap(), 0);
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(sentinel.try_wait().unwrap().is_none());
    }
}
