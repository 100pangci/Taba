use super::*;
use notify::{RecursiveMode, Watcher};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::Duration,
};

pub(super) enum Request {
    Track(Arc<edit::Copy>),
    Forget(String),
}
pub(super) enum Notice {
    Recovered(usize, bool),
    Stable {
        snapshot: Arc<edit::Snapshot>,
        prompt: bool,
    },
    Problem(Error),
}
pub(super) struct Monitor {
    pub tx: mpsc::Sender<Request>,
    pub rx: mpsc::Receiver<Notice>,
    cancel: Control,
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
struct State {
    copy: Arc<edit::Copy>,
    last: Option<Stamp>,
    inspect: Option<Instant>,
    reported: Option<[u8; 32]>,
    unavailable: bool,
    retry: Retry,
    running: Option<u64>,
    invalidated: bool,
    follow_up: bool,
}

#[derive(Default)]
struct Retry {
    until: Option<Instant>,
    failures: u32,
}
impl Retry {
    // Same-stamp notifications need only one check. Never move an already
    // scheduled deadline or invalidate a failing read on noise alone.
    fn schedule(&self, changed: bool, notified: bool, pending: bool) -> bool {
        changed || (notified && !pending && self.failures == 0)
    }
    fn ready(&self, now: Instant) -> bool {
        self.until.is_none_or(|t| now >= t)
    }
    fn failed(&mut self, now: Instant) -> bool {
        self.until = Some(now + Duration::from_secs((1 << self.failures.min(5)).min(30)));
        self.failures = self.failures.saturating_add(1);
        self.failures == 3
    }
}

impl Monitor {
    pub fn start() -> Self {
        let (tx, requests) = mpsc::channel();
        let (send, rx) = mpsc::channel();
        let cancel = Control::default();
        let control = cancel.clone();
        std::thread::spawn(move || {
            if let Err(e) = run(&requests, &send, &control) {
                let _ = send.send(Notice::Problem(e));
            }
        });
        Self { tx, rx, cancel }
    }
}

fn run(requests: &mpsc::Receiver<Request>, send: &mpsc::Sender<Notice>, c: &Control) -> Result<()> {
    // A replace or in-place save can leave identical timestamps on a
    // coarse filesystem. Inspect the notified document even on a stamp
    // hit, without hashing unrelated recovered copies.
    let dirty = Arc::new(Mutex::new(HashSet::new()));
    let events = dirty.clone();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        if !event.kind.is_access() {
            let mut dirs = events.lock().unwrap();
            for path in event.paths {
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|s| s.starts_with("document."))
                    && let Some(parent) = path.parent()
                {
                    dirs.insert(parent.to_owned());
                }
            }
        }
    })
    .ok();
    let mut copies = HashMap::<String, State>::new();
    let mut touched = Instant::now();
    let existing =
        edit::Store::existing().and_then(|store| store.map(|store| store.inventory(c)).transpose());
    let saved = match existing {
        Ok(saved) => saved,
        Err(e) => {
            // Temporary failure to read old copies must not disable
            // monitoring for subsequent, successful document opens.
            c.check()?;
            let _ = send.send(Notice::Problem(e));
            None
        }
    };
    if let Some(saved) = saved {
        if !saved.copies.is_empty() || !saved.damaged.is_empty() {
            let _ = send.send(Notice::Recovered(
                saved.copies.len(),
                !saved.damaged.is_empty(),
            ));
        }
        for copy in saved.copies {
            c.check()?;
            // Recovery is opt-in. Do not read all plaintext at startup.
            let last = copy.file_stamp().ok();
            if let Some(w) = watcher.as_mut() {
                let _ = w.watch(copy.directory(), RecursiveMode::NonRecursive);
            }
            copies.insert(
                copy.id().into(),
                State {
                    copy: Arc::new(copy),
                    last,
                    inspect: None,
                    reported: None,
                    unavailable: false,
                    retry: Retry::default(),
                    running: None,
                    invalidated: false,
                    follow_up: false,
                },
            );
        }
    }
    let (completed, results) = mpsc::channel::<(String, u64, Result<edit::Snapshot>)>();
    let mut serial = 0;
    let mut active = 0;
    loop {
        c.check()?;
        match requests.recv_timeout(Duration::from_millis(175)) {
            Ok(Request::Track(copy)) => {
                if !copies.contains_key(copy.id())
                    && let Some(w) = watcher.as_mut()
                {
                    let _ = w.watch(copy.directory(), RecursiveMode::NonRecursive);
                }
                dirty.lock().unwrap().insert(copy.directory().to_owned());
                copies.insert(
                    copy.id().into(),
                    State {
                        copy,
                        last: None,
                        inspect: None,
                        reported: None,
                        unavailable: false,
                        retry: Retry::default(),
                        running: None,
                        invalidated: false,
                        follow_up: false,
                    },
                );
            }
            Ok(Request::Forget(id)) => {
                if let Some(item) = copies.remove(&id)
                    && let Some(w) = watcher.as_mut()
                {
                    let _ = w.unwatch(item.copy.directory());
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
        let notified = std::mem::take(&mut *dirty.lock().unwrap());
        if active == 0
            && notified.is_empty()
            && touched.elapsed() < Duration::from_secs(2)
            && copies.values().all(|s| s.inspect.is_none())
        {
            continue;
        }
        touched = Instant::now();
        for state in copies.values_mut() {
            c.check()?;
            // Watch the directory, since saving through a temporary name
            // invalidates a watch on the old inode. Polling is the fallback.
            let version = state.copy.file_stamp().ok();
            let changed = version != state.last;
            if changed {
                state.retry = Retry::default();
            }
            let notified = notified.contains(state.copy.directory());
            if notified && state.running.is_some() {
                state.follow_up = true;
            }
            if state
                .retry
                .schedule(changed, notified, state.inspect.is_some())
            {
                state.invalidated = true;
                state.last = version;
                state.inspect = Some(Instant::now());
                continue;
            }
            if state
                .inspect
                .is_none_or(|time| time.elapsed() < Duration::from_millis(600))
            {
                continue;
            }
            if state.last.is_none() {
                if state
                    .inspect
                    .is_some_and(|time| time.elapsed() > Duration::from_secs(3))
                {
                    if !state.unavailable {
                        let _ =
                            send.send(Notice::Problem(Error::msg(Code::Changed, "edit.invalid")));
                    }
                    state.unavailable = true;
                    state.inspect = None;
                }
                continue;
            }
            if active >= 3 || state.running.is_some() || !state.retry.ready(Instant::now()) {
                continue;
            }
            serial += 1;
            active += 1;
            state.running = Some(serial);
            state.invalidated = false;
            state.follow_up = false;
            let copy = state.copy.clone();
            let control = c.clone();
            let done = completed.clone();
            std::thread::spawn(move || {
                let result = copy.snapshot(&control);
                let _ = done.send((copy.id().to_owned(), serial, result));
            });
        }
        for (id, ticket, result) in results.try_iter() {
            active -= 1;
            c.check()?;
            let Some(state) = copies.get_mut(&id) else {
                continue;
            };
            if state.running != Some(ticket) {
                continue;
            }
            state.running = None;
            if state.invalidated {
                continue;
            }
            match result {
                Err(error) => {
                    if state.retry.failed(Instant::now()) {
                        let _ = send.send(Notice::Problem(error));
                    }
                }
                Ok(snapshot) if Some(&snapshot.version) == state.last.as_ref() => {
                    state.retry = Retry::default();
                    if state.follow_up && snapshot.version.changed.is_none() {
                        state.inspect = Some(Instant::now());
                        continue;
                    }
                    state.unavailable = false;
                    state.inspect = None;
                    // A same-content replacement still invalidates the previous
                    // inode. Refresh an existing prompt without reopening one
                    // the user deferred. A revert revokes write-back entirely.
                    let prompt = snapshot.modified() && state.reported != Some(snapshot.digest);
                    state.reported = snapshot.modified().then_some(snapshot.digest);
                    if send
                        .send(Notice::Stable {
                            snapshot: Arc::new(snapshot),
                            prompt,
                        })
                        .is_err()
                    {
                        return Ok(());
                    }
                }
                // A second save in flight is not a stable version.
                _ => state.inspect = Some(Instant::now()),
            }
        }
    }
}

#[test]
fn persistent_snapshot_failure_is_bounded_under_noise() {
    let start = Instant::now();
    let mut retry = Retry::default();
    let mut attempts = 0;
    let mut warnings = 0;
    for ms in (0..600_000).step_by(175) {
        let now = start + Duration::from_millis(ms);
        if retry.ready(now) {
            attempts += 1;
            warnings += usize::from(retry.failed(now));
        }
    }
    assert!((23..=25).contains(&attempts));
    assert_eq!(warnings, 1);
    assert!(retry.ready(start + Duration::from_secs(630)));
}

#[test]
fn noise_cannot_postpone_first_read_or_bypass_failed_read_delay() {
    let start = Instant::now();
    let mut retry = Retry::default();
    let mut pending = false;
    let mut reads = 0;
    let mut warnings = 0;
    let mut scheduled = start;
    for ms in (0..600_000).step_by(175) {
        let now = start + Duration::from_millis(ms);
        if retry.schedule(false, true, pending) {
            pending = true;
            scheduled = now
        }
        if pending
            && now.duration_since(scheduled) >= Duration::from_millis(600)
            && retry.ready(now)
        {
            reads += 1;
            warnings += usize::from(retry.failed(now));
        }
    }
    assert!((23..=25).contains(&reads));
    assert_eq!(warnings, 1);
    assert!(retry.schedule(true, false, true));
    assert!(!Retry::default().schedule(false, false, false));
}
