use super::*;
use notify::{RecursiveMode, Watcher};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub(super) enum Request {
    Track(Arc<edit::Copy>),
    Forget(String),
}
pub(super) enum Notice {
    Recovered(usize, bool),
    Updated(Arc<edit::Snapshot>),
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
    let dirty = Arc::new(AtomicBool::new(false));
    let events = dirty.clone();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if res.is_err() || res.is_ok_and(|event| !event.kind.is_access()) {
            events.store(true, Ordering::Release);
        }
    })
    .ok();
    let mut copies = HashMap::<String, State>::new();
    let mut touched = Instant::now();
    if let Some(store) = edit::Store::existing()? {
        let saved = store.inventory(c)?;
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
                },
            );
        }
    }
    loop {
        c.check()?;
        match requests.recv_timeout(Duration::from_millis(175)) {
            Ok(Request::Track(copy)) => {
                if !copies.contains_key(copy.id())
                    && let Some(w) = watcher.as_mut()
                {
                    let _ = w.watch(copy.directory(), RecursiveMode::NonRecursive);
                }
                copies.insert(
                    copy.id().into(),
                    State {
                        copy,
                        last: None,
                        inspect: None,
                        reported: None,
                        unavailable: false,
                    },
                );
                dirty.store(true, Ordering::Release);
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
        let notified = dirty.swap(false, Ordering::AcqRel);
        if !notified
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
            if version != state.last {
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
            match state.copy.snapshot(c) {
                Ok(snapshot) if Some(&snapshot.version) == state.last.as_ref() => {
                    state.unavailable = false;
                    state.inspect = None;
                    if snapshot.modified() && state.reported != Some(snapshot.digest) {
                        state.reported = Some(snapshot.digest);
                        if send.send(Notice::Updated(Arc::new(snapshot))).is_err() {
                            return Ok(());
                        }
                    } else if !snapshot.modified() {
                        state.reported = None;
                    }
                }
                // A second save in flight is not a stable version.
                _ => state.inspect = Some(Instant::now()),
            }
        }
    }
}
