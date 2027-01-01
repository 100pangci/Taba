//! F4 uses the same per-window job, cancellation and password flow as other
//! reads. Only a bounded page (or one image) lives in the visible dialog.
use super::*;
use taba_core::viewer::{CONFIRM_STAGE, MAX_STAGED, PageRequest, PictureInfo, SeekTo, Viewer};

const ROWS: usize = 256;
const CODECS: &[&str] = &[
    "viewer.auto",
    "UTF-8",
    "GBK",
    "GB18030",
    "Shift_JIS",
    "Big5",
    "UTF-16LE",
    "UTF-16BE",
    "windows-1252",
];

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    Auto,
    Text,
    Hex,
}

#[derive(Clone)]
struct Options {
    mode: Mode,
    codec: usize,
    seek: SeekTo,
    wrap: Option<usize>,
    rotation: u8,
    zoom: u16,
    query: String,
}
impl Options {
    fn initial(terminal: bool) -> Self {
        Self {
            mode: Mode::Auto,
            codec: 0,
            seek: SeekTo::Offset(0),
            wrap: Some(if terminal { 60 } else { 72 }),
            rotation: 0,
            zoom: 100,
            query: String::new(),
        }
    }
}

struct Document {
    input: Viewer,
    view: View,
    pos: usize,
}
pub(crate) struct Panel {
    source: Arc<Document>,
    settings: Options,
    pub(crate) offset: u64,
    next: u64,
    hit: Option<u64>,
    image: Option<PictureInfo>,
    hex: bool,
    horizontal: usize,
    #[cfg(feature = "viewer-images")]
    pixels: Option<viewer::Picture>,
    pan: (i32, i32),
}

pub(super) struct Work {
    pub(super) owner: Option<u64>,
    wrap: bool,
    job: Action,
}
enum Action {
    Open {
        view: View,
        pos: usize,
        step: i8,
        confirmed: bool,
    },
    Page(Arc<Document>, Options),
    Hash(Arc<Document>, String),
}
fn missing() -> Error {
    Error::option("error.preview")
}
fn image_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "webp"
        )
    })
}

impl Work {
    pub(super) fn name(&self) -> String {
        match &self.job {
            Action::Open { view, pos, .. } => {
                view.at(*pos).map_or_else(String::new, |r| r.id.clone())
            }
            Action::Page(source, _) | Action::Hash(source, _) => source.input.name().to_owned(),
        }
    }

    pub(super) fn label(&self) -> &'static str {
        if matches!(self.job, Action::Hash(..)) {
            "viewer.hash"
        } else {
            "cmd.Preview"
        }
    }

    pub(super) fn perform(
        &self,
        pass: Option<&str>,
        c: &Control,
        terminal: bool,
    ) -> Result<Box<Dialog>> {
        let dialog = match &self.job {
            Action::Open {
                view,
                pos,
                step,
                confirmed,
            } => {
                let mut pos = *pos;
                if *step != 0 {
                    loop {
                        c.check()?;
                        pos = pos.saturating_add_signed(*step as isize);
                        let row = view.at(pos).ok_or_else(|| Error::option("viewer.edge"))?;
                        if !row.dir && !row.link && !row.staging && image_name(&row.id) {
                            break;
                        }
                    }
                }
                let row = view.at(pos).ok_or_else(missing)?;
                if row.dir || row.link || row.staging {
                    return Err(missing());
                }
                let snapshot = view.snapshot_at(pos).ok_or_else(missing)?;
                snapshot.verify(c)?;
                let input = if let Some(a) = &view.catalog.archive {
                    if row.size.is_some_and(|n| n > MAX_STAGED) {
                        return Err(Error::msg(Code::Limit, "viewer.limit"));
                    }
                    if !confirmed
                        && (row.encrypted
                            || edit::protected_chain(a)
                            || row.size.is_none_or(|n| n > CONFIRM_STAGE))
                    {
                        let mut d = Dialog::named(
                            Sheet::ViewStage(pos),
                            "cmd.Preview",
                            &[Button::Close, Button::Confirm],
                        );
                        d.lines.push(row.id.clone());
                        d.message(Message::new(
                            "viewer.stage_cost",
                            [(
                                "size",
                                Argument::Raw(row.size.map(size).unwrap_or_else(|| "?".into())),
                            )],
                        ));
                        d.focus_button(Button::Close);
                        return Ok(Box::new(d));
                    }
                    Viewer::entry(a.clone(), &row.id, pass, c)?
                } else {
                    Viewer::disk(&view.location.place.source.join(&row.id), c)?
                };
                let source = Arc::new(Document {
                    input,
                    view: view.clone(),
                    pos,
                });
                let mut options = Options::initial(terminal);
                if !self.wrap {
                    options.wrap = None;
                }
                let d = display(source, options, c, terminal)?;
                snapshot.verify(c)?;
                d
            }
            Action::Page(source, settings) => {
                display(source.clone(), settings.clone(), c, terminal)?
            }
            Action::Hash(source, reference) => {
                let sums = source.input.checksums(c)?;
                let mut d =
                    Dialog::named(Sheet::Hashes, "viewer.hash", &[Button::Ok, Button::Copy]);
                d.lines
                    .push(source.view.at(source.pos).ok_or_else(missing)?.id.clone());
                let rows = [
                    format!("CRC32    {}", sums.crc32),
                    format!("MD5      {}", sums.md5),
                    format!("SHA-256  {}", sums.sha256),
                ];
                d.copy_text = Some(rows.join("\n"));
                d.lines.extend(rows);
                if !reference.trim().is_empty() {
                    let equal = sums.matches(reference)?;
                    d.message(Message::text(if equal {
                        "viewer.equal"
                    } else {
                        "viewer.different"
                    }));
                }
                d
            }
        };
        c.check()?;
        Ok(Box::new(dialog))
    }
}

fn display(
    source: Arc<Document>,
    settings: Options,
    c: &Control,
    terminal: bool,
) -> Result<Dialog> {
    use Button::*;
    c.begin("stage.preview", Some(source.input.size()))?;
    let input = &source.input;
    let name = source.view.at(source.pos).ok_or_else(missing)?.id.clone();
    let mut d = Dialog::new(Sheet::Preview, "", &[Button::Ok, Copy, ViewPrev, ViewNext]);
    #[cfg(not(feature = "viewer-images"))]
    let _ = terminal;
    let mut problem = None;
    let image = if settings.mode == Mode::Auto {
        match input.picture_info(c) {
            Result::Ok(info) => info,
            Err(e) if matches!(e.code, Code::Corrupt | Code::Limit | Code::Unsupported) => {
                problem = Some(e);
                None
            }
            Err(e) => return Err(e),
        }
    } else {
        None
    };
    let hex = settings.mode == Mode::Hex
        || (settings.mode == Mode::Auto
            && (problem.is_some() || image.is_some() || input.looks_binary(c)?));
    let mut panel = Panel {
        source: source.clone(),
        settings,
        offset: 0,
        next: 0,
        hit: None,
        image,
        hex,
        horizontal: 0,
        #[cfg(feature = "viewer-images")]
        pixels: None,
        pan: (0, 0),
    };
    if let Some(info) = &panel.image {
        let meta = format!(
            "{}  ·  {} × {}  ·  {}  ·  {}",
            info.format,
            info.width,
            info.height,
            size(input.size()),
            info.detail
        );
        d.title(Message::new(
            "viewer.image_title",
            [
                ("name", Argument::Raw(name.clone())),
                ("meta", Argument::Raw(meta.clone())),
            ],
        ));
        d.copy_text = Some(meta.clone());
        d.lines.push(meta);
        #[cfg(feature = "viewer-images")]
        if !terminal {
            let rotation = panel.settings.rotation;
            let (width, height) = if rotation.is_multiple_of(2) {
                (info.width, info.height)
            } else {
                (info.height, info.width)
            };
            match input.render_picture(rotation, width.min(1920), height.min(1440), c) {
                Result::Ok(pixels) => {
                    panel.pixels = Some(pixels);
                    panel.hex = false;
                    d.buttons.extend([ZoomOut, ZoomIn, Rotate]);
                }
                Err(e) if matches!(e.code, Code::Corrupt | Code::Limit | Code::Unsupported) => {
                    problem = Some(e)
                }
                Err(e) => return Err(e),
            }
        }
    }
    if panel.image.is_none() || panel.hex {
        let request = PageRequest {
            seek: panel.settings.seek.clone(),
            rows: ROWS,
            hex: panel.hex,
            wrap: panel.settings.wrap,
            encoding: if panel.settings.codec == 0 {
                None
            } else {
                Some(CODECS[panel.settings.codec].into())
            },
        };
        let page = input.page(&request, c)?;
        if matches!(request.seek, SeekTo::Find { .. }) && page.hit.is_none() {
            return Err(Error::option("viewer.no_match"));
        }
        panel.offset = page.offset;
        panel.next = page.next;
        panel.hit = page.hit;
        if panel.image.is_none() {
            d.title(Message::new(
                if panel.hex {
                    "viewer.hex_title"
                } else {
                    "archive.preview"
                },
                [
                    ("name", Argument::Raw(name)),
                    ("encoding", Argument::Raw(page.encoding.clone())),
                    (
                        "replacement",
                        if page.replacements {
                            Argument::Text("preview.replacement")
                        } else {
                            Argument::Raw(String::new())
                        },
                    ),
                    ("limit", Argument::Raw(String::new())),
                ],
            ));
        }
        if let Some(e) = problem {
            d.message(Message::error(e));
        }
        d.lines.extend(page.lines);
        d.copy_text = Some(page.plain);
        if d.lines.is_empty() {
            d.message(Message::text("nav.preview_empty"));
        }
        if !panel.hex {
            d.buttons.push(ViewFind);
        }
    }
    d.buttons.extend([ViewHex, ViewOptions, ViewHash]);
    if panel.image.is_some() {
        d.buttons.push(ViewExternal);
    }
    d.focus_button(Ok);
    d.viewer = Some(Box::new(panel));
    Result::Ok(d)
}

impl Panel {
    pub(crate) fn hex(&self) -> bool {
        self.hex
    }
    fn toggle_mode(&self) -> Mode {
        if self.image.is_some() || !self.hex {
            Mode::Hex
        } else if image_name(self.source.input.name()) && self.settings.mode == Mode::Hex {
            Mode::Auto
        } else {
            Mode::Text
        }
    }
    pub(crate) fn toggle_label(&self) -> &'static str {
        match self.toggle_mode() {
            Mode::Hex => "viewer.hex",
            Mode::Auto => "viewer.auto",
            Mode::Text => "viewer.text",
        }
    }
    pub(crate) fn picture(&self) -> bool {
        self.image.is_some() && !self.hex
    }
    pub(crate) fn status(&self, lang: Language) -> String {
        let staged = if self.source.input.staged() {
            lang.text("viewer.staged_short")
        } else {
            ""
        };
        if let Some(info) = &self.image {
            if self.hex {
                return format!(
                    "{} × {}  {}  {}",
                    info.width,
                    info.height,
                    staged,
                    lang.text("viewer.image_hex_hint")
                );
            }
            format!(
                "{} × {} · {}% · {}°  {}  {}",
                info.width,
                info.height,
                self.settings.zoom,
                u16::from(self.settings.rotation) * 90,
                staged,
                lang.text("viewer.picture_hint")
            )
        } else {
            let more = if self.next < self.source.input.size() {
                " →"
            } else {
                ""
            };
            let hint = if self.hex() {
                "viewer.hex_hint"
            } else {
                "viewer.hint"
            };
            format!(
                "{}…{} / {}{}  {}  {}",
                self.offset,
                self.next,
                self.source.input.size(),
                more,
                staged,
                lang.text(hint)
            )
        }
    }

    pub(crate) fn line(&self, line: &str) -> String {
        use unicode_segmentation::UnicodeSegmentation;
        use unicode_width::UnicodeWidthStr;
        if self.horizontal == 0 {
            return line.to_owned();
        }
        let mut left = self.horizontal;
        for (i, ch) in line.grapheme_indices(true) {
            if left == 0 {
                return line[i..].to_owned();
            }
            left = left.saturating_sub(ch.width());
        }
        String::new()
    }

    fn form(&self, focus: &str) -> Dialog {
        let mut d = Dialog::named(
            Sheet::ViewOptions,
            "viewer.options",
            &[Button::Ok, Button::ViewHash, Button::Close],
        );
        d.message(Message::text("viewer.options_hint"));
        d.fields = vec![
            Field::text("query", "viewer.query", ""),
            Field::text("line", "viewer.goto", ""),
            Field::text("offset", "viewer.offset", ""),
            Field::choice(
                "mode",
                "viewer.mode",
                ["viewer.auto", "viewer.text", "viewer.hex"],
                self.settings.mode as usize,
            ),
            Field::choice(
                "codec",
                "viewer.codec",
                CODECS.iter().copied(),
                self.settings.codec,
            ),
            Field::check("wrap", "viewer.wrap", self.settings.wrap.is_some()),
            Field::text("reference", "viewer.compare", ""),
        ];
        d.focus = d.fields.iter().position(|f| f.id == focus).unwrap_or(0);
        d
    }

    fn read_form(&self, d: &Dialog, terminal: bool) -> Result<Options> {
        let parse = || Error::option("viewer.position");
        let mut opts = self.settings.clone();
        opts.codec = d.index("codec");
        opts.mode = [Mode::Auto, Mode::Text, Mode::Hex][d.index("mode")];
        opts.wrap = (d.index("wrap") == 1).then_some(if terminal { 60 } else { 72 });
        let (query, line, offset) = (d.get("query"), d.get("line").trim(), d.get("offset").trim());
        if [query, line, offset]
            .iter()
            .filter(|s| !s.is_empty())
            .count()
            > 1
        {
            return Err(parse());
        }
        if opts.mode == Mode::Auto && (opts.codec != 0 || !query.is_empty() || !line.is_empty()) {
            opts.mode = Mode::Text;
        }
        if opts.mode == Mode::Hex && (!line.is_empty() || !query.is_empty()) {
            return Err(parse());
        }
        opts.seek = if !query.is_empty() {
            opts.query = query.into();
            SeekTo::Find {
                from: 0,
                query: query.into(),
            }
        } else if !line.is_empty() {
            SeekTo::Line(
                line.parse::<u64>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(parse)?,
            )
        } else if !offset.is_empty() {
            let n = offset.parse::<u64>().map_err(|_| parse())?;
            if n > self.source.input.size() {
                return Err(parse());
            }
            if self.image.is_some() {
                opts.mode = Mode::Hex;
            }
            SeekTo::Offset(n)
        } else {
            SeekTo::Offset(self.offset)
        };
        Ok(opts)
    }

    fn turn(&self, forward: bool) -> Result<Action> {
        if self.image.is_some() {
            return Ok(Action::Open {
                view: self.source.view.clone(),
                pos: self.source.pos,
                step: if forward { 1 } else { -1 },
                confirmed: false,
            });
        }
        let mut opts = self.settings.clone();
        opts.seek = if forward && self.next < self.source.input.size() {
            SeekTo::Offset(self.next)
        } else if !forward && self.offset > 0 {
            SeekTo::Before(self.offset)
        } else {
            return Err(Error::option("viewer.edge"));
        };
        Ok(Action::Page(self.source.clone(), opts))
    }

    fn external(&self) -> Result<(edits::Origin, Binding)> {
        let view = &self.source.view;
        let pos = self.source.pos;
        let row = view.at(pos).ok_or_else(missing)?;
        if self.image.is_none() || !edit::candidate(&row.id) {
            return Err(Error::option("edit.unsafe"));
        }
        let origin = match &view.catalog.archive {
            Some(a) => edits::Origin::Member(a.clone(), row.id.clone()),
            None => edits::Origin::Disk(view.location.place.source.join(&row.id)),
        };
        let source = view.snapshot_at(pos).ok_or_else(missing)?;
        Ok((
            origin,
            Binding {
                source: Some(source),
                ..Default::default()
            },
        ))
    }
}

impl Ui {
    pub(super) fn open_viewer(&mut self) {
        self.start_view(Action::Open {
            view: self.browser.view.clone(),
            pos: self.browser.pos.cursor,
            step: 0,
            confirmed: false,
        });
    }

    fn start_view(&mut self, job: Action) {
        if self.busy() {
            self.fail(Error::option("error.busy"));
            return;
        }
        let owner = self
            .dialogs
            .last()
            .filter(|d| d.viewer.is_some())
            .map(|d| d.token);
        self.run(Operation::View(Box::new(Work {
            owner,
            job,
            wrap: self.prefs.viewer_wrap,
        })));
    }

    pub(super) fn install_view(&mut self, d: Dialog) {
        if d.viewer.is_some() && self.dialogs.last().is_some_and(|old| old.viewer.is_some()) {
            self.pop();
        }
        self.push(d);
    }

    fn active_panel(&self) -> Result<&Panel> {
        self.dialogs
            .iter()
            .rev()
            .find_map(|d| d.viewer.as_deref())
            .ok_or_else(|| Error::option("error.context"))
    }

    pub(super) fn view_button(&mut self, button: Button) -> Result<bool> {
        let Some(d) = self.dialogs.last() else {
            return Ok(false);
        };
        match (&d.sheet, button) {
            (Sheet::ViewStage(pos), Button::Confirm) => {
                let pos = *pos;
                self.pop();
                self.start_view(Action::Open {
                    view: self.browser.view.clone(),
                    pos,
                    step: 0,
                    confirmed: true,
                });
            }
            (Sheet::ViewExternal, Button::Confirm) => {
                let (origin, binding) = self.active_panel()?.external()?;
                if self.busy() {
                    return Err(Error::option("error.busy"));
                }
                self.pop();
                self.pop();
                self.document_action(edits::Action::Open(origin, edit::Editor::Default), binding);
            }
            (Sheet::ViewOptions, Button::Ok | Button::ViewHash) => {
                let panel = self.active_panel()?;
                let reference = d.get("reference").trim();
                let action = if button == Button::ViewHash || !reference.is_empty() {
                    Action::Hash(panel.source.clone(), reference.to_owned())
                } else {
                    Action::Page(panel.source.clone(), panel.read_form(d, self.terminal)?)
                };
                self.pop();
                self.start_view(action);
            }
            (Sheet::Preview, _) => {
                let Some(panel) = d.viewer.as_deref() else {
                    return Ok(false);
                };
                if !panel.enabled(button) {
                    return Err(Error::option("viewer.edge"));
                }
                let action = match button {
                    Button::ViewFind | Button::ViewOptions => {
                        let form = panel.form(if button == Button::ViewFind {
                            "query"
                        } else {
                            "mode"
                        });
                        self.push(form);
                        return Ok(true);
                    }
                    Button::ViewHash => Action::Hash(panel.source.clone(), String::new()),
                    Button::ViewPrev | Button::ViewNext => {
                        panel.turn(button == Button::ViewNext)?
                    }
                    Button::ViewHex => {
                        let mut settings = panel.settings.clone();
                        settings.mode = panel.toggle_mode();
                        settings.seek = SeekTo::Offset(panel.offset);
                        Action::Page(panel.source.clone(), settings)
                    }
                    Button::ViewExternal => {
                        panel.external()?;
                        let mut confirm = Dialog::named(
                            Sheet::ViewExternal,
                            "viewer.external",
                            &[Button::Close, Button::Confirm],
                        );
                        confirm.lines.push(panel.source.input.name().to_owned());
                        confirm.message(Message::text(if panel.source.input.staged() {
                            "viewer.external_copy"
                        } else {
                            "viewer.external_file"
                        }));
                        confirm.focus_button(Button::Close);
                        self.push(confirm);
                        return Ok(true);
                    }
                    Button::Rotate if panel.picture() => {
                        let mut settings = panel.settings.clone();
                        settings.rotation = (settings.rotation + 1) % 4;
                        Action::Page(panel.source.clone(), settings)
                    }
                    Button::ZoomIn | Button::ZoomOut if panel.picture() => {
                        let panel = self.dialogs.last_mut().unwrap().viewer.as_mut().unwrap();
                        panel.settings.zoom = if button == Button::ZoomIn {
                            (panel.settings.zoom + 25).min(400)
                        } else {
                            panel.settings.zoom.saturating_sub(25).max(25)
                        };
                        panel.pan = (0, 0);
                        self.dirty = true;
                        return Ok(true);
                    }
                    _ => return Ok(false),
                };
                self.start_view(action);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl Panel {
    pub(crate) fn enabled(&self, b: Button) -> bool {
        match b {
            Button::ZoomIn => self.settings.zoom < 400,
            Button::ZoomOut => self.settings.zoom > 25,
            Button::ViewPrev => {
                if self.image.is_some() {
                    self.source.pos > 1
                } else {
                    self.offset > 0
                }
            }
            Button::ViewNext => {
                if self.image.is_some() {
                    self.source.pos < self.source.view.order.len()
                } else {
                    self.next < self.source.input.size()
                }
            }
            _ => true,
        }
    }
}
impl Ui {
    pub(super) fn view_key(&mut self, k: &str) -> bool {
        let Some(d) = self.dialogs.last_mut() else {
            return false;
        };
        let at_default = d.button() == Some(Button::Ok);
        let Some(panel) = d.viewer.as_deref_mut() else {
            return false;
        };
        let b = match k {
            "ctrl-f" if !panel.hex && !panel.picture() => Button::ViewFind,
            "ctrl-g" if !panel.hex && !panel.picture() => {
                let form = panel.form("line");
                self.push(form);
                return true;
            }
            "f2" => Button::ViewOptions,
            "f3" if !panel.settings.query.is_empty() && !panel.hex => {
                let mut opts = panel.settings.clone();
                opts.seek = SeekTo::Find {
                    from: panel.hit.unwrap_or(panel.offset).saturating_add(1),
                    query: opts.query.clone(),
                };
                let action = Action::Page(panel.source.clone(), opts);
                self.start_view(action);
                return true;
            }
            "h" | "ctrl-h" => Button::ViewHex,
            "f6" => Button::ViewHash,
            "ctrl-left" => Button::ViewPrev,
            "ctrl-right" => Button::ViewNext,
            "+" | "=" if panel.picture() => Button::ZoomIn,
            "-" if panel.picture() => Button::ZoomOut,
            "r" if panel.picture() => Button::Rotate,
            "left" | "right" | "up" | "down" if panel.picture() => {
                let (x, y) = &mut panel.pan;
                match k {
                    "left" => *x = (*x + 60).min(8192),
                    "right" => *x = (*x - 60).max(-8192),
                    "up" => *y = (*y + 60).min(8192),
                    _ => *y = (*y - 60).max(-8192),
                }
                self.dirty = true;
                return true;
            }
            "left" | "right" if !panel.picture() && at_default => {
                panel.horizontal = if k == "left" {
                    panel.horizontal.saturating_sub(12)
                } else {
                    use unicode_width::UnicodeWidthStr;
                    let max = d.lines.iter().map(|s| s.width()).max().unwrap_or_default();
                    (panel.horizontal + 12).min(max.saturating_sub(12))
                };
                self.dirty = true;
                return true;
            }
            _ => return false,
        };
        self.press(b);
        true
    }
}

#[cfg(feature = "viewer-images")]
pub struct ImageFrame {
    pub token: u64,
    pub visible: bool,
    pub zoom: u16,
    pub pan: (i32, i32),
    pub pixels: Option<viewer::Picture>,
}

#[cfg(feature = "viewer-images")]
impl Ui {
    /// Move each decoded buffer to the renderer once. The token stays live
    /// while a prompt obscures the image, until it is replaced or dismissed.
    pub fn viewer_frame(&mut self) -> Option<ImageFrame> {
        let top = self.dialogs.last()?.token;
        let d = self.dialogs.iter_mut().rev().find(|d| d.viewer.is_some())?;
        let panel = d.viewer.as_mut()?;
        panel.picture().then(|| ImageFrame {
            token: d.token,
            visible: d.token == top,
            zoom: panel.settings.zoom,
            pan: panel.pan,
            pixels: panel.pixels.take(),
        })
    }
}
