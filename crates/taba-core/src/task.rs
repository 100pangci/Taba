use crate::{Conflict, Error, Result};
use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
/// A folder caption is a message. A file description or caller-supplied
/// text is opaque, even if it happens to match that caption.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CollisionInfo {
    Folder(String),
    Text(String),
}

impl From<&str> for CollisionInfo {
    fn from(s: &str) -> Self {
        Self::Text(s.to_owned())
    }
}

impl CollisionInfo {
    pub fn render(&self, lang: crate::Language) -> String {
        match self {
            Self::Folder(time) => lang.format("task.folder_time", &[("time", time)]),
            Self::Text(description) => description.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collision {
    pub path: String,
    pub source: String,
    pub incoming: CollisionInfo,
    pub existing: CollisionInfo,
    pub type_mismatch: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Running,
    Pausing,
    Paused,
    Waiting,
    Form,
    Password,
    Cancelling,
    Commit,
    Completed,
    Partial,
    Failed,
    Cancelled,
}
impl Phase {
    pub fn label(self) -> &'static str {
        crate::Language::Chinese.text(self.label_id())
    }
    pub fn label_id(self) -> &'static str {
        match self {
            Self::Running => "phase.running",
            Self::Pausing => "phase.pausing",
            Self::Paused => "phase.paused",
            Self::Waiting => "phase.conflict",
            Self::Form => "phase.form",
            Self::Password => "phase.password",
            Self::Cancelling => "phase.cancel",
            Self::Commit => "phase.commit",
            Self::Completed => "phase.done",
            Self::Partial => "phase.partial",
            Self::Failed => "phase.error",
            Self::Cancelled => "phase.stopped",
        }
    }
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Partial | Self::Failed | Self::Cancelled
        )
    }
}
#[derive(Clone, Debug)]
pub struct Progress {
    pub id: u64,
    pub stage: String,
    pub(crate) stage_id: Option<&'static str>,
    pub item: String,
    pub phase: Phase,
    pub done: u64,
    pub total: Option<u64>,
    pub bytes: u64,
    pub items: u64,
    pub elapsed: Duration,
    pub collision: Option<Collision>,
    pub rate: Option<u64>,
    pub remaining: Option<Duration>,
    pub item_bytes: Option<u64>,
    pub item_total: Option<u64>,
    pub input_bytes: Option<u64>,
    pub output_bytes: Option<u64>,
    pub compression_ratio: Option<f64>,
    pause_block: Option<&'static str>,
}
impl Progress {
    pub fn pause_reason(&self) -> Option<&'static str> {
        if matches!(self.phase, Phase::Commit | Phase::Cancelling) {
            Some("queue.pause_blocked")
        } else {
            self.pause_block
        }
    }
    pub fn localized_stage(&self, lang: crate::Language) -> &str {
        self.stage_id
            .map_or(self.stage.as_str(), |id| lang.text(id))
    }
}

fn estimates(
    elapsed: Duration,
    baseline: (Duration, u64, u64),
    bytes: u64,
    done: u64,
    total: Option<u64>,
) -> (Option<u64>, Option<Duration>) {
    let (since, baseline_bytes, baseline_done) = baseline;
    let secs = elapsed.saturating_sub(since).as_secs_f64();
    let rate = (secs >= 0.5 && bytes > baseline_bytes)
        .then(|| ((bytes - baseline_bytes) as f64 / secs) as u64);
    let remaining = total
        .filter(|total| *total > done && done > baseline_done && secs >= 1.0)
        .and_then(|total| {
            let seconds = secs * (total - done) as f64 / (done - baseline_done) as f64;
            (seconds.is_finite() && seconds < 31536000.0).then(|| Duration::from_secs_f64(seconds))
        });
    (rate, remaining)
}

struct State {
    p: Progress,
    started: Instant,
    baseline: (Duration, u64, u64),
    paused: Duration,
    stop: Option<Instant>,
    answer: Option<(Conflict, bool, Option<String>)>,
    pause_at: Option<(&'static str, u64)>,
    cancel_flag: Option<&'static AtomicBool>,
    stop_after_commit: bool,
}
impl State {
    fn change(&mut self, next: Phase) {
        if self.p.phase.terminal() {
            return;
        }
        if matches!(
            next,
            Phase::Paused | Phase::Waiting | Phase::Form | Phase::Password
        ) {
            self.stop.get_or_insert_with(Instant::now);
        } else if let Some(stop) = self.stop.take() {
            self.paused += stop.elapsed();
        }
        if next == Phase::Running {
            self.baseline = (self.elapsed(), self.p.bytes, self.p.done);
            self.p.rate = None;
            self.p.remaining = None;
        }
        self.p.phase = next;
        if next.terminal() {
            self.p.elapsed = self.elapsed();
        }
    }
    fn elapsed(&self) -> Duration {
        self.stop
            .unwrap_or_else(Instant::now)
            .duration_since(self.started)
            .saturating_sub(self.paused)
    }
}
#[derive(Clone)]
pub struct Control(Arc<(Mutex<State>, Condvar)>);

#[cfg(any(windows, test))]
pub(crate) struct PauseGuard<'a>(&'a Control, Option<&'static str>);

#[cfg(any(windows, test))]
impl Drop for PauseGuard<'_> {
    fn drop(&mut self) {
        self.0.lock().p.pause_block = self.1;
    }
}
impl Default for Control {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = ((std::process::id() as u64) << 32) | NEXT.fetch_add(1, Ordering::Relaxed);
        Self(Arc::new((
            Mutex::new(State {
                p: Progress {
                    id,
                    stage: crate::Language::Chinese.text("operation.prepare").into(),
                    stage_id: Some("operation.prepare"),
                    item: String::new(),
                    phase: Phase::Running,
                    done: 0,
                    total: None,
                    bytes: 0,
                    items: 0,
                    elapsed: Duration::ZERO,
                    collision: None,
                    rate: None,
                    remaining: None,
                    item_bytes: None,
                    item_total: None,
                    input_bytes: None,
                    output_bytes: None,
                    compression_ratio: None,
                    pause_block: None,
                },
                started: Instant::now(),
                baseline: (Duration::ZERO, 0, 0),
                paused: Duration::ZERO,
                stop: None,
                answer: None,
                pause_at: None,
                cancel_flag: None,
                stop_after_commit: false,
            }),
            Condvar::new(),
        )))
    }
}
impl Control {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Noninteractive jobs can sample a process signal without acquiring
    /// locks in a host callback. Interactive waiters still use cancel().
    pub fn set_cancel_flag(&self, flag: &'static AtomicBool) {
        self.lock().cancel_flag = Some(flag);
    }
    pub fn snapshot(&self) -> Progress {
        let s = self.lock();
        let mut p = s.p.clone();
        if !p.phase.terminal() {
            p.elapsed = s.elapsed()
        }
        (p.rate, p.remaining) = estimates(p.elapsed, s.baseline, p.bytes, p.done, p.total);
        p
    }
    /// Arm a one-shot pause before dispatch, so even a fast worker cannot
    /// pass the requested progress boundary between two snapshots.
    pub fn pause_at_bytes(&self, stage: &'static str, bytes: u64) {
        self.lock().pause_at = Some((stage, bytes));
    }
    pub fn pause(&self) {
        let _ = self.try_pause();
    }
    pub fn try_pause(&self) -> Result<()> {
        let mut s = self.lock();
        if let Some(reason) = s.p.pause_reason() {
            return Err(Error::msg(crate::Code::Unsupported, reason));
        }
        if s.p.phase == Phase::Running {
            s.change(Phase::Pausing)
        }
        Ok(())
    }
    /// Honor earlier requests at a safe checkpoint before blocking pause.
    #[cfg(any(windows, test))]
    pub(crate) fn block_pause(&self, reason: &'static str) -> Result<PauseGuard<'_>> {
        let mut state = self.checkpoint()?;
        Ok(PauseGuard(self, state.p.pause_block.replace(reason)))
    }
    pub fn resume(&self) {
        let mut s = self.lock();
        if matches!(
            s.p.phase,
            Phase::Paused | Phase::Pausing | Phase::Form | Phase::Password
        ) {
            s.change(Phase::Running);
            self.0.1.notify_all()
        }
    }
    pub fn cancel(&self) {
        let mut s = self.lock();
        if s.p.phase == Phase::Commit {
            s.stop_after_commit = true;
        } else if !s.p.phase.terminal() {
            s.change(Phase::Cancelling);
            s.p.collision = None;
            self.0.1.notify_all()
        }
    }
    pub fn finish(&self, phase: Phase) {
        debug_assert!(phase.terminal());
        let mut s = self.lock();
        s.change(phase);
        self.0.1.notify_all();
    }
    pub fn waiting_form(&self) {
        let mut s = self.lock();
        if s.p.phase != Phase::Cancelling {
            s.change(Phase::Form);
        }
    }
    pub fn waiting_password(&self) {
        let mut s = self.lock();
        if s.p.phase != Phase::Cancelling {
            s.change(Phase::Password)
        }
    }
    /// Whether a noninteractive host has already asked us to stop.
    fn cancel_requested(s: &State) -> bool {
        s.cancel_flag
            .is_some_and(|flag| flag.load(Ordering::Acquire))
            && s.p.phase != Phase::Commit
            && !s.p.phase.terminal()
    }
    /// Adopt a pending external cancel signal. The task leaves any wait it is
    /// parked in, so a waiter can drop out without another notification.
    fn admit_cancel(s: &mut State) {
        if Self::cancel_requested(s) {
            s.change(Phase::Cancelling);
            s.p.collision = None;
        }
    }
    pub fn check(&self) -> Result<()> {
        self.update(|_| {})
    }
    // 在同一把锁内处理暂停与下一次状态转移，避免 check 后到 commit/ask 前丢失请求。
    fn checkpoint(&self) -> Result<std::sync::MutexGuard<'_, State>> {
        let mut s = self.lock();
        Self::admit_cancel(&mut s);
        if s.p.phase == Phase::Pausing {
            s.change(Phase::Paused);
        }
        while s.p.phase == Phase::Paused {
            // Resume()/cancel() notify immediately. The bounded wait also lets a
            // paused noninteractive job observe its cancel flag, which is flipped
            // by a host-close callback that must not take this lock to notify.
            let (woken, _) = self
                .0
                .1
                .wait_timeout(s, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner());
            s = woken;
            Self::admit_cancel(&mut s);
        }
        if s.p.phase == Phase::Cancelling || s.p.phase.terminal() {
            return Err(Error::cancelled());
        }
        Ok(s)
    }
    pub fn update(&self, change: impl FnOnce(&mut Progress)) -> Result<()> {
        let mut s = self.checkpoint()?;
        change(&mut s.p);
        if s.p.phase == Phase::Running
            && let Some((stage, bytes)) = s.pause_at
            && s.p.stage == stage
            && s.p.bytes >= bytes
        {
            s.pause_at = None;
            s.change(Phase::Pausing);
            drop(s);
            self.check()?;
        }
        Ok(())
    }
    /// Record progress without taking a pause checkpoint.
    ///
    /// Unlike [`update`], `sample` never converts `Pausing` into `Paused` and
    /// never waits on the pause condvar. Callers that poll an external process
    /// (for example, summing output volumes of a running RAR child) must use
    /// this for periodic byte/item counts so sampling cannot block: a pause
    /// only takes effect at an explicit `check`/`update` once the child has
    /// actually been stopped. Cancellation is still observed and returned.
    pub fn sample(&self, change: impl FnOnce(&mut Progress)) -> Result<()> {
        let mut s = self.lock();
        Self::admit_cancel(&mut s);
        if s.p.phase == Phase::Cancelling || s.p.phase.terminal() {
            return Err(Error::cancelled());
        }
        change(&mut s.p);
        Ok(())
    }
    pub fn stage(&self, label: &str, total: Option<u64>) -> Result<()> {
        self.set_stage(None, label, total, "")
    }
    pub fn begin(&self, id: &'static str, total: Option<u64>) -> Result<()> {
        self.begin_with_item(id, total, "")
    }
    pub(crate) fn begin_with_item(
        &self,
        id: &'static str,
        total: Option<u64>,
        item: &str,
    ) -> Result<()> {
        self.set_stage(Some(id), crate::Language::Chinese.text(id), total, item)
    }
    fn set_stage(
        &self,
        id: Option<&'static str>,
        label: &str,
        total: Option<u64>,
        item: &str,
    ) -> Result<()> {
        self.update(|p| {
            p.stage_id = id;
            p.stage = label.into();
            p.done = 0;
            p.total = total;
            p.items = 0;
            item.clone_into(&mut p.item);
            p.item_bytes = None;
            p.item_total = None;
            p.rate = None;
            p.remaining = None;
        })?;
        let mut s = self.lock();
        s.baseline = (s.elapsed(), s.p.bytes, 0);
        Ok(())
    }
    pub(crate) fn reset_io(&self) -> Result<()> {
        self.update(|p| {
            p.item_bytes = None;
            p.item_total = None;
            p.input_bytes = Some(0);
            p.output_bytes = Some(0);
            p.compression_ratio = None;
        })
    }
    pub fn commit(&self) -> Result<()> {
        let mut s = self.checkpoint()?;
        s.change(Phase::Commit);
        Ok(())
    }
    /// Publication itself is atomic from the user's point of view. A
    /// cancellation during it still revokes permission for subsequent work.
    pub fn after_publication(&self) -> Result<()> {
        {
            let mut s = self.lock();
            if s.p.phase == Phase::Commit {
                let stop = s.stop_after_commit;
                s.change(if stop {
                    Phase::Cancelling
                } else {
                    Phase::Running
                });
            }
        }
        self.check()
    }
    pub fn ask(&self, collision: Collision) -> Result<(Conflict, bool)> {
        self.ask_file(collision)
            .map(|(policy, all, _)| (policy, all))
    }
    pub(crate) fn ask_file(
        &self,
        collision: Collision,
    ) -> Result<(Conflict, bool, Option<String>)> {
        let mut s = self.checkpoint()?;
        s.p.collision = Some(collision);
        s.change(Phase::Waiting);
        while s.p.phase == Phase::Waiting {
            // answer()/cancel() notify immediately; the bounded wait additionally
            // lets a host-close cancel flag reach a noninteractive conflict wait.
            let (woken, _) = self
                .0
                .1
                .wait_timeout(s, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner());
            s = woken;
            Self::admit_cancel(&mut s);
        }
        s.answer.take().ok_or_else(Error::cancelled)
    }
    pub fn answer(&self, answer: Conflict, all: bool) {
        self.reply(answer, all, None);
    }
    pub fn rename_once(&self, name: &str) -> Result<()> {
        crate::validate_component(name)?;
        if self.reply(Conflict::Rename, false, Some(name.to_owned())) {
            Ok(())
        } else {
            Err(Error::option("task.stale"))
        }
    }
    fn reply(&self, answer: Conflict, all: bool, name: Option<String>) -> bool {
        let mut s = self.lock();
        if s.p.phase == Phase::Waiting && s.p.collision.is_some() {
            s.p.collision = None;
            s.answer = Some((answer, all, name));
            s.change(Phase::Running);
            self.0.1.notify_all();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_change_clears_stale_rate_and_remaining() {
        let control = Control::default();
        control
            .update(|progress| {
                progress.rate = Some(2048);
                progress.remaining = Some(Duration::from_secs(7));
            })
            .unwrap();

        control.begin("stage.compress", Some(9)).unwrap();

        let progress = control.snapshot();
        assert_eq!(progress.rate, None);
        assert_eq!(progress.remaining, None);
    }

    #[test]
    fn estimates_use_only_active_elapsed_and_observed_bytes() {
        let (rate, remaining) = estimates(
            Duration::from_secs(2),
            (Duration::ZERO, 100, 10),
            1300,
            30,
            Some(130),
        );

        assert_eq!(rate, Some(600));
        assert_eq!(remaining, Some(Duration::from_secs(10)));
        assert_eq!(
            estimates(
                Duration::from_millis(499),
                (Duration::ZERO, 100, 10),
                1300,
                30,
                Some(130),
            ),
            (None, None)
        );
    }

    #[test]
    fn resume_resets_rate_baseline_without_carrying_old_estimates() {
        let control = Control::default();
        let mut state = control.lock();
        state.p.rate = Some(1000);
        state.p.remaining = Some(Duration::from_secs(4));
        state.p.bytes = 9000;
        state.p.done = 90;

        state.change(Phase::Paused);
        state.change(Phase::Running);

        assert_eq!(state.baseline.1, 9000);
        assert_eq!(state.baseline.2, 90);
        assert_eq!(state.p.rate, None);
        assert_eq!(state.p.remaining, None);
    }

    #[test]
    fn non_suspendable_engine_keeps_running_until_cancelled_or_released() {
        let control = Control::default();
        {
            let _guard = control.block_pause("runner.pause").unwrap();
            assert_eq!(control.snapshot().pause_reason(), Some("runner.pause"));
            assert!(control.try_pause().is_err());
            control.pause();
            assert_eq!(control.snapshot().phase, Phase::Running);
            control.sample(|p| p.bytes = 123).unwrap();
        }
        assert_eq!(control.snapshot().pause_reason(), None);
        control.try_pause().unwrap();
        assert_eq!(control.snapshot().phase, Phase::Pausing);
        control.resume();
        let _guard = control.block_pause("runner.pause").unwrap();
        control.cancel();
        assert!(control.check().is_err());
        assert_eq!(control.snapshot().bytes, 123);
    }

    #[test]
    fn commit_phase_exposes_why_pause_is_unavailable() {
        let control = Control::default();
        control.commit().unwrap();
        control.pause();

        let progress = control.snapshot();
        assert_eq!(progress.phase, Phase::Commit);
        assert_eq!(progress.phase.label_id(), "phase.commit");
    }
}
