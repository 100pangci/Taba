//! An extraction preview belongs to its form, never to the current cursor.
//! Cached, trivial previews need no scan. For a large subtree, return to the
//! event loop while the core de-duplicates parents and resolves the mapping.
use crate::*;

pub(crate) struct MappingRead {
    index: usize,
    control: Control,
    result: mpsc::Receiver<Result<MappingSummary>>,
}
impl Drop for MappingRead {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

impl Dialog {
    pub fn range_ready(&self) -> bool {
        !matches!(self.sheet, Sheet::Extract { .. }) || self.previewed == Some(self.index("scope"))
    }
}
impl Ui {
    pub(super) fn refresh_mapping(&mut self) {
        self.refresh_mapping_with_limit(8_192)
    }
    pub(super) fn refresh_mapping_with_limit(&mut self, sync_limit: usize) {
        let lang = self.language();
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        let index = d.index("scope");
        let Sheet::Extract { arc, scopes } = &mut d.sheet else {
            return;
        };
        if d.previewed == Some(index) || d.mapping_read.as_ref().is_some_and(|r| r.index == index) {
            return;
        }
        // Dropping the receiver cancels an obsolete computation. A late
        // answer cannot attach to another scope or a new copy of this form.
        d.mapping_read = None;
        d.previewed = None;
        d.top = 0;
        let Some(choice) = scopes.get_mut(index) else {
            d.set_problem(lang, Message::text("hint.range"));
            return;
        };
        let s = &choice.selection;
        let name = choice.label();
        d.messages.clear();
        let scope_id = choice.label_id();
        d.lines = vec![
            arc.path.display().to_string(),
            format!("起点 /{}   ·   {name}", s.base),
        ];
        let scope_line = |summary: Option<&MappingSummary>| {
            Message::new(
                "display.range",
                [
                    ("base", Argument::Raw(s.base.clone())),
                    ("name", Argument::Text(scope_id)),
                    (
                        "count",
                        summary.map_or_else(
                            || Argument::Raw(String::new()),
                            |sum| {
                                Argument::Series(
                                    vec![
                                        Message::raw("   "),
                                        Message::value(Argument::Count("entries", sum.count)),
                                    ],
                                    "",
                                )
                            },
                        ),
                    ),
                ],
            )
        };
        d.messages.push((1, scope_line(choice.summary.as_ref())));
        if choice.summary.is_none() {
            if arc.entries.len() > sync_limit {
                let (tx, result) = mpsc::channel();
                let control = Control::default();
                let (c, source, selection) = (control.clone(), arc.clone(), s.clone());
                self.readers.push(std::thread::spawn(move || {
                    let _ = tx.send(mapping_summary_with_control(&source, &selection, &c));
                }));
                d.mapping_read = Some(MappingRead {
                    index,
                    control,
                    result,
                });
                d.message(Message::text("hint.check"));
                return;
            }
            match mapping_summary(arc, s) {
                Ok(v) => choice.summary = Some(v),
                Err(e) => {
                    d.set_problem(lang, Message::error(e));
                    return;
                }
            }
        }
        if let Some(summary) = &choice.summary {
            d.messages[0] = (1, scope_line(Some(summary)));
            d.messages.push((
                2,
                Message::new(
                    "display.output",
                    [("examples", Argument::Raw(summary.examples.join("  /  ")))],
                ),
            ));
            d.lines[1].push_str(&format!("   {} 项", summary.count));
            d.lines
                .push(format!("输出  {}", summary.examples.join("  /  ")));
            if arc.warnings != 0 {
                d.messages.push((
                    3,
                    Message::new(
                        "archive.extract_warning",
                        [("code", Argument::Raw(format!("{:X}", arc.warnings)))],
                    ),
                ));
                d.lines
                    .push(format!("包头警告 0x{:X}，请核对提取结果。", arc.warnings));
            }
            d.previewed = Some(index);
        }
    }
    pub fn mapping_pending(&self) -> bool {
        self.dialogs
            .last()
            .is_some_and(|d| d.mapping_read.is_some())
    }
    pub(super) fn poll_mapping(&mut self) {
        let lang = self.language();
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        let Some(reader) = &d.mapping_read else {
            return;
        };
        let index = reader.index;
        let reply = match reader.result.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(Error::msg(Code::Internal, "task.mapping_error"))
            }
        };
        d.mapping_read = None;
        if d.index("scope") != index {
            return;
        }
        if let Sheet::Extract { scopes, .. } = &mut d.sheet {
            match reply {
                Ok(v) => {
                    scopes[index].summary = Some(v);
                    self.refresh_mapping();
                }
                Err(e) => {
                    d.lines.truncate(2);
                    d.set_problem(lang, Message::error(e))
                }
            }
            // Reflow may move fields or buttons beneath a held mouse button.
            // Keep the editor identity. Recreating it here would select all
            // text and destroy an IME composition while the user types.
            self.capture = None;
            self.last_click = None;
            self.dirty = true;
        }
    }
}
