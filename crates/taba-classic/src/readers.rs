//! Bound obsolete reads, including threads stuck inside a syscall after Esc.
//! The UI owns all scheduling. A worker never runs while holding a queue lock.
use std::{mem::discriminant, path::PathBuf, thread::JoinHandle};

#[derive(PartialEq, Eq)]
pub(super) enum ReadKind {
    List(PathBuf),
    Completion,
    Tree,
    Size,
    Space,
    PackPreview,
    SmartTarget,
    Rename,
    Picker,
    Engine,
    Recovery,
    Help,
    Mapping,
    Batch,
    #[cfg(feature = "integration")]
    Integration,
    #[cfg(feature = "integration")]
    Launch,
}

type Work = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub(super) struct Readers {
    running: Vec<(Option<ReadKind>, JoinHandle<()>)>,
    queued: Vec<(ReadKind, Work)>,
}

impl Readers {
    /// Only for work whose owner has already superseded the old request
    /// (cancelled its control or dropped its reply channel). Keep the latest
    /// request for each independent UI component, never a FIFO of old views.
    pub(super) fn latest(&mut self, kind: ReadKind, work: impl FnOnce() + Send + 'static) {
        self.queued
            .retain(|(k, _)| discriminant(k) != discriminant(&kind));
        self.queued.push((kind, Box::new(work)));
        self.poll();
    }

    /// Queue RPCs have their own admission checks. Never coalesce a confirmed
    /// command with a later poll or discard it when the dialog closes.
    pub(super) fn track(&mut self, handle: JoinHandle<()>) {
        self.running.push((None, handle));
    }

    pub(super) fn poll(&mut self) {
        self.running.retain(|(_, handle)| !handle.is_finished());
        for i in (0..self.queued.len()).rev() {
            let kind = &self.queued[i].0;
            let mut active = self
                .running
                .iter()
                .filter_map(|(k, _)| k.as_ref())
                .filter(|k| discriminant(*k) == discriminant(kind));
            // Give a different destination a chance even when a previous
            // directory is unavailable. Repeated Enter on the same source
            // cannot consume that second reader.
            if let Some(first) = active.next()
                && (matches!(kind, ReadKind::List(_)) && first == kind || active.next().is_some())
            {
                continue;
            }
            let (kind, work) = self.queued.swap_remove(i);
            // Failure drops the sender. The existing UI receiver surfaces the
            // failure instead of a thread creation panic on the event loop.
            if let Ok(handle) = std::thread::Builder::new().spawn(work) {
                self.running.push((Some(kind), handle));
            }
        }
    }

    pub(super) fn cancel_listing(&mut self) {
        self.queued.retain(|(k, _)| !matches!(k, ReadKind::List(_)));
    }

    pub(super) fn drain(&mut self) -> impl Iterator<Item = JoinHandle<()>> + '_ {
        self.queued.clear();
        self.running.drain(..).map(|(_, handle)| handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };

    fn slot(readers: &mut Readers, path: &str) -> mpsc::Sender<()> {
        let (started, wait) = mpsc::channel();
        let (release, receive) = mpsc::channel();
        readers.latest(ReadKind::List(path.into()), move || {
            started.send(()).unwrap();
            let _ = receive.recv_timeout(Duration::from_secs(5));
        });
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        release
    }

    #[test]
    fn stalled_navigation_reserves_a_different_destination_and_only_keeps_the_last_request() {
        let mut readers = Readers::default();
        let (tx, rx) = mpsc::channel();
        let a = slot(&mut readers, "a");
        for i in 0..100 {
            let tx = tx.clone();
            readers.latest(ReadKind::List("a".into()), move || tx.send(i).unwrap());
        }
        assert_eq!((readers.running.len(), readers.queued.len()), (1, 1));
        let b = slot(&mut readers, "b");
        for i in 100..200 {
            let tx = tx.clone();
            readers.latest(ReadKind::List(i.to_string().into()), move || {
                tx.send(i).unwrap()
            });
        }
        assert_eq!((readers.running.len(), readers.queued.len()), (2, 1));
        assert!(rx.try_recv().is_err());
        b.send(()).unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        while !readers.queued.is_empty() {
            assert!(Instant::now() < until);
            readers.poll();
            std::thread::yield_now();
        }
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 199);
        readers.latest(ReadKind::List("a".into()), move || tx.send(200).unwrap());
        readers.cancel_listing();
        a.send(()).unwrap();
        for h in readers.drain() {
            h.join().unwrap();
        }
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}
