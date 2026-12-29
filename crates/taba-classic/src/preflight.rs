//! Read-only command preflight. Dropping a receiver invalidates the request
//! even when the OS has not yet returned from a blocked metadata call.
use crate::*;

#[derive(Clone, Default)]
pub(super) struct Binding {
    pub source: Option<SourceSnapshot>,
    pub external: Option<Arc<transfer::Incoming>>,
    pub engine: Option<rar::ProbeIdentity>,
}

impl Binding {
    pub fn verify(&self, c: &Control) -> Result<()> {
        if let Some(input) = &self.external {
            input.verify(c)?;
        }
        if let Some(source) = &self.source {
            source.verify(c)?;
        }
        if self.engine.as_ref().is_some_and(|e| !e.current()) {
            return Err(engine_changed());
        }
        c.check()
    }
}

pub(super) fn engine_changed() -> Error {
    Error::msg(Code::Changed, "error.stale")
}

type Prepared = Option<(Vec<PathBuf>, bool)>;

pub(super) struct Pending {
    pub control: Control,
    intent: Cmd,
    context: (u64, u64, usize),
    engine: Option<rar::ProbeIdentity>,
    reply: mpsc::Receiver<Result<Prepared>>,
    redraw: Instant,
}

impl Ui {
    fn selection_key(&self) -> (u64, u64, usize) {
        let b = &self.browser;
        (b.generation, b.selection_revision, b.pos.cursor)
    }

    pub(super) fn stop_preflight(&mut self) {
        if let Some(p) = self.preflight.take() {
            p.control.cancel();
            self.message = self.language().text("error.cancelled").into();
            self.dirty = true;
        }
    }

    pub(super) fn prepare(&mut self, cmd: Cmd, engine: Option<rar::ProbeIdentity>) {
        self.stop_preflight();
        self.close_menu();
        self.dirty = true;
        let cursor_only = matches!(
            cmd,
            Cmd::Enter | Cmd::OpenWith | Cmd::OpenArchive | Cmd::Preview | Cmd::Locate
        );
        let Some(source) = self.browser.snapshot(cursor_only) else {
            self.execute(cmd);
            return;
        };
        // A thread in an uninterruptible syscall cannot be reclaimed by Esc.
        // Keep at most two source readers, including cancelled ones.
        self.source_readers.retain(|h| !h.is_finished());
        if self.source_readers.len() >= 2 {
            self.message = self.language().text("source.busy").into();
            return;
        }
        let paths = cmd == Cmd::Add
            || (matches!(cmd, Cmd::Extract | Cmd::Test) && self.batch_count().is_some());
        let c = Control::default();
        let (tx, reply) = mpsc::channel();
        self.preflight = Some(Pending {
            control: c.clone(),
            intent: cmd,
            context: self.selection_key(),
            engine: engine.clone(),
            reply,
            redraw: Instant::now(),
        });
        self.message = self.language().text("source.pending").into();
        #[cfg(test)]
        let delay = self.source_gate.take();
        self.source_readers.push(std::thread::spawn(move || {
            #[cfg(test)]
            if let Some((started, release)) = delay {
                let _ = started.send(());
                let _ = release.recv_timeout(std::time::Duration::from_secs(5));
            }
            let result = (|| {
                if engine.is_some_and(|e| !e.current()) {
                    return Err(engine_changed());
                }
                if paths {
                    Ok(Some(source.paths(&c)?))
                } else {
                    source.verify(&c)?;
                    Ok(None)
                }
            })();
            let _ = tx.send(result);
        }));
    }

    pub(super) fn poll_preflight(&mut self) {
        let Some(p) = &self.preflight else { return };
        if p.context != self.selection_key() || self.menu.is_some() || !self.dialogs.is_empty() {
            self.stop_preflight();
            self.message = self.language().text("error.context").into();
            return;
        }
        let result = match p.reply.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(Error::msg(Code::Internal, "task.worker_error"))
            }
            Err(mpsc::TryRecvError::Empty) => {
                if p.redraw.elapsed().as_millis() >= 80 {
                    self.dirty = true;
                    self.preflight.as_mut().unwrap().redraw = Instant::now();
                }
                return;
            }
        };
        let p = self.preflight.take().unwrap();
        self.dirty = true;
        self.message.clear();
        let cmd = p.intent;
        if cmd == Cmd::Repair && p.engine != self.rar_identity {
            self.message = self.language().text("error.stale").into();
            return;
        }
        match result {
            Err(error) => {
                if cmd == Cmd::Repair {
                    self.reset_rar();
                }
                self.message = self.language().diagnostic(&error);
            }
            Ok(prepared) => self.dispatch(cmd, prepared),
        }
    }
}
