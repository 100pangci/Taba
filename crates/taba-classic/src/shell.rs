//! Explicit desktop launches enter the existing tabs, forms and task runner.
//! Callers validate existence on a worker before delivery. These entry points
//! only inspect request structure and controller state. A successful return
//! accepts a request for review and never grants overwrite or deletion.
use super::*;
use taba_core::integration::{Action, Launch};

struct Sources {
    input: Arc<transfer::Incoming>,
    first_directory: bool,
}

pub(super) struct Pending {
    action: Action,
    paths: Vec<PathBuf>,
    directory: PathBuf,
    tab: u64,
    control: Control,
    reply: Option<mpsc::Receiver<Result<Sources>>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.control.snapshot().phase.terminal() {
            self.control.cancel();
            self.control.finish(Phase::Cancelled);
        }
    }
}

fn validate(request: &Launch) -> Result<()> {
    request.validate()?;
    for path in &request.paths {
        if path.to_str().is_none() && request.action != Action::Open {
            return Err(Error::option("integration.protocol").at(path));
        }
        if request.action != Action::Open && path.parent().is_none() {
            return Err(Error::option("integration.unavailable").at(path));
        }
        if matches!(request.action, Action::Add | Action::Quick) {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| Error::option("integration.unavailable").at(path))?;
            // Creation uses portable member names. Reject unsupported names
            // whole, without interpreting punctuation as list delimiters.
            validate_component(name).map_err(|e| e.at(path))?;
        }
    }
    Ok(())
}

impl Ui {
    /// Create one desktop window. No-path launches retain desktop resume.
    /// The first explicit source occupies the initial tab immediately.
    pub fn from_launch(request: Launch, prefs: Preferences) -> Result<Self> {
        validate(&request)?;
        if request.paths.is_empty() {
            return Ok(Self::desktop(None, prefs));
        }
        let mut ui = Self::empty(false, prefs);
        if request.action == Action::Open {
            ui.check_launch_tabs(request.paths.len() - 1)?;
            ui.load(
                Place::disk(&request.paths[0]).into(),
                Travel::Visit,
                None,
                None,
                false,
            );
            ui.open_launch_tabs(&request.paths[1..], false)?;
        } else {
            let directory = request.paths[0].parent().unwrap().to_owned();
            ui.load(
                Place::disk(&directory).into(),
                Travel::Visit,
                None,
                None,
                false,
            );
            ui.prepare_shell(request, directory);
        }
        Ok(ui)
    }

    /// Append tabs in an existing desktop window. Rejection leaves its
    /// tabs, modal state and running work unchanged. Window routing, including
    /// `new_window`, belongs to the caller.
    pub fn open_launch(&mut self, request: Launch) -> Result<()> {
        validate(&request)?;
        if self.terminal {
            return Err(Error::option("integration.unavailable"));
        }
        if self.busy()
            || self.is_loading()
            || self.shell_pending.is_some()
            || !self.dialogs.is_empty()
            || self.menu.is_some()
            || self.native.is_some()
            || self.capture.is_some()
            || self.exit
            || self.pending_exit
        {
            return Err(Error::msg(Code::Conflict, "integration.busy"));
        }
        if request.action == Action::Open {
            if request.paths.is_empty() {
                self.check_launch_tabs(1)?;
                self.tab_command(Cmd::NewTab);
            } else {
                self.open_launch_tabs(&request.paths, true)?;
            }
        } else {
            let directory = request.paths[0].parent().unwrap().to_owned();
            self.open_launch_tabs(std::slice::from_ref(&directory), true)?;
            self.prepare_shell(request, directory);
        }
        Ok(())
    }

    fn prepare_shell(&mut self, request: Launch, directory: PathBuf) {
        let control = Control::default();
        let reply = if matches!(request.action, Action::Add | Action::Quick) {
            let (tx, rx) = mpsc::channel();
            let paths = request.paths.clone();
            let c = control.clone();
            self.readers.latest(ReadKind::Launch, move || {
                let result = (|| {
                    let input = Arc::new(transfer::Incoming::read(paths, &c)?);
                    let first = &input.paths()[0];
                    let first_directory = std::fs::symlink_metadata(first)
                        .map_err(|e| Error::io(e, first))?
                        .is_dir();
                    c.check()?;
                    Ok(Sources {
                        input,
                        first_directory,
                    })
                })();
                let _ = tx.send(result);
            });
            Some(rx)
        } else {
            None
        };
        self.shell_pending = Some(Pending {
            action: request.action,
            paths: request.paths,
            directory,
            tab: self.tab_id(),
            control,
            reply,
        });
        self.dirty = true;
    }

    pub(super) fn stop_shell(&mut self) {
        self.shell_pending = None;
    }

    pub(super) fn shell_loading(&self) -> bool {
        self.shell_pending
            .as_ref()
            .is_some_and(|request| request.tab == self.tab_id())
    }

    pub(super) fn poll_shell(&mut self) {
        let Some(pending) = &self.shell_pending else {
            return;
        };
        if self.exit || self.pending_exit || !self.tabs.order.contains(&pending.tab) {
            self.stop_shell();
            return;
        }
        // A request owns its receiving tab. Other dialogs and native pickers
        // keep control until dismissed, including exit confirmation.
        if self.tab_id() != pending.tab
            || self.nav.is_some()
            || self.busy()
            || self.preflight.is_some()
            || self.picker_job.is_some()
            || self.saves.blocked()
            || !self.dialogs.is_empty()
            || self.menu.is_some()
            || self.native.is_some()
            || self.capture.is_some()
        {
            return;
        }
        if self.browser.archive().is_some() || self.browser.place().source != pending.directory {
            self.stop_shell();
            self.fail(Error::option("error.context"));
            return;
        }
        let sources = match &pending.reply {
            None => None,
            Some(rx) => match rx.try_recv() {
                Ok(Ok(sources)) => Some(sources),
                Err(mpsc::TryRecvError::Empty) => return,
                result => {
                    let error = match result {
                        Ok(Err(error)) => error,
                        _ => Error::msg(Code::Internal, "task.worker_error"),
                    };
                    self.stop_shell();
                    self.fail(error);
                    return;
                }
            },
        };
        let mut pending = self.shell_pending.take().unwrap();
        pending.control.finish(Phase::Completed);
        match pending.action {
            Action::Here | Action::Named | Action::Extract => {
                let mode = match pending.action {
                    Action::Here => batch::LaunchBatchMode::Here,
                    Action::Named => batch::LaunchBatchMode::Named,
                    _ => batch::LaunchBatchMode::Editable,
                };
                self.integration_batch_form(
                    std::mem::take(&mut pending.paths),
                    mode,
                    pending.directory.clone(),
                );
            }
            Action::Add | Action::Quick => {
                let sources = sources.unwrap();
                self.extended(
                    Cmd::Add,
                    Some((sources.input.paths().to_vec(), sources.input.directory())),
                );
                let d = self.dialogs.last_mut().unwrap();
                d.binding.source = None;
                d.binding.external = Some(sources.input.clone());
                d.directory.clone_from(&pending.directory);
                d.set("path", pending.directory.to_str().unwrap());
                if pending.action == Action::Quick {
                    // A quick request always describes one ordinary ZIP.
                    // Split volumes, filters and automatic presets would
                    // change the advertised output or omit selected sources.
                    actions::apply_preset(
                        d,
                        &Preset {
                            format: Format::Zip,
                            ..Default::default()
                        },
                    );
                    for field in &mut d.fields {
                        if field.id == "preset"
                            && let Value::Option(_, index) = &mut field.value
                        {
                            *index = 0;
                        }
                    }
                    d.set(
                        "name",
                        suggested_name(
                            &sources.input.paths()[..1],
                            sources.first_directory,
                            Format::Zip,
                        ),
                    );
                }
                // Existing persistent jobs cannot retain an Incoming lease.
                // The existing foreground worker rechecks the exact roots.
                d.fields.retain(|field| field.id != "background");
                self.changed();
                self.dialogs
                    .last_mut()
                    .unwrap()
                    .message(Message::text("task.background_unsupported"));
            }
            Action::Open => unreachable!("open requests have no deferred form"),
        }
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests;
