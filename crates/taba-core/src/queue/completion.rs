use crate::Language;
use std::{
    collections::HashSet,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const MIN_POWER_DELAY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Notify { language: Language },
    PowerOff,
    Hibernate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Running,
    Paused,
    Pausing,
    Completed,
    WaitingPassword,
    Conflict,
    Cancelled,
    Failed,
    Partial,
    Lost,
    Recovered,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobSnapshot {
    pub id: String,
    pub state: JobState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub total: usize,
    pub completed: usize,
    pub skipped: usize,
    pub failed: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub action: Action,
    pub remaining: Option<u64>,
    pub report: Report,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArmError {
    EmptyId,
    MissingJob,
    DuplicateJobId,
    InvalidState(JobState),
    PowerDelayTooShort,
    DeadlineOverflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendError {
    Unsupported,
    Unavailable,
    Failed,
    TimedOut,
}

pub struct Ready {
    action: Action,
    report: Report,
}

impl Ready {
    pub fn action(&self) -> Action {
        self.action
    }

    pub fn report(&self) -> Report {
        self.report
    }
}

pub trait Backend {
    type Error;

    fn dispatch(&mut self, ready: Ready) -> Result<(), Self::Error>;
}

#[derive(Default)]
pub struct Completion {
    armed: Option<Armed>,
}

struct Armed {
    action: Action,
    job_id: String,
    queue_ids: HashSet<String>,
    delay: Duration,
    deadline: Option<Instant>,
    report: Report,
}

impl Completion {
    pub fn arm(
        &mut self,
        action: Action,
        job_id: impl Into<String>,
        all_jobs: &[JobSnapshot],
        report: Report,
        now: Instant,
        delay: Duration,
    ) -> Result<(), ArmError> {
        self.armed = None;
        let job_id = job_id.into();
        if job_id.is_empty() {
            return Err(ArmError::EmptyId);
        }
        if matches!(action, Action::PowerOff | Action::Hibernate) && delay < MIN_POWER_DELAY {
            return Err(ArmError::PowerDelayTooShort);
        }
        let requested_deadline = now.checked_add(delay).ok_or(ArmError::DeadlineOverflow)?;

        let mut queue_ids = HashSet::with_capacity(all_jobs.len());
        let mut target_state = None;
        for job in all_jobs {
            if !queue_ids.insert(job.id.clone()) {
                return Err(ArmError::DuplicateJobId);
            }
            if job.id == job_id {
                target_state = Some(job.state);
            }
        }

        let state = target_state.ok_or(ArmError::MissingJob)?;
        if !matches!(
            state,
            JobState::Queued | JobState::Running | JobState::Completed
        ) {
            return Err(ArmError::InvalidState(state));
        }
        let deadline = if state == JobState::Completed {
            Some(requested_deadline)
        } else {
            None
        };
        self.armed = Some(Armed {
            action,
            job_id,
            queue_ids,
            delay,
            deadline,
            report,
        });
        Ok(())
    }

    pub fn cancel(&mut self) {
        self.armed = None;
    }

    pub fn view(&mut self, now: Instant, all_jobs: &[JobSnapshot]) -> Option<View> {
        self.observe(now, all_jobs, None)
    }

    pub fn update_progress(
        &mut self,
        now: Instant,
        all_jobs: &[JobSnapshot],
        report: Report,
    ) -> Option<View> {
        self.observe(now, all_jobs, Some(report))
    }

    pub fn tick(&mut self, now: Instant, all_jobs: &[JobSnapshot]) -> Option<Ready> {
        let view = self.observe(now, all_jobs, None)?;
        if view.remaining != Some(0) {
            return None;
        }
        let armed = self.armed.take()?;
        Some(Ready {
            action: armed.action,
            report: armed.report,
        })
    }

    fn observe(
        &mut self,
        now: Instant,
        all_jobs: &[JobSnapshot],
        report: Option<Report>,
    ) -> Option<View> {
        let armed = self.armed.as_ref()?;
        let state = match validate_snapshot(armed, all_jobs) {
            Some(state) => state,
            None => {
                self.armed = None;
                return None;
            }
        };
        if let Some(report) = report {
            self.armed.as_mut()?.report = report;
        }
        match state {
            JobState::Queued | JobState::Running => {
                if self.armed.as_ref()?.deadline.is_some() {
                    self.armed = None;
                    return None;
                }
            }
            JobState::Completed => {
                let armed = self.armed.as_mut()?;
                if armed.deadline.is_none() {
                    armed.deadline = match now.checked_add(armed.delay) {
                        Some(deadline) => Some(deadline),
                        None => {
                            self.armed = None;
                            return None;
                        }
                    };
                }
            }
            _ => {
                self.armed = None;
                return None;
            }
        }
        let armed = self.armed.as_ref()?;
        Some(View {
            action: armed.action,
            remaining: armed.deadline.map(|deadline| {
                let duration = deadline.saturating_duration_since(now);
                duration
                    .as_secs()
                    .saturating_add(u64::from(duration.subsec_nanos() > 0))
            }),
            report: armed.report,
        })
    }
}

fn validate_snapshot(armed: &Armed, all_jobs: &[JobSnapshot]) -> Option<JobState> {
    if all_jobs.len() != armed.queue_ids.len() {
        return None;
    }
    let mut ids = HashSet::with_capacity(all_jobs.len());
    let mut target_state = None;
    for job in all_jobs {
        if !ids.insert(job.id.as_str()) {
            return None;
        }
        if job.id == armed.job_id {
            target_state = Some(job.state);
        }
    }
    if ids.len() != armed.queue_ids.len()
        || !armed.queue_ids.iter().all(|id| ids.contains(id.as_str()))
    {
        return None;
    }
    target_state
}

#[derive(Default)]
pub struct SystemBackend;

impl Backend for SystemBackend {
    type Error = BackendError;

    fn dispatch(&mut self, ready: Ready) -> Result<(), Self::Error> {
        dispatch_system(ready.action, ready.report)
    }
}

fn notification_text(language: Language, report: Report) -> (String, String) {
    let completed = report.completed.to_string();
    let skipped = report.skipped.to_string();
    let failed = report.failed.to_string();
    (
        format!("Taba {}", language.text("task.done")),
        language.format(
            "queue.summary",
            &[
                ("done", &completed),
                ("failed", &failed),
                ("skipped", &skipped),
            ],
        ),
    )
}

#[cfg(target_os = "linux")]
fn dispatch_system(action: Action, report: Report) -> Result<(), BackendError> {
    let (program, arguments) = match action {
        Action::Notify { language } => {
            let (title, body) = notification_text(language, report);
            return run_system_command(
                std::path::Path::new("/usr/bin/notify-send"),
                &["--app-name=Taba", &title, &body],
            );
        }
        Action::PowerOff => (
            std::path::Path::new("/usr/bin/systemctl"),
            &["--no-ask-password", "--no-block", "poweroff"][..],
        ),
        Action::Hibernate => (
            std::path::Path::new("/usr/bin/systemctl"),
            &["--no-ask-password", "--no-block", "hibernate"][..],
        ),
    };
    run_system_command(program, arguments)
}

#[cfg(windows)]
fn dispatch_system(action: Action, report: Report) -> Result<(), BackendError> {
    match action {
        Action::Notify { language } => {
            let (title, body) = notification_text(language, report);
            let session_id = current_session_id()?;
            let program = windows_system_program("msg.exe")?;
            let session = session_id.to_string();
            let message = format!("{title}\n{body}");
            run_system_command(&program, &[&session, "/time:15", &message])
        }
        Action::PowerOff => {
            let program = windows_system_program("shutdown.exe")?;
            run_system_command(&program, &["/s", "/t", "0"])
        }
        Action::Hibernate => {
            let program = windows_system_program("shutdown.exe")?;
            run_system_command(&program, &["/h"])
        }
    }
}

#[cfg(windows)]
fn windows_system_program(name: &str) -> Result<std::path::PathBuf, BackendError> {
    use std::os::windows::ffi::OsStringExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }

    let mut buffer = vec![0u16; 260];
    let mut length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if length == 0 {
        return Err(BackendError::Failed);
    }
    if length as usize >= buffer.len() {
        let capacity = (length as usize)
            .checked_add(1)
            .filter(|capacity| *capacity <= 32_768)
            .ok_or(BackendError::Failed)?;
        buffer.resize(capacity, 0);
        length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
        if length == 0 || length as usize >= buffer.len() {
            return Err(BackendError::Failed);
        }
    }
    if buffer[length as usize] != 0 {
        return Err(BackendError::Failed);
    }
    let directory =
        std::path::PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length as usize]));
    if !directory.is_absolute() {
        return Err(BackendError::Failed);
    }
    Ok(directory.join(name))
}

#[cfg(windows)]
fn current_session_id() -> Result<u32, BackendError> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcessId() -> u32;
        fn ProcessIdToSessionId(process_id: u32, session_id: *mut u32) -> i32;
    }

    let mut session_id = 0;
    let succeeded = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) };
    if succeeded == 0 || session_id == 0 {
        Err(BackendError::Failed)
    } else {
        Ok(session_id)
    }
}

#[cfg(any(target_os = "linux", windows))]
fn run_system_command(program: &std::path::Path, arguments: &[&str]) -> Result<(), BackendError> {
    if !program.is_absolute() || !program.is_file() {
        return Err(BackendError::Unavailable);
    }
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                BackendError::Unavailable
            } else {
                BackendError::Failed
            }
        })?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return status.success().then_some(()).ok_or(BackendError::Failed);
            }
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    stop_child(&mut child);
                    return Err(BackendError::TimedOut);
                }
                std::thread::sleep(
                    Duration::from_millis(20).min(deadline.saturating_duration_since(now)),
                );
            }
            Err(_) => {
                stop_child(&mut child);
                return Err(BackendError::Failed);
            }
        }
    }
}

#[cfg(any(target_os = "linux", windows))]
fn stop_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(not(any(target_os = "linux", windows)))]
fn dispatch_system(_action: Action, _report: Report) -> Result<(), BackendError> {
    Err(BackendError::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[derive(Default)]
    struct RecordingBackend {
        actions: Vec<(Action, Report)>,
    }

    impl Backend for RecordingBackend {
        type Error = ();

        fn dispatch(&mut self, ready: Ready) -> Result<(), Self::Error> {
            self.actions.push((ready.action(), ready.report()));
            Ok(())
        }
    }

    fn job(id: &str, state: JobState) -> JobSnapshot {
        JobSnapshot {
            id: id.into(),
            state,
        }
    }

    fn report(completed: usize) -> Report {
        Report {
            total: 3,
            completed,
            skipped: 1,
            failed: 0,
        }
    }

    fn arm_running(completion: &mut Completion, action: Action, now: Instant) {
        completion
            .arm(
                action,
                "target",
                &[
                    job("old-failed", JobState::Failed),
                    job("target", JobState::Running),
                ],
                report(1),
                now,
                Duration::from_secs(30),
            )
            .unwrap();
    }

    #[test]
    fn default_unknown_and_arm_validation_are_safe() {
        let now = Instant::now();
        let mut completion = Completion::default();
        assert!(completion.view(now, &[]).is_none());
        assert!(completion.tick(now, &[]).is_none());
        assert_eq!(
            completion.arm(
                Action::Notify {
                    language: Language::English,
                },
                "missing",
                &[job("target", JobState::Unknown)],
                report(0),
                now,
                Duration::ZERO,
            ),
            Err(ArmError::MissingJob)
        );
        assert_eq!(
            completion.arm(
                Action::Notify {
                    language: Language::English,
                },
                "target",
                &[job("target", JobState::Unknown)],
                report(0),
                now,
                Duration::ZERO,
            ),
            Err(ArmError::InvalidState(JobState::Unknown))
        );
        assert_eq!(
            completion.arm(
                Action::PowerOff,
                "target",
                &[job("target", JobState::Completed)],
                report(3),
                now,
                Duration::from_secs(29),
            ),
            Err(ArmError::PowerDelayTooShort)
        );
        assert!(
            completion
                .view(now, &[job("target", JobState::Completed)])
                .is_none()
        );
    }

    #[test]
    fn waits_for_target_completion_then_counts_down_with_updates() {
        let now = Instant::now();
        let mut completion = Completion::default();
        arm_running(&mut completion, Action::PowerOff, now);
        assert_eq!(
            completion.view(
                now + Duration::from_secs(4),
                &[
                    job("old-failed", JobState::Failed),
                    job("target", JobState::Running)
                ],
            ),
            Some(View {
                action: Action::PowerOff,
                remaining: None,
                report: report(1),
            })
        );
        let completed_at = now + Duration::from_secs(5);
        assert_eq!(
            completion.update_progress(
                completed_at,
                &[
                    job("old-failed", JobState::Failed),
                    job("target", JobState::Completed)
                ],
                report(3),
            ),
            Some(View {
                action: Action::PowerOff,
                remaining: Some(30),
                report: report(3),
            })
        );
        assert_eq!(
            completion
                .view(
                    completed_at + Duration::from_millis(1),
                    &[
                        job("old-failed", JobState::Failed),
                        job("target", JobState::Completed)
                    ],
                )
                .unwrap()
                .remaining,
            Some(30)
        );
        assert_eq!(
            completion
                .view(
                    completed_at + Duration::from_secs(30),
                    &[
                        job("old-failed", JobState::Failed),
                        job("target", JobState::Completed)
                    ],
                )
                .unwrap()
                .remaining,
            Some(0)
        );
    }

    #[test]
    fn historical_terminal_jobs_do_not_block_selected_job() {
        let now = Instant::now();
        let mut completion = Completion::default();
        completion
            .arm(
                Action::Notify {
                    language: Language::Chinese,
                },
                "target",
                &[
                    job("old-failed", JobState::Failed),
                    job("old-partial", JobState::Partial),
                    job("target", JobState::Running),
                ],
                report(0),
                now,
                Duration::ZERO,
            )
            .unwrap();
        let jobs = [
            job("old-failed", JobState::Failed),
            job("old-partial", JobState::Partial),
            job("target", JobState::Completed),
        ];
        assert_eq!(
            completion.view(now, &jobs),
            Some(View {
                action: Action::Notify {
                    language: Language::Chinese,
                },
                remaining: Some(0),
                report: report(0),
            })
        );
    }

    #[test]
    fn queue_membership_change_cancels_the_arm() {
        let now = Instant::now();
        let mut completion = Completion::default();
        arm_running(&mut completion, Action::Hibernate, now);
        assert!(
            completion
                .view(
                    now,
                    &[
                        job("old-failed", JobState::Failed),
                        job("target", JobState::Running),
                        job("new-job", JobState::Queued),
                    ],
                )
                .is_none()
        );

        arm_running(&mut completion, Action::Hibernate, now);
        assert!(
            completion
                .view(now, &[job("target", JobState::Running)])
                .is_none()
        );
    }

    #[test]
    fn invalid_target_transitions_cancel_and_recovery_cannot_rearm() {
        for state in [
            JobState::WaitingPassword,
            JobState::Conflict,
            JobState::Cancelled,
            JobState::Failed,
            JobState::Partial,
            JobState::Paused,
            JobState::Pausing,
            JobState::Lost,
            JobState::Recovered,
            JobState::Unknown,
        ] {
            let now = Instant::now();
            let mut completion = Completion::default();
            arm_running(&mut completion, Action::PowerOff, now);
            assert!(
                completion
                    .view(
                        now,
                        &[job("old-failed", JobState::Failed), job("target", state)],
                    )
                    .is_none(),
                "{state:?}"
            );
            assert!(
                completion
                    .arm(
                        Action::PowerOff,
                        "target",
                        &[job("target", JobState::Recovered)],
                        report(3),
                        now,
                        Duration::from_secs(30),
                    )
                    .is_err()
            );
        }
    }

    #[test]
    fn cancel_and_rearm_uses_only_the_new_action_and_delay() {
        let now = Instant::now();
        let mut completion = Completion::default();
        arm_running(&mut completion, Action::PowerOff, now);
        completion.cancel();
        completion
            .arm(
                Action::Notify {
                    language: Language::English,
                },
                "target",
                &[job("target", JobState::Completed)],
                report(3),
                now,
                Duration::ZERO,
            )
            .unwrap();
        let mut backend = RecordingBackend::default();
        let ready = completion
            .tick(now, &[job("target", JobState::Completed)])
            .unwrap();
        backend.dispatch(ready).unwrap();
        assert_eq!(
            backend.actions,
            [(
                Action::Notify {
                    language: Language::English,
                },
                report(3),
            )]
        );
        assert!(
            completion
                .tick(now, &[job("target", JobState::Completed)])
                .is_none()
        );
    }

    #[test]
    fn successful_countdown_yields_to_backend_exactly_once() {
        let now = Instant::now();
        let jobs = [job("target", JobState::Completed)];
        let mut completion = Completion::default();
        completion
            .arm(
                Action::Hibernate,
                "target",
                &jobs,
                report(3),
                now,
                Duration::from_secs(30),
            )
            .unwrap();
        let mut backend = RecordingBackend::default();
        assert!(
            completion
                .tick(now + Duration::from_secs(29), &jobs)
                .is_none()
        );
        backend
            .dispatch(
                completion
                    .tick(now + Duration::from_secs(30), &jobs)
                    .unwrap(),
            )
            .unwrap();
        assert!(
            completion
                .tick(now + Duration::from_secs(31), &jobs)
                .is_none()
        );
        assert_eq!(backend.actions, [(Action::Hibernate, report(3))]);
    }

    #[test]
    fn completed_target_cannot_regress_to_running() {
        let now = Instant::now();
        let mut completion = Completion::default();
        completion
            .arm(
                Action::PowerOff,
                "target",
                &[job("target", JobState::Completed)],
                report(3),
                now,
                Duration::from_secs(30),
            )
            .unwrap();
        assert!(
            completion
                .view(
                    now + Duration::from_secs(1),
                    &[job("target", JobState::Running)]
                )
                .is_none()
        );
    }
}
