use crate::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
#[derive(Default, Clone)]
pub struct Editor {
    pub text: Secret,
    pub caret: usize,
    pub anchor: usize,
    pub secret: bool,
}
impl Editor {
    pub fn new(value: impl Into<String>, secret: bool) -> Self {
        let text = Secret::new(value.into());
        Self {
            caret: text.len(),
            anchor: 0,
            text,
            secret,
        }
    }
    pub fn set(&mut self, s: impl Into<String>) {
        *self = Self::new(s, self.secret);
    }
    pub fn selection(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }
    pub fn select(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len()
    }
    pub fn copy(&self) -> Option<String> {
        (!self.secret && self.caret != self.anchor).then(|| self.text[self.selection()].to_owned())
    }
    pub fn insert(&mut self, value: &str) {
        let cleaned = Secret::new(
            value
                .chars()
                .filter(|c| !c.is_control())
                .take(32767)
                .collect(),
        );
        let range = self.selection();
        if self.text.len() - range.len() + cleaned.len() > 131072 {
            return;
        }
        self.caret = range.start + cleaned.len();
        self.anchor = self.caret;
        self.text.replace_range(range, &cleaned);
    }
    pub fn move_to(&mut self, position: usize, shift: bool) {
        self.caret = position;
        if !shift {
            self.anchor = position;
        }
    }
    pub fn key(&mut self, key: &str) {
        let shift = key.starts_with("shift-");
        let left = self.text[..self.caret]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i);
        let right = self.text[self.caret..]
            .graphemes(true)
            .next()
            .map_or(self.text.len(), |g| self.caret + g.len());
        match key.trim_start_matches("shift-") {
            "left" => self.move_to(left, shift),
            "right" => self.move_to(right, shift),
            "home" => self.move_to(0, shift),
            "end" => self.move_to(self.text.len(), shift),
            "ctrl-a" => self.select(),
            "backspace" | "delete" => {
                if self.anchor == self.caret {
                    self.anchor = if key == "delete" { right } else { left };
                }
                self.insert("");
            }
            _ => (),
        }
    }
    pub fn byte_for_cell(&self, cell: usize, show: bool) -> usize {
        let mut n = 0;
        for (i, g) in self.text.grapheme_indices(true) {
            let w = if self.secret && !show { 1 } else { g.width() };
            if cell < n + w {
                return if cell - n > w / 2 { i + g.len() } else { i };
            }
            n += w;
        }
        self.text.len()
    }
    pub fn first_cell(&self, width: usize, show: bool) -> usize {
        let offset = (self.cell_at(self.caret, show) + 1).saturating_sub(width);
        let mut first = 0;
        for g in self.text.graphemes(true) {
            if first >= offset {
                break;
            }
            first += if self.secret && !show { 1 } else { g.width() };
        }
        first
    }
    pub fn display(&self, show: bool) -> String {
        if self.secret && !show {
            "•".repeat(self.text.graphemes(true).count())
        } else {
            self.text.to_string()
        }
    }
    pub fn cell_at(&self, byte: usize, show: bool) -> usize {
        if self.secret && !show {
            self.text[..byte].graphemes(true).count()
        } else {
            self.text[..byte].width()
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    #[cfg(feature = "integration")]
    Install,
    #[cfg(feature = "integration")]
    RepairIntegration,
    #[cfg(feature = "integration")]
    Uninstall,
    ViewPrev,
    ViewNext,
    ViewFind,
    ViewOptions,
    ViewHex,
    ViewHash,
    ViewExternal,
    ZoomIn,
    ZoomOut,
    Rotate,
    SaveCopy,
    WriteBack,
    Later,
    Discard,
    Decode,
    Inspect,
    Clean,
    Reopen,
    Reveal,
    Rescue,
    SavePreset,
    ImportPreset,
    ExportPreset,
    Advanced,
    SetPassword,
    Apply,
    Ok,
    Close,
    Browse,
    ChooseFile,
    Up,
    Roots,
    New,
    Go,
    OpenFolder,
    Skip,
    Rename,
    Overwrite,
    Newer,
    Pause,
    Resume,
    Cancel,
    Quit,
    Hide,
    Show,
    Details,
    Explain,
    Expand,
    Collapse,
    Copy,
    Confirm,
    Clear,
    Refresh,
    ClearRecord,
    Retry,
    Password,
    Resolve,
}
impl Button {
    pub(crate) fn enabled(self, phase: Option<Phase>) -> bool {
        match self {
            Self::Pause | Self::Resume => {
                matches!(phase, Some(Phase::Running | Phase::Pausing | Phase::Paused))
            }
            Self::Cancel => phase
                .is_some_and(|p| !p.terminal() && !matches!(p, Phase::Commit | Phase::Cancelling)),
            _ => true,
        }
    }
    pub fn name(self) -> &'static str {
        Language::Chinese.text(self.label_id())
    }
    pub fn label_id(self) -> &'static str {
        match self {
            #[cfg(feature = "integration")]
            Self::Install => "integration.install",
            #[cfg(feature = "integration")]
            Self::RepairIntegration => "integration.repair",
            #[cfg(feature = "integration")]
            Self::Uninstall => "integration.uninstall",
            Self::ViewPrev => "viewer.previous",
            Self::ViewNext => "viewer.next",
            Self::ViewFind => "cmd.Find",
            Self::ViewOptions => "viewer.options",
            Self::ViewHex => "viewer.hex",
            Self::ViewHash => "viewer.hash",
            Self::ViewExternal => "viewer.external",
            Self::ZoomIn => "viewer.zoom_in",
            Self::ZoomOut => "viewer.zoom_out",
            Self::Rotate => "viewer.rotate",
            Self::SaveCopy => "edit.save",
            Self::WriteBack => "edit.write",
            Self::Later => "edit.later",
            Self::Discard => "edit.discard",
            Self::Decode => "zip.preview",
            Self::Inspect => "edit.inspect",
            Self::Clean => "edit.clean",
            Self::Reopen => "cmd.OpenWith",
            Self::Reveal => "cmd.Locate",
            Self::Rescue => "cmd.Salvage",
            Self::SavePreset => "button.save",
            Self::ImportPreset => "preset.import",
            Self::ExportPreset => "preset.export",
            Self::SetPassword => "form.setpass",
            Self::Advanced => "button.advanced",
            Self::Apply => "button.apply",
            Self::Ok => "button.ok",
            Self::Close => "button.cancel",
            Self::Browse => "button.browse",
            Self::ChooseFile => "button.choose",
            Self::Up => "cmd.Up",
            Self::Roots => {
                #[cfg(target_os = "linux")]
                {
                    "button.roots"
                }
                #[cfg(not(target_os = "linux"))]
                {
                    "button.drives"
                }
            }
            Self::New => "form.newdir",
            Self::Go => "nav.go",
            Self::OpenFolder => "button.enter",
            Self::Skip => "form.skip",
            Self::Rename => "form.rename",
            Self::Overwrite => "form.replace",
            Self::Newer => "form.newer",
            Self::Pause => "button.pause",
            Self::Resume => "button.resume",
            Self::Cancel => "button.stop",
            Self::Quit => "button.quit",
            Self::Hide => "button.hide",
            Self::Show => "button.show",
            Self::Details => "button.details",
            Self::Explain => "button.error",
            Self::Expand => "button.expand",
            Self::Collapse => "button.collapse",
            Self::Copy => "nav.copy",
            Self::Confirm => "button.confirm",
            Self::Clear => "nav.clear",
            Self::Refresh => "cmd.Refresh",
            Self::ClearRecord => "button.record",
            Self::Retry => "button.retry",
            Self::Password => "form.password",
            Self::Resolve => "button.resolve",
        }
    }
}
#[derive(Clone)]
pub enum Value {
    Edit(Editor),
    Option(Vec<String>, usize),
    Check(bool),
    Link(Button),
    Line(String),
}
#[derive(Clone)]
pub struct Field {
    pub id: &'static str,
    pub label: String,
    pub value: Value,
    pub disabled: Option<&'static str>,
}
impl Field {
    pub fn text(id: &'static str, label: &str, v: impl Into<String>) -> Self {
        Self {
            id,
            disabled: None,
            label: label.into(),
            value: Value::Edit(Editor::new(v, false)),
        }
    }
    pub fn password(id: &'static str, label: &str) -> Self {
        Self {
            id,
            disabled: None,
            label: label.into(),
            value: Value::Edit(Editor::new("", true)),
        }
    }
    pub fn choice(
        id: &'static str,
        label: &str,
        choices: impl IntoIterator<Item = impl Into<String>>,
        n: usize,
    ) -> Self {
        Self {
            id,
            disabled: None,
            label: label.into(),
            value: Value::Option(choices.into_iter().map(Into::into).collect(), n),
        }
    }
    pub fn check(id: &'static str, label: &str, v: bool) -> Self {
        Self {
            id,
            disabled: None,
            label: label.into(),
            value: Value::Check(v),
        }
    }
    pub fn link(id: &'static str, b: Button) -> Self {
        Self {
            id,
            disabled: None,
            label: b.label_id().into(),
            value: Value::Link(b),
        }
    }
    pub fn line(id: &'static str, label: &str, value: impl Into<String>) -> Self {
        Self {
            id,
            disabled: None,
            label: label.into(),
            value: Value::Line(value.into()),
        }
    }
    pub fn editor(&mut self) -> Option<&mut Editor> {
        if self.disabled.is_some() {
            return None;
        }
        if let Value::Edit(v) = &mut self.value {
            Some(v)
        } else {
            None
        }
    }
    pub fn index(&self) -> usize {
        match self.value {
            Value::Option(_, v) => v,
            Value::Check(v) => usize::from(v),
            _ => 0,
        }
    }
    pub fn choice_label<'a>(&self, lang: Language, n: usize, item: &'a str) -> &'a str {
        match self.id {
            "member" => item,
            "preset" | "default_preset" if n > 0 => item,
            "language" if n > 0 => item,
            _ => lang.text(item),
        }
    }
    pub fn render(&self, show: bool) -> String {
        match &self.value {
            Value::Edit(v) => v.display(show),
            Value::Option(opts, n) => format!(
                "‹ {} ›",
                self.choice_label(Language::Chinese, *n, &opts[*n])
            ),
            Value::Check(v) => format!(
                "[{}] {}",
                if *v { "x" } else { " " },
                Language::Chinese.text(&self.label)
            ),
            Value::Link(b) => b.name().into(),
            Value::Line(text) => text.clone(),
        }
    }
}
pub enum Sheet {
    #[cfg(feature = "integration")]
    Integration(Box<crate::system_integration::Panel>),
    Management(Arc<management::DialogState>),
    CopyRange(u64, u64),
    CopyConfirm(u64, u64, Arc<std::collections::HashSet<String>>),
    TransferExit,
    TransferExport(Arc<transfer::FileSet>),
    Document(DocumentDialog),
    Packing(Box<packing::Form>),
    Salvage(PathBuf),
    Repair(PathBuf),
    Message,
    Help,
    Open,
    Directory {
        dir: PathBuf,
        paths: Vec<PathBuf>,
    },
    NewDir,
    Find,
    Extract {
        arc: Arc<Archive>,
        scopes: Vec<ExtractionScope>,
    },
    Progress,
    Reading(u64),
    Details,
    Conflict,
    ConfirmOverwrite,
    Password {
        job: bool,
    },
    Exit,
    ReviewExit,
    Preview,
    ViewOptions,
    ViewStage(usize),
    ViewExternal,
    Hashes,
    Tasks,
    History,
    Destinations(Vec<PathBuf>),
    Settings,
    Layout,
    Add {
        sources: Vec<PathBuf>,
    },
    Advanced,
    SetPassword,
    Delete {
        arc: Arc<Archive>,
        req: DeleteRequest,
        summary: usize,
        hidden: Vec<String>,
    },
    Confirm,
    SavePreset,
    PresetFile {
        export: Option<Box<Preset>>,
    },
    BatchEdit,
    BatchOverwrite,
    #[cfg(any(windows, target_os = "linux"))]
    Test {
        source: PathBuf,
    },
    Batch {
        test: bool,
        paths: Vec<PathBuf>,
    },
    QueuePassword {
        job: String,
        request: String,
    },
    QueueResolve {
        job: String,
        request: String,
    },
    QueueDetails {
        job: String,
    },
    QueueClear {
        job: String,
    },
    QueueRetry {
        job: String,
        child: String,
    },
    QueueActions {
        job: Option<String>,
        child: Option<String>,
    },
    QueueLimit,
    QueueArm {
        job: String,
    },
    QueueArmConfirm {
        job: String,
        action: String,
        seconds: u64,
    },
    QueueExport {
        job: String,
    },
}
pub(crate) struct RecoveryHint {
    pub target: Option<PathBuf>,
    pub plan: Option<Arc<rar::RecoveryPlan>>,
}
pub(crate) struct Suggestion(pub Control, pub mpsc::Receiver<Result<RecoveryHint>>);
impl Drop for Suggestion {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
/// Keep the key and parameters for each dynamic line. A filename equal
/// to a translated label is still just data.
#[derive(Clone, Debug)]
pub(crate) enum Argument {
    Raw(String),
    Error(Box<Error>),
    Series(Vec<Message>, &'static str),
    Compression(Box<Compression>),
    Collision(CollisionInfo),
    WorkerStage(String),
    WorkerKey(String),
    WorkerError(String),
    Text(&'static str),
    Count(&'static str, usize),
}

#[derive(Clone, Debug)]
pub(crate) struct Message {
    key: &'static str,
    arguments: Vec<(&'static str, Argument)>,
}

impl Message {
    pub(crate) fn value(value: Argument) -> Self {
        Self::new("display.value", [("value", value)])
    }
    pub(crate) fn raw(text: impl Into<String>) -> Self {
        Self::value(Argument::Raw(text.into()))
    }
    pub(crate) fn text(key: &'static str) -> Self {
        Self::new(key, [])
    }
    pub(crate) fn error(error: Error) -> Self {
        Self::value(Argument::Error(Box::new(error)))
    }
    pub(crate) fn pair(key: &'static str, value: impl ToString) -> Self {
        Self::new(
            "display.pair",
            [
                ("label", Argument::Text(key)),
                ("value", Argument::Raw(value.to_string())),
            ],
        )
    }
    pub(crate) fn new<const N: usize>(
        key: &'static str,
        arguments: [(&'static str, Argument); N],
    ) -> Self {
        Self {
            key,
            arguments: arguments.into(),
        }
    }
    pub(crate) fn render(&self, lang: Language) -> String {
        let values: Vec<_> = self
            .arguments
            .iter()
            .map(|(name, value)| {
                let text = match value {
                    Argument::Raw(s) => std::borrow::Cow::Borrowed(s.as_str()),
                    Argument::Error(e) => std::borrow::Cow::Owned(lang.diagnostic(e)),
                    Argument::WorkerKey(id) => std::borrow::Cow::Borrowed(lang.text(id)),
                    Argument::WorkerStage(stage) => {
                        std::borrow::Cow::Borrowed(lang.history_label(stage))
                    }
                    Argument::WorkerError(err) => {
                        std::borrow::Cow::Owned(lang.history_diagnostic(err))
                    }
                    Argument::Collision(info) => std::borrow::Cow::Owned(info.render(lang)),
                    Argument::Compression(c) => std::borrow::Cow::Owned(c.describe_in(lang)),
                    Argument::Series(parts, separator) => std::borrow::Cow::Owned(
                        parts
                            .iter()
                            .map(|m| m.render(lang))
                            .collect::<Vec<_>>()
                            .join(separator),
                    ),
                    Argument::Text(id) => std::borrow::Cow::Borrowed(lang.text(id)),
                    Argument::Count(id, n) => std::borrow::Cow::Owned(lang.count(id, *n)),
                };
                (*name, text)
            })
            .collect();
        let args: Vec<_> = values.iter().map(|(k, s)| (*k, s.as_ref())).collect();
        lang.format(self.key, &args)
    }
    #[cfg(test)]
    pub(crate) fn key(&self) -> &'static str {
        self.key
    }
}

pub struct Dialog {
    pub(crate) extent: Option<(i32, i32)>,
    pub(crate) viewer: Option<Box<view_ui::Panel>>,
    pub(crate) suggestion: Option<Suggestion>,
    pub(crate) recovery: Option<Arc<rar::RecoveryPlan>>,
    pub(crate) target_edited: bool,
    pub(crate) binding: Binding,
    pub(crate) settings_base: Option<Arc<Preferences>>,
    pub(crate) preview_theme: Option<ThemeChoice>,
    pub(crate) backend_lookup: Option<(usize, mpsc::Receiver<(bool, PathBuf)>)>,
    /// Captured when the form opens. A background navigation cannot change
    /// how relative destination names are resolved at submission.
    pub directory: PathBuf,
    pub token: u64,
    pub title: String,
    pub(crate) title_message: Option<Message>,
    pub(crate) queue_children: Option<(String, usize)>,
    pub(crate) queue_range: Option<std::ops::Range<usize>>,
    pub(crate) messages: Vec<(usize, Message)>,
    pub sheet: Sheet,
    pub lines: Vec<String>,
    pub(crate) display_lines: usize,
    pub(crate) flow: scene::Flow,
    pub(crate) rar_pending: bool,
    pub fields: Vec<Field>,
    // Physical rows can contain a path editor and an inline browse button.
    pub(crate) field_rows: Vec<usize>,
    pub(crate) first_field_row: usize,
    pub(crate) visible_field_rows: usize,
    pub buttons: Vec<Button>,
    pub focus: usize,
    pub top: usize,
    pub show: bool,
    /// Last rendered inline message. The typed source survives language
    /// changes and is also used by the full diagnostic view.
    pub error: String,
    pub(crate) problem: Option<(Language, Message)>,
    pub(crate) invalid_field: Option<&'static str>,
    pub chosen: usize,
    pub browse_key: &'static str,
    pub continuation: Option<(Control, Option<Secret>)>,
    pub(crate) previewed: Option<usize>,
    pub(crate) destination_read: Option<crate::picker::DestinationRead>,
    pub(crate) rename_check: Option<crate::range::RenameCheck>,
    pub(crate) delivery: Option<PathBuf>,
    pub(crate) smart_parent: Option<PathBuf>,
    pub(crate) mapping_detail: Option<(Arc<Archive>, Arc<SmartPlan>)>,
    pub(crate) mapping_read: Option<crate::range::MappingRead>,
    pub(crate) pack_preview: Option<crate::range::PackRead>,
    pub(crate) space: Option<crate::range::SpaceRead>,
    pub options: Option<usize>,
    pub option_cursor: usize,
    pub copy_text: Option<String>,
    pub(crate) pack_page: usize,
    pub(crate) pack_focus: [usize; 4],
    pub(crate) automatic_name: String,
    pub(crate) active_writer: Option<(Format, Level)>,
    pub(crate) writer_drafts: Vec<(Format, Level, Vec<Field>)>,
    pub advanced: Vec<Field>,
    pub reveal_until: Option<Instant>,
}
impl Dialog {
    pub(crate) fn salvage(source: PathBuf, binding: Binding) -> Self {
        let target = source.with_extension("salvaged");
        let mut d = Dialog::named(
            Sheet::Salvage(source.clone()),
            "salvage.title",
            &[Button::Ok, Button::Close],
        );
        d.message(Message::new(
            "display.source",
            [("path", Argument::Raw(source.display().to_string()))],
        ));
        d.message(Message::text("salvage.prompt"));
        d.fields = vec![Field::text(
            "output",
            "salvage.dest",
            target.display().to_string(),
        )];
        d.binding = binding;
        d
    }
    pub(crate) fn recovery_hint(&mut self, hint: Result<RecoveryHint>) {
        self.lines.truncate(1);
        self.messages.retain(|(index, _)| *index == 0);
        match hint {
            Ok(RecoveryHint { target, plan }) => {
                if !self.target_edited
                    && self.get("output").is_empty()
                    && let Some(path) = target
                    && let Some(editor) = self.fields[0].editor()
                {
                    editor.set(path.display().to_string());
                }
                if let Some(plan) = plan {
                    self.message(Message::new(
                        "recovery.summary",
                        [
                            ("total", Argument::Raw(plan.data_count.to_string())),
                            ("valid", Argument::Raw(plan.valid_data.to_string())),
                            ("size", Argument::Raw(size(plan.required_bytes))),
                        ],
                    ));
                    for (label, names) in [
                        ("recovery.missing", &plan.missing),
                        ("recovery.corrupt", &plan.damaged),
                        ("recovery.available", &plan.usable),
                        ("recovery.unusable", &plan.unusable),
                    ] {
                        if !names.is_empty() {
                            self.message(Message::pair(label, names.join(", ")));
                        }
                    }
                    if !plan.single() {
                        self.fields[0].label = "recovery.destination".into();
                        self.message(Message::text("recovery.group_hint"));
                    } else {
                        self.message(Message::text("form.rev"));
                    }
                    if plan.output_exists {
                        self.message(Message::text("recovery.output_conflict"));
                    }
                    if let Err(err) = plan.check() {
                        self.message(Message::error(err));
                    }
                    self.recovery = Some(plan);
                } else {
                    self.message(Message::text("form.single"));
                }
            }
            Err(e) => self.message(Message::error(e)),
        }
    }
    pub(crate) fn set_problem(&mut self, lang: Language, message: Message) {
        self.error = message.render(lang);
        self.problem = Some((lang, message));
    }
    pub(crate) fn clear_problem(&mut self) {
        self.problem = None;
        self.error.clear();
    }
    pub(crate) fn render_problem(&mut self, lang: Language) {
        if let Some((previous, message)) = &mut self.problem
            && *previous != lang
        {
            self.error = message.render(lang);
            *previous = lang;
        }
    }
    pub(crate) fn title(&mut self, message: Message) {
        self.title = message.render(Language::Chinese);
        self.title_message = Some(message);
    }
    pub(crate) fn message(&mut self, message: Message) {
        // Preserve the full, unwrapped base text for non-rendering consumers.
        // The scene re-renders the parameters when the user changes language.
        if message.key == "display.value"
            && matches!(message.arguments.first(), Some((_, Argument::Raw(_))))
        {
            let Some((_, Argument::Raw(value))) = message.arguments.into_iter().next() else {
                unreachable!()
            };
            self.lines.push(value);
        } else {
            let base = message.render(Language::Chinese);
            self.messages.push((self.lines.len(), message));
            self.lines.push(base);
        }
    }
    pub(crate) fn space_row(&self) -> Option<usize> {
        self.messages.last().and_then(|(row, msg)| {
            matches!(msg.key, "display.free_space" | "display.shared_space").then_some(*row)
        })
    }
    pub(super) fn clear_space_line(&mut self) {
        if let Some((row, msg)) = self.messages.last()
            && *row + 1 == self.lines.len()
            && matches!(
                msg.key,
                "display.free_space" | "display.shared_space" | "display.no_space_info"
            )
        {
            self.lines.pop();
            self.messages.pop();
        }
    }
    pub(crate) fn set_message(&mut self, row: usize, message: Message) {
        self.lines[row] = message.render(Language::Chinese);
        match self
            .messages
            .binary_search_by_key(&row, |(index, _)| *index)
        {
            Ok(i) => self.messages[i].1 = message,
            Err(i) => self.messages.insert(i, (row, message)),
        }
    }
    pub(crate) fn conflict_start(&self) -> Option<usize> {
        if !matches!(self.sheet, Sheet::Conflict | Sheet::QueueResolve { .. }) {
            return None;
        }
        self.messages.windows(4).find_map(|rows| {
            let labels = [
                "task.existing",
                "task.file_info",
                "task.incoming",
                "task.file_info",
            ];
            rows.iter()
                .zip(labels)
                .enumerate()
                .all(|(offset, ((i, msg), key))| *i == rows[0].0 + offset && msg.key == key)
                .then_some(rows[0].0)
        })
    }
    pub(crate) fn translated(&self, row: usize, lang: Language) -> Option<String> {
        self.messages
            .binary_search_by_key(&row, |(i, _)| *i)
            .ok()
            .map(|index| self.messages[index].1.render(lang))
    }
    pub(crate) fn selectable_records(&self) -> bool {
        self.edit_table().is_some()
            || matches!(self.sheet, Sheet::History | Sheet::Destinations(_))
            || (matches!(self.sheet, Sheet::Tasks)
                && self.buttons.contains(&Button::Details)
                && self
                    .queue_range
                    .as_ref()
                    .is_none_or(|range| !range.is_empty()))
    }
    /// Scrolling is in rendered lines. Selection in history, task and folder
    /// lists stays indexed by the original logical records.
    pub(crate) fn scroll_last(&self) -> usize {
        if let Some(range) = self.queue_range.as_ref().filter(|range| !range.is_empty()) {
            return range.end - 1;
        }
        self.display_lines.max(self.lines.len()).saturating_sub(1)
    }
    pub(crate) fn scroll_first(&self) -> usize {
        self.queue_range
            .as_ref()
            .filter(|range| !range.is_empty())
            .map_or(0, |range| range.start)
    }
    /// Keep the ID for rendering in the active language. The original text
    /// remains available to callers which read the dialog without rendering it.
    pub(crate) fn named(sheet: Sheet, id: &'static str, buttons: &[Button]) -> Self {
        let mut dialog = Self::new(sheet, Language::Chinese.text(id), buttons);
        dialog.title_message = Some(Message::new(id, []));
        dialog
    }
    pub fn new(sheet: Sheet, title: impl Into<String>, buttons: &[Button]) -> Self {
        Self {
            viewer: None,
            directory: PathBuf::new(),
            token: 0,
            title: title.into(),
            title_message: None,
            queue_children: None,
            queue_range: None,
            messages: Vec::new(),
            sheet,
            lines: Vec::new(),
            display_lines: 0,
            flow: scene::Flow::default(),
            rar_pending: false,
            suggestion: None,
            recovery: None,
            target_edited: false,
            binding: Binding::default(),
            extent: None,
            settings_base: None,
            preview_theme: None,
            backend_lookup: None,
            fields: Vec::new(),
            field_rows: Vec::new(),
            first_field_row: 0,
            visible_field_rows: 0,
            buttons: buttons.to_vec(),
            focus: 0,
            top: 0,
            show: false,
            error: String::new(),
            problem: None,
            invalid_field: None,
            chosen: 0,
            browse_key: "path",
            continuation: None,
            previewed: None,
            destination_read: None,
            rename_check: None,
            delivery: None,
            smart_parent: None,
            mapping_detail: None,
            mapping_read: None,
            pack_preview: None,
            space: None,
            options: None,
            option_cursor: 0,
            copy_text: None,
            pack_page: 0,
            pack_focus: [0; 4],
            automatic_name: String::new(),
            active_writer: None,
            writer_drafts: Vec::new(),
            advanced: vec![],
            reveal_until: None,
        }
    }
    pub fn index(&self, id: &str) -> usize {
        self.fields
            .iter()
            .find(|v| v.id == id)
            .map_or(0, |v| v.index())
    }
    pub fn get(&self, id: &str) -> &str {
        self.fields
            .iter()
            .find_map(|f| {
                if f.id == id
                    && let Value::Edit(v) = &f.value
                {
                    Some(v.text.as_str())
                } else {
                    None
                }
            })
            .unwrap_or("")
    }
    pub fn set(&mut self, id: &str, s: impl Into<String>) {
        if let Some(f) = self
            .fields
            .iter_mut()
            .find(|v| v.id == id)
            .and_then(Field::editor)
        {
            f.set(s)
        }
    }
    // The last tab stop is drawn next to a long inline diagnostic. Keep the
    // existing command row fixed, even on the six-button directory sheet.
    pub fn has_details(&self) -> bool {
        self.error.width() > 56
    }
    pub(crate) fn focus_pack_error(&mut self, error: &Error) {
        let (page, id) = match self.sheet {
            Sheet::SetPassword => (
                0,
                if self.get("pass") != self.get("again") {
                    "again"
                } else {
                    "pass"
                },
            ),
            Sheet::Add { .. } => match error.diagnostic_id().unwrap_or_default() {
                "model.threads" | "model.gzip_threads" => (1, "threads"),
                "model.algorithm" => (1, "algorithm"),
                "model.dictionary" | "model.rar_dictionary" | "model.power" => (1, "dict"),
                "model.solid" => (1, "solid"),
                "model.sfx" => (1, "sfx"),
                "model.rev" => (1, "rev"),
                "model.recovery" | "settings.number" => (1, "recovery"),
                "model.minimum" | "model.volume" | "model.capacity" | "model.unit" => (0, "volume"),
                "model.names"
                | "model.rar_password"
                | "model.zip_password"
                | "model.password"
                | "form.password_preset"
                | "form.password_mismatch" => (0, "set_password"),
                "nav.pattern_limit" | "nav.invalid_pattern" | "create.filter_empty" => {
                    (2, "include")
                }
                _ => match self.invalid_field {
                    Some(id) => (self.pack_page, id),
                    None => return,
                },
            },
            _ => return,
        };
        if let Some(index) = self
            .fields
            .iter()
            .position(|f| f.id == id && f.disabled.is_none())
        {
            self.pack_focus[self.pack_page] = self.focus;
            self.pack_page = page;
            self.focus = index;
            self.invalid_field = Some(id);
        }
    }
    pub(crate) fn visible_field(&self, f: &Field) -> bool {
        if !matches!(self.sheet, Sheet::Add { .. }) {
            return true;
        }
        match f.id {
            "name" | "path" | "browse" | "preset" => self.pack_page == 0,
            "advanced" => self.pack_page <= 1,
            "delete_sources" | "test_after" => self.pack_page == 3,
            "include" | "exclude" | "import_preset" | "export_preset" => self.pack_page == 2,
            "volume" | "unit" => self.pack_page == 0 && f.disabled.is_none(),
            "dict" | "algorithm" | "threads" | "solid" | "recovery" | "rev" | "cache" | "sfx" => {
                self.pack_page == 1 && f.disabled.is_none()
            }
            _ => self.pack_page == 0,
        }
    }
    pub(crate) fn layout_fields(&mut self, terminal: bool, visible: usize, paired: bool) {
        self.field_rows.clear();
        self.visible_field_rows = visible;
        let mut count = 0usize;
        for field in &self.fields {
            if !self.visible_field(field) {
                self.field_rows.push(usize::MAX);
                continue;
            }
            if terminal
                || !(paired && matches!(field.id, "level" | "advanced" | "unit"))
                    && !matches!(
                        field.value,
                        Value::Link(Button::Browse | Button::ChooseFile)
                    )
            {
                count += 1;
            }
            self.field_rows.push(count.saturating_sub(1));
        }
        self.first_field_row = self.first_field_row.min(count.saturating_sub(visible));
        if let Some(&row) = self.field_rows.get(self.focus)
            && row != usize::MAX
        {
            self.first_field_row = self
                .first_field_row
                .min(row)
                .max((row + 1).saturating_sub(visible));
        }
    }
    pub(crate) fn scroll_fields(&mut self, delta: isize) -> bool {
        let count = self
            .field_rows
            .iter()
            .rev()
            .find(|n| **n != usize::MAX)
            .map_or(0, |n| n + 1);
        let first = self
            .first_field_row
            .saturating_add_signed(delta)
            .min(count.saturating_sub(self.visible_field_rows));
        if first == self.first_field_row || self.fields.len() != self.field_rows.len() {
            return false;
        }
        self.first_field_row = first;
        let visible = first..first + self.visible_field_rows;
        if self
            .field_rows
            .get(self.focus)
            .is_some_and(|row| !visible.contains(row))
        {
            self.focus = self
                .field_rows
                .iter()
                .zip(&self.fields)
                .position(|(row, f)| {
                    visible.contains(row)
                        && f.disabled.is_none()
                        && !matches!(f.value, Value::Line(_))
                })
                .unwrap_or(self.fields.len());
        }
        true
    }
    pub fn n(&self) -> usize {
        self.fields.len() + self.buttons.len() + usize::from(self.has_details())
    }
    pub fn focus_button(&mut self, b: Button) {
        if let Some(i) = self.buttons.iter().position(|v| *v == b) {
            self.focus = self.fields.len() + i;
        }
    }
    pub fn button(&self) -> Option<Button> {
        if self.focus == self.fields.len() + self.buttons.len() && self.has_details() {
            return Some(Button::Explain);
        }
        self.focus
            .checked_sub(self.fields.len())
            .and_then(|i| self.buttons.get(i).copied())
    }
    pub fn tab(&mut self, delta: isize) {
        for _ in 0..self.n() {
            self.focus = (self.focus as isize + delta).rem_euclid(self.n() as isize) as usize;
            if self.fields.get(self.focus).is_none_or(|f| {
                self.visible_field(f) && f.disabled.is_none() && !matches!(f.value, Value::Line(_))
            }) {
                break;
            }
        }
    }
    pub fn step(&mut self, delta: isize) -> bool {
        if self
            .fields
            .get(self.focus)
            .is_some_and(|v| v.disabled.is_some())
        {
            return false;
        }
        match self.fields.get_mut(self.focus).map(|f| &mut f.value) {
            Some(Value::Option(items, i)) => {
                *i = (*i as isize + delta).rem_euclid(items.len() as isize) as usize;
                true
            }
            Some(Value::Check(v)) => {
                *v = !*v;
                true
            }
            _ => false,
        }
    }
    pub fn edit(&mut self) -> Option<&mut Editor> {
        self.fields.get_mut(self.focus)?.editor()
    }
}
