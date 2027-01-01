//! Both interfaces use these forms. The reply belongs to the dialog that
//! requested it. Dropping that dialog cannot deliver an old result to another.
use super::*;
use taba_core::integration::{
    self, Action, Choices, EXTENSIONS, Operation, Revision, Selection, Status,
};

pub struct Panel(Page);
enum Page {
    Working(Work),
    Editable(Status),
    Review {
        op: Operation,
        choices: Choices,
        revision: Revision,
    },
    Failed,
}
struct Work {
    writing: bool,
    control: Control,
    reply: mpsc::Receiver<Result<Status>>,
}
impl Drop for Work {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

fn panel(page: Page, buttons: &[Button]) -> Dialog {
    Dialog::named(
        Sheet::Integration(Box::new(Panel(page))),
        "integration.title",
        buttons,
    )
}

fn selected(form: &Dialog) -> Selection {
    Selection {
        extensions: EXTENSIONS
            .iter()
            .filter(|id| form.index(id) != 0)
            .map(|s| s.to_string())
            .collect(),
        actions: Action::ALL
            .into_iter()
            .filter(|action| form.index(action.key()) != 0)
            .collect(),
    }
}

fn editable(info: Status) -> Dialog {
    let removing = info.interrupted && !info.registered;
    let selection = if !info.registered && !info.interrupted {
        Selection::all()
    } else {
        info.selection.clone()
    };
    let mut buttons = Vec::new();
    if !info.interrupted {
        buttons.push(if info.registered {
            Button::Apply
        } else {
            Button::Install
        });
    }
    if info.registered {
        buttons.push(Button::RepairIntegration);
    }
    if info.registered || removing {
        buttons.push(Button::Uninstall);
    }
    buttons.extend([Button::Refresh, Button::Close]);
    let message = info.message();
    let summary = Message::new(
        "integration.summary",
        [
            ("changed", Argument::Raw(info.changed.to_string())),
            ("missing", Argument::Raw(info.missing.len().to_string())),
            ("foreign", Argument::Raw(info.foreign.len().to_string())),
        ],
    );
    let mut form = panel(Page::Editable(info), &buttons);
    form.message(Message::text(message));
    form.message(summary);
    form.message(Message::text("integration.default"));
    if removing {
        return form;
    }
    form.message(Message::text(if cfg!(windows) {
        "integration.deployment"
    } else {
        "integration.file_managers"
    }));
    for action in Action::ALL {
        form.fields.push(Field::check(
            action.key(),
            action.label(),
            selection.actions.contains(&action),
        ));
    }
    for &extension in EXTENSIONS {
        form.fields.push(Field::check(
            extension,
            extension,
            selection.extensions.contains(extension),
        ));
    }
    form
}

fn review(
    op: Operation,
    button: Button,
    selection: Selection,
    revision: Revision,
) -> Result<Dialog> {
    let remove = op == Operation::Uninstall;
    if !remove && selection == Selection::default() {
        return Err(Error::option("integration.selection"));
    }
    let count = Argument::Raw(selection.extensions.len().to_string());
    let menus = Argument::Raw(selection.actions.len().to_string());
    let summary = if remove {
        Message::new(
            "integration.remove",
            [("extensions", count), ("menus", menus)],
        )
    } else {
        Message::new(
            "integration.confirm",
            [
                ("operation", Argument::Text(button.label_id())),
                ("extensions", count),
                ("menus", menus),
            ],
        )
    };
    let extensions = selection
        .extensions
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let actions = selection
        .actions
        .iter()
        .map(|a| Message::text(a.label()))
        .collect::<Vec<_>>();
    let choices = if remove {
        Choices::default()
    } else {
        Choices {
            extensions: Some(selection.extensions),
            actions: Some(selection.actions),
        }
    };
    let mut dialog = panel(
        Page::Review {
            op,
            choices,
            revision,
        },
        &[Button::Close, button],
    );
    dialog.title(Message::text("integration.apply"));
    dialog.message(summary);
    if !extensions.is_empty() {
        dialog.message(Message::pair("integration.extensions", extensions));
    }
    for action in actions {
        dialog.message(action);
    }
    dialog.message(Message::text("integration.default"));
    Ok(dialog)
}

impl Ui {
    pub(super) fn integration_panel(&mut self) {
        self.manage_registration(Operation::Status, Choices::default(), None);
    }

    fn manage_registration(&mut self, op: Operation, choices: Choices, previous: Option<Revision>) {
        let control = Control::default();
        let worker = control.clone();
        let (send, reply) = mpsc::channel();
        let writing = op != Operation::Status;
        let mut wait = panel(
            Page::Working(Work {
                writing,
                control,
                reply,
            }),
            &[Button::Close],
        );
        wait.message(Message::text(if writing {
            "integration.working"
        } else {
            "integration.wait"
        }));
        self.push(wait);
        self.readers.latest(ReadKind::Integration, move || {
            let _ = send.send(integration::manage_if(
                op,
                choices,
                previous.as_ref(),
                &worker,
            ));
        });
    }

    pub(super) fn cancel_integration_write(&mut self) -> bool {
        for dialog in &mut self.dialogs {
            if let Sheet::Integration(panel) = &dialog.sheet
                && let Page::Working(work) = &panel.0
                && work.writing
            {
                work.control.cancel();
                dialog.set_message(0, Message::text("integration.cancel"));
                self.dirty = true;
                return true;
            }
        }
        false
    }

    pub(super) fn poll_integration(&mut self) {
        let Some(Sheet::Integration(active)) = self.dialogs.last().map(|d| &d.sheet) else {
            return;
        };
        let Page::Working(work) = &active.0 else {
            return;
        };
        let result = match work.reply.try_recv() {
            Ok(value) => value,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(Error::msg(Code::Internal, "task.worker_error"))
            }
        };
        self.pop();
        match result {
            Ok(info) => self.push(editable(info)),
            Err(e) => {
                self.push(panel(Page::Failed, &[Button::Refresh, Button::Close]));
                self.fail(e);
            }
        }
    }

    pub(super) fn integration_button(&mut self, b: Button) -> Result<bool> {
        let Some(form) = self.dialogs.last() else {
            return Ok(false);
        };
        let Sheet::Integration(active) = &form.sheet else {
            return Ok(false);
        };
        if !form.buttons.contains(&b) {
            return Ok(true);
        }
        match (&active.0, b) {
            (Page::Editable(_) | Page::Failed, Button::Refresh) => {
                self.pop();
                self.integration_panel();
            }
            (Page::Editable(info), button) => {
                let op = match button {
                    Button::Install | Button::Apply => Operation::Install,
                    Button::RepairIntegration => Operation::Repair,
                    Button::Uninstall => Operation::Uninstall,
                    _ => return Ok(true),
                };
                let selection = if op == Operation::Uninstall {
                    info.removal_scope()
                } else {
                    selected(form)
                };
                self.push(review(op, button, selection, info.revision.clone())?);
            }
            (
                Page::Review {
                    op,
                    choices,
                    revision,
                },
                Button::Install | Button::Apply | Button::RepairIntegration | Button::Uninstall,
            ) => {
                let (op, choices, revision) = (*op, choices.clone(), revision.clone());
                self.pop();
                self.pop();
                self.manage_registration(op, choices, Some(revision));
            }
            _ => {}
        }
        Ok(true)
    }
}
