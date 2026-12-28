use crate::{Conflict, Error, Result};
use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collision {
    pub path: String,
    pub source: String,
    pub incoming: String,
    pub existing: String,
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
        match self {
            Self::Running => "进行中",
            Self::Pausing => "正在暂停",
            Self::Paused => "已暂停",
            Self::Waiting => "等待冲突处理",
            Self::Form => "确认参数",
            Self::Password => "等待密码",
            Self::Cancelling => "正在取消",
            Self::Commit => "提交中，暂不可中断",
            Self::Completed => "完成",
            Self::Partial => "部分完成",
            Self::Failed => "失败",
            Self::Cancelled => "已取消",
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
}
struct State {
    p: Progress,
    started: Instant,
    baseline: (Duration, u64, u64),
    paused: Duration,
    stop: Option<Instant>,
    answer: Option<(Conflict, bool)>,
    cancel_flag: Option<&'static AtomicBool>,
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
            self.baseline = (self.elapsed(), self.p.bytes, self.p.done)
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
impl Default for Control {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = ((std::process::id() as u64) << 32) | NEXT.fetch_add(1, Ordering::Relaxed);
        Self(Arc::new((
            Mutex::new(State {
                p: Progress {
                    id,
                    stage: "准备".into(),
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
                },
                started: Instant::now(),
                baseline: (Duration::ZERO, 0, 0),
                paused: Duration::ZERO,
                stop: None,
                answer: None,
                cancel_flag: None,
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
        let (since, bytes, done) = s.baseline;
        let secs = p.elapsed.saturating_sub(since).as_secs_f64();
        if secs >= 0.5 && p.bytes > bytes {
            p.rate = Some(((p.bytes - bytes) as f64 / secs) as u64);
        }
        if let Some(total) = p.total
            && total > p.done
            && p.done > done
            && secs >= 1.0
        {
            let eta = secs * (total - p.done) as f64 / (p.done - done) as f64;
            if eta.is_finite() && eta < 31536000.0 {
                p.remaining = Some(Duration::from_secs_f64(eta))
            }
        }
        p
    }
    pub fn pause(&self) {
        let mut s = self.lock();
        if s.p.phase == Phase::Running {
            s.change(Phase::Pausing)
        }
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
        if s.p.phase != Phase::Commit && !s.p.phase.terminal() {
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
        s.change(Phase::Form);
    }
    pub fn waiting_password(&self) {
        let mut s = self.lock();
        if s.p.phase != Phase::Cancelling {
            s.change(Phase::Password)
        }
    }
    pub fn check(&self) -> Result<()> {
        self.update(|_| {})
    }
    pub fn update(&self, change: impl FnOnce(&mut Progress)) -> Result<()> {
        let mut s = self.lock();
        if s.cancel_flag
            .is_some_and(|flag| flag.load(Ordering::Acquire))
            && s.p.phase != Phase::Commit
            && !s.p.phase.terminal()
        {
            s.change(Phase::Cancelling);
        }
        if s.p.phase == Phase::Pausing {
            s.change(Phase::Paused);
        }
        while s.p.phase == Phase::Paused {
            s = self.0.1.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if s.p.phase == Phase::Cancelling || s.p.phase.terminal() {
            return Err(Error::cancelled());
        }
        change(&mut s.p);
        Ok(())
    }
    pub fn stage(&self, label: &str, total: Option<u64>) -> Result<()> {
        self.update(|p| {
            p.stage = label.into();
            p.done = 0;
            p.total = total;
            p.items = 0;
            p.item.clear()
        })?;
        let mut s = self.lock();
        s.baseline = (s.elapsed(), s.p.bytes, 0);
        Ok(())
    }
    pub fn commit(&self) -> Result<()> {
        self.check()?;
        let mut s = self.lock();
        if s.p.phase == Phase::Cancelling {
            return Err(Error::cancelled());
        }
        s.change(Phase::Commit);
        Ok(())
    }
    pub fn ask(&self, collision: Collision) -> Result<(Conflict, bool)> {
        self.check()?;
        let mut s = self.lock();
        if s.p.phase == Phase::Cancelling {
            return Err(Error::cancelled());
        }
        s.p.collision = Some(collision);
        s.change(Phase::Waiting);
        while s.p.phase == Phase::Waiting {
            s = self.0.1.wait(s).unwrap_or_else(|e| e.into_inner())
        }
        s.answer.take().ok_or_else(Error::cancelled)
    }
    pub fn answer(&self, answer: Conflict, all: bool) {
        let mut s = self.lock();
        if s.p.phase == Phase::Waiting {
            s.p.collision = None;
            s.answer = Some((answer, all));
            s.change(Phase::Running);
            self.0.1.notify_all();
        }
    }
}
