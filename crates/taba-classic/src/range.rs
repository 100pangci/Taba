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
        let special = scopes.iter().any(|s| matches!(s.scope, Scope::Resolve(_)));
        let Some(choice) = scopes.get_mut(index) else {
            d.set_problem(lang, Message::text("hint.range"));
            return;
        };
        let s = &choice.selection;
        d.messages.clear();
        let scope_id = choice.label_id();
        d.lines = vec![arc.logical_name()];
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
        if special && choice.scope == Scope::Archive {
            let range = scope_line(None);
            d.message(range);
            d.message(Message::text("extract.choose_policy"));
            return;
        }
        let policy = if let Scope::Resolve(p) = choice.scope {
            Some(p)
        } else {
            None
        };
        if choice.summary.is_none() {
            if policy.is_some() || arc.entries.len() > sync_limit {
                let (tx, result) = mpsc::channel();
                let control = Control::default();
                let (c, source, selection) = (control.clone(), arc.clone(), s.clone());
                self.readers.latest(ReadKind::Mapping, move || {
                    if c.check().is_err() {
                        return;
                    }
                    let result = if let Some(p) = policy {
                        p.plan(&source, &c).map(|plan| plan.summary())
                    } else {
                        mapping_summary_with_control(&source, &selection, &c)
                    };
                    let _ = tx.send(result);
                });
                d.mapping_read = Some(MappingRead {
                    index,
                    control,
                    result,
                });
                let range = scope_line(None);
                d.message(range);
                d.message(Message::text("hint.check"));
                return;
            }
            match mapping_summary(arc, s) {
                Ok(v) => choice.summary = Some(v),
                Err(e) => {
                    let range = scope_line(None);
                    d.message(range);
                    d.set_problem(lang, Message::error(e));
                    return;
                }
            }
        }
        if let Some(summary) = &choice.summary {
            let examples = summary.examples.join("  /  ");
            let warnings = arc.warnings;
            let range = scope_line(Some(summary));
            d.message(range);
            d.message(Message::new(
                if policy.is_some() {
                    "extract.policy_preview"
                } else {
                    "display.output"
                },
                [("examples", Argument::Raw(examples))],
            ));
            if warnings != 0 {
                d.message(Message::new(
                    "archive.extract_warning",
                    [("code", Argument::Raw(format!("{warnings:X}")))],
                ));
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

/// One advisory capacity query per form. The receiver lives with the form,
/// so a late answer cannot be applied to a new dialog or edited path.
pub(crate) struct SpaceRead {
    destination: PathBuf,
    cache: Option<PathBuf>,
    control: Control,
    reply: Option<mpsc::Receiver<Result<(u64, u64)>>>,
    message: Option<Message>,
}
impl Drop for SpaceRead {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

impl Ui {
    pub(super) fn refresh_space(&mut self) {
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        if !matches!(d.sheet, Sheet::Extract { .. } | Sheet::Add { .. }) {
            return;
        }
        d.clear_space_line();
        if d.get("path").is_empty() {
            d.space = None;
            return;
        }
        let destination = resolve_input(&d.directory, d.get("path"));
        let cache = d.advanced.iter().find_map(|field| match &field.value {
            Value::Edit(edit) if field.id == "cache" && !edit.text.trim().is_empty() => {
                Some(resolve_input(&d.directory, edit.text.trim()))
            }
            _ => None,
        });
        if let Some(state) = d.space.as_ref()
            && state.destination == destination
            && state.cache == cache
        {
            if let Some(msg) = state.message.clone()
                && d.range_ready()
                && !d.rar_pending
            {
                d.message(msg);
            }
            return;
        }

        let control = Control::default();
        let c = control.clone();
        let (tx, rx) = mpsc::channel();
        d.space = Some(SpaceRead {
            destination: destination.clone(),
            cache: cache.clone(),
            control,
            reply: Some(rx),
            message: None,
        });
        self.readers.latest(ReadKind::Space, move || {
            let read = || {
                c.check()?;
                let target = available_space(&destination)?;
                c.check()?;
                let staging = cache
                    .as_deref()
                    .map(available_space)
                    .transpose()?
                    .unwrap_or(target);
                Ok((target, staging))
            };
            let _ = tx.send(read());
        });
    }

    pub(super) fn poll_space(&mut self) {
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        if !d.range_ready() || d.rar_pending {
            return;
        }
        let Some(state) = d.space.as_mut() else {
            return;
        };
        let Some(rx) = &state.reply else { return };
        let message = match rx.try_recv() {
            Ok(Ok((target, _))) if state.cache.is_none() => Message::new(
                "display.shared_space",
                [("target", Argument::Raw(size(target)))],
            ),
            Ok(Ok((target, staging))) => Message::new(
                "display.free_space",
                [
                    ("target", Argument::Raw(size(target))),
                    ("stage", Argument::Raw(size(staging))),
                ],
            ),
            Err(mpsc::TryRecvError::Empty) => return,
            _ => Message::text("display.no_space_info"),
        };
        state.reply = None;
        state.message = Some(message.clone());
        d.message(message);
        self.dirty = true;
    }
}

type PackSample = Result<(usize, Vec<String>)>;
pub(crate) struct PackRead {
    key: (PathBuf, String, String),
    control: Control,
    reply: mpsc::Receiver<PackSample>,
    pub result: Option<PackSample>,
}
impl Drop for PackRead {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

impl Ui {
    pub(super) fn refresh_pack_preview(&mut self) {
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        let Sheet::Add { sources } = &d.sheet else {
            return;
        };
        let (format, _) = actions::format_and_level(d);
        let Ok(path) = request::create_destination(d, format) else {
            d.pack_preview = None;
            return;
        };
        let key = (
            path,
            d.get("include").to_owned(),
            d.get("exclude").to_owned(),
        );
        if d.pack_preview
            .as_ref()
            .is_some_and(|state| state.key == key)
        {
            return;
        }
        let sources = sources.clone();
        let names = d.binding.external.as_ref().map(|e| e.names().to_vec());
        let (tx, reply) = mpsc::channel();
        let control = Control::default();
        let c = control.clone();
        d.pack_preview = Some(PackRead {
            key: key.clone(),
            control,
            reply,
            result: None,
        });
        self.readers.latest(ReadKind::PackPreview, move || {
            let read = || {
                c.check()?;
                let filter = NameFilter::new(
                    &actions::pack_patterns(&key.1),
                    &actions::pack_patterns(&key.2),
                )?;
                creation_preview(&sources, names.as_deref(), &key.0, &filter, &c)
            };
            let _ = tx.send(read());
        });
    }
    pub(super) fn poll_pack_preview(&mut self) {
        let Some(state) = self
            .dialogs
            .last_mut()
            .and_then(|d| d.pack_preview.as_mut())
        else {
            return;
        };
        if state.result.is_some() {
            return;
        }
        state.result = Some(match state.reply.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(Error::option("task.stale")),
        });
        self.dirty = true;
    }
}

pub(crate) struct RenameCheck {
    original: PathBuf,
    name: String,
    after: Instant,
    control: Control,
    reply: Option<mpsc::Receiver<Result<PathBuf>>>,
    result: Option<Result<PathBuf>>,
}
impl Drop for RenameCheck {
    fn drop(&mut self) {
        self.control.cancel();
    }
}
impl Dialog {
    pub(super) fn allow_manual_name(&mut self, path: &str) {
        self.fields
            .push(Field::text("rename_to", "extract.rename_to", ""));
        self.rename_check = Some(RenameCheck {
            original: path.into(),
            name: String::new(),
            after: Instant::now(),
            control: Control::default(),
            reply: None,
            result: None,
        });
    }
    pub(super) fn manual_name(&self) -> Result<Option<&str>> {
        let name = self.get("rename_to");
        if name.is_empty() {
            return Ok(None);
        }
        if self.index("all") == 1 {
            return Err(Error::option("extract.single_name"));
        }
        let check = self
            .rename_check
            .as_ref()
            .filter(|v| v.name == name)
            .and_then(|v| v.result.as_ref())
            .ok_or_else(|| Error::option("hint.check"))?;
        check.as_ref().map_err(Clone::clone)?;
        Ok(Some(name))
    }
    pub(super) fn name_hint(&self, lang: Language) -> Option<String> {
        let read = self.rename_check.as_ref()?;
        if read.name.is_empty() {
            return None;
        }
        if self.index("all") == 1 {
            return Some(lang.text("extract.single_name").into());
        }
        Some(match &read.result {
            Some(Ok(path)) => path.display().to_string(),
            Some(Err(e)) => Message::error(e.clone()).render(lang),
            None => lang.text("hint.check").into(),
        })
    }
}
impl Ui {
    pub(super) fn poll_rename(&mut self) {
        let Some(d) = self.dialogs.last_mut().filter(|d| d.rename_check.is_some()) else {
            return;
        };
        let name = d.get("rename_to").to_owned();
        let read = d.rename_check.as_mut().unwrap();
        if read.name != name {
            read.control.cancel();
            read.name = name;
            read.control = Control::default();
            read.after = Instant::now() + std::time::Duration::from_millis(180);
            read.reply = None;
            read.result = None;
            self.dirty = true;
        }
        if read.name.is_empty() || read.result.is_some() || Instant::now() < read.after {
            return;
        }
        if let Some(rx) = &read.reply {
            read.result = Some(match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Ok(r) => r,
                _ => Err(Error::option("task.worker_error")),
            });
            read.reply = None;
            d.clear_problem();
            self.dirty = true;
        } else {
            let (tx, rx) = mpsc::channel();
            read.reply = Some(rx);
            let original = read.original.clone();
            let control = read.control.clone();
            let name = read.name.clone();
            self.readers.latest(ReadKind::Rename, move || {
                let _ = tx.send(rename_destination(&original, &name, &control));
            });
        }
    }
}
