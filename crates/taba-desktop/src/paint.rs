use super::*;
use gpui_component::{Sizable, input::Input as TextBox};
use taba_classic::{Cmd, Decoration, Role, Target, Tile};
#[cfg(windows)]
const UI_FONT: &str = "Microsoft YaHei UI";
#[cfg(windows)]
const SYMBOL_FONT: &str = "Segoe UI Symbol";
#[cfg(not(windows))]
const UI_FONT: &str = "Noto Sans CJK SC";
#[cfg(not(windows))]
const SYMBOL_FONT: &str = UI_FONT;
pub(super) fn ui_font(cx: &App) -> &'static str {
    // Some Linux renderers choose the thinnest face from a variable CJK
    // collection. Prefer the static regular family when it is installed.
    #[cfg(target_os = "linux")]
    if cx
        .text_system()
        .all_font_names()
        .iter()
        .any(|name| name == "Source Han Sans CN")
    {
        return "Source Han Sans CN";
    }
    #[cfg(windows)]
    let _ = cx;
    UI_FONT
}
fn checkbox(p: &taba_classic::Palette, checked: bool, partial: bool, emphasized: bool) -> Div {
    let fg = if emphasized { p.accent } else { p.on_accent };
    let bg = if emphasized {
        p.on_accent
    } else if checked || partial {
        p.accent
    } else {
        p.input
    };
    div()
        .flex_none()
        .size(px(15.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(2.))
        .border_1()
        .border_color(rgb(if emphasized { p.on_accent } else { p.border }))
        .bg(rgb(bg))
        .font_family(SYMBOL_FONT)
        .text_color(rgb(fg))
        .text_size(px(12.))
        .line_height(px(14.))
        .child(if partial {
            "−"
        } else if checked {
            "✓"
        } else {
            ""
        })
}
impl Desktop {
    fn tile(&self, t: &Tile, active: bool) -> AnyElement {
        use Role::*;
        let a = t.area;
        let role = match t.role {
            Selected if !active => Marked,
            Cursor if !active => Row,
            other => other,
        };
        let p = self.theme.palette(false);
        let show_tip =
            self.ui.dialogs.is_empty() && self.ui.menu.is_none() && self.ui.capture.is_none();
        let (fg, mut bg) = p.colors(role);
        if let Target::Row(i) | Target::Mark(i) = t.target
            && matches!(role, Row | Folder)
            && self.hover_row == Some(i)
            && active
            && self.ui.menu.is_none()
            && self.ui.dialogs.is_empty()
        {
            bg = p.hover;
        }
        let mut node = div()
            .absolute()
            .left(px(a.x as f32))
            .top(px(a.y as f32))
            .w(px(a.w as f32))
            .h(px(a.h as f32))
            .overflow_hidden()
            .flex()
            .items_center()
            .text_color(rgb(fg))
            .bg(rgb(bg))
            .whitespace_nowrap();
        if matches!(role, Cursor | Selected) && matches!(t.target, Target::Row(_) | Target::Mark(_))
        {
            node = node
                .border_t_1()
                .border_b_1()
                .border_color(rgb(if role == Selected {
                    p.on_accent
                } else {
                    p.accent
                }));
        }
        if role == Shade {
            let shade = node.bg(rgba(p.shade));
            if self.ui.prefs.reduce_motion {
                return shade.into_any_element();
            }
            return shade
                .with_animation(
                    "modal-shade",
                    Animation::new(Duration::from_millis(90)),
                    |node, t| node.opacity(t),
                )
                .into_any_element();
        }
        if let Target::Field(i) = t.target
            && let Some(dialog) = self.ui.dialogs.last()
            && let Some(field) = dialog.fields.get(i)
            && role == Text
        {
            if matches!(dialog.sheet, taba_classic::Sheet::Settings)
                && matches!(field.id, "format" | "recovery" | "theme")
            {
                node = node
                    .border_t_1()
                    .border_color(rgb(p.divider))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.focus));
            }
            if dialog.focus == i {
                node = node.font_weight(FontWeight::SEMIBOLD);
            }
        }
        if role == Editing
            && let Some((_, _, edit)) = &self.edit
        {
            return node
                .border_b_2()
                .border_color(rgb(p.focus))
                .px_1()
                .child(TextBox::new(edit).small())
                .into_any_element();
        }
        if let Target::Command(
            cmd @ (Cmd::Back | Cmd::Next | Cmd::Up | Cmd::Refresh | Cmd::History),
        ) = t.target
        {
            let name = cmd.localized(self.language);
            let tip = if let Some(reason) = self.ui.reason(cmd) {
                format!("{name}  ·  {}", reason)
            } else {
                format!("{}  {}", name, self.ui.shortcut(cmd))
            };
            return node
                .id(cmd.id())
                .justify_center()
                .when(role != Off, |s| {
                    s.cursor_pointer()
                        .hover(|s| s.bg(rgb(p.hover)))
                        .active(|s| s.bg(rgb(p.pressed)))
                })
                .when(show_tip, |node| {
                    node.tooltip(move |w, c| {
                        gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, c)
                    })
                })
                .child(
                    img(self.icons.menu[&cmd].clone())
                        .size(px(16.))
                        .opacity(if role == Off { 0.45 } else { 1. }),
                )
                .into_any_element();
        }
        if matches!(
            t.target,
            Target::Tab(_)
                | Target::CloseTab(_)
                | Target::Branch(_)
                | Target::Completion(_)
                | Target::Command(Cmd::NewTab | Cmd::NextTab | Cmd::PrevTab | Cmd::Tree)
        ) && let Some(tip) = self.ui.navigation_tip(&t.target)
        {
            let id = SharedString::from(format!("nav-{:?}", t.target));
            return node
                .id(id)
                .cursor_pointer()
                .when(t.center, |node| node.justify_center())
                .when(!t.center, |node| node.px(px(5.)))
                .when(
                    matches!(t.target, Target::Tab(_) | Target::CloseTab(_)),
                    |node| node.border_b_1().border_color(rgb(p.divider)),
                )
                .hover(|node| node.bg(rgb(if role == Active { p.accent } else { p.hover })))
                .active(|node| node.bg(rgb(p.pressed)))
                .when(show_tip, |node| {
                    node.tooltip(move |w, c| {
                        gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, c)
                    })
                })
                .child(div().min_w_0().truncate().child(t.text.clone()))
                .into_any_element();
        }
        if matches!(t.target, Target::TreeNode(_)) {
            node = node
                .cursor_pointer()
                .when(role != Active, |node| node.hover(|s| s.bg(rgb(p.hover))));
        }
        let icon_button = match t.target {
            Target::Horizontal(n) => Some(if n < 0 { "nav.left" } else { "nav.right" }),
            Target::ScrollBy(n) => Some(if n < 0 {
                "nav.scroll_up"
            } else {
                "nav.scroll_down"
            }),
            Target::Page(n) => Some(if n < 0 {
                "nav.page_up"
            } else {
                "nav.page_down"
            }),
            Target::Cancel => Some("button.close"),
            _ => None,
        };
        if let Some(id) = icon_button {
            let name = self.language.text(id).to_owned();
            let dialog = matches!(t.target, Target::Page(_) | Target::Cancel);
            return node
                .id(id)
                .justify_center()
                .when(role == Off, |node| node.opacity(0.55))
                .when(role != Off, |node| {
                    node.cursor_pointer()
                        .hover(|s| s.bg(rgb(if role == Title { p.accent } else { p.hover })))
                        .active(|s| s.bg(rgb(if role == Title { p.selected } else { p.pressed })))
                })
                .when(show_tip || dialog, |node| {
                    node.tooltip(move |w, c| {
                        gpui_component::tooltip::Tooltip::new(name.clone()).build(w, c)
                    })
                })
                .child(t.text.clone())
                .into_any_element();
        }
        match t.decoration {
            Decoration::Number => {
                return node
                    .pr(px(10.))
                    .justify_end()
                    .child(t.text.clone())
                    .into_any_element();
            }
            Decoration::MenuEntry(cmd) => {
                let (label, hint) = t.text.rsplit_once("  ").unwrap_or((&t.text, ""));
                let images = if role == Active {
                    &self.icons.active
                } else {
                    &self.icons.menu
                };
                let label = label.trim_start_matches(['›', '·', ' ']);
                let show_hint =
                    matches!(self.ui.menu, Some(taba_classic::Menu::Main(_))) || role == Off;
                // A thin rule groups selection tools without inserting a hit target.
                if matches!(cmd, Cmd::Select | Cmd::Find)
                    && self.ui.menu == Some(taba_classic::Menu::Context)
                {
                    node = node.border_t_1().border_color(rgb(p.divider));
                }
                return node
                    .cursor_pointer()
                    .px(px(9.))
                    .gap(px(8.))
                    .child(
                        img(images[&cmd].clone())
                            .size(px(16.))
                            .flex_none()
                            .opacity(if role == Off { 0.5 } else { 1. }),
                    )
                    .child(div().min_w_0().flex_1().truncate().child(label.to_owned()))
                    .when(show_hint, |v| {
                        v.child(div().text_size(px(12.)).truncate().child(hint.to_owned()))
                    })
                    .into_any_element();
            }
            Decoration::Mark {
                selected,
                partial,
                here,
                anchor,
            } => {
                let flag = if anchor && !here { "•" } else { "" };
                return node
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(9.))
                            .flex()
                            .justify_center()
                            .text_size(px(16.))
                            .child(flag),
                    )
                    .child(checkbox(p, selected, partial, role == Selected))
                    .into_any_element();
            }
            Decoration::File(glyph) => {
                let name = t.text.clone();
                let mut label = div().flex().min_w_0();
                if !matches!(glyph, taba_classic::Glyph::Up | taba_classic::Glyph::Folder)
                    && let Some((stem, ext)) = name.rsplit_once('.')
                    && !stem.is_empty()
                    && !stem.ends_with(['/', '\\'])
                    && !ext.contains(['/', '\\'])
                    && (1..=10).contains(&ext.len())
                    && a.w >= 64 + ext.len() as i32 * 9
                {
                    label = label
                        .child(div().min_w_0().truncate().child(stem.to_owned()))
                        .child(div().flex_none().child(format!(".{ext}")));
                } else {
                    label = label.child(div().min_w_0().truncate().child(name.clone()));
                }
                return node
                    .px(px(5.))
                    .gap(px(6.))
                    .child(
                        img(self
                            .file_icons
                            .get(&t.text, glyph)
                            .unwrap_or(&self.icons.files[&glyph])
                            .clone())
                        .flex_none()
                        .size(px(16.)),
                    )
                    .child(label)
                    .id(("file-name", a.y as usize))
                    .when(show_tip, |node| {
                        node.tooltip(move |w, c| {
                            gpui_component::tooltip::Tooltip::new(name.clone()).build(w, c)
                        })
                    })
                    .into_any_element();
            }
            Decoration::Check(checked) => {
                let focused = role == Active;
                return node
                    .bg(rgb(if focused { p.accent } else { p.input }))
                    .cursor_pointer()
                    .px(px(8.))
                    .gap(px(9.))
                    .child(checkbox(p, checked, false, focused))
                    .child(div().min_w_0().truncate().child(t.text.clone()))
                    .into_any_element();
            }
            Decoration::Choice => {
                return node
                    .cursor_pointer()
                    .px(px(8.))
                    .border_1()
                    .border_color(rgb(if role == Active { p.focus } else { p.border }))
                    .rounded(px(2.))
                    .gap(px(5.))
                    .justify_between()
                    .child(div().min_w_0().truncate().child(t.text.clone()))
                    .child(div().flex_none().child("▾"))
                    .into_any_element();
            }
            _ => (),
        }
        if role == Progress
            && let Some(progress) = self.ui.progress()
            && let Some(total) = progress.total.filter(|n| *n > 0 && progress.done <= *n)
        {
            let ratio = progress.done as f64 / total as f64;
            let fill = div()
                .absolute()
                .left_0()
                .top_0()
                .h_full()
                .w(px(a.w as f32 * ratio as f32))
                .bg(rgb(p.fill));
            return node
                .border_1()
                .border_color(rgb(p.fill))
                .rounded(px(2.))
                .justify_center()
                .child(fill)
                .child(div().relative().child(format!("{:.1}%", ratio * 100.)))
                .into_any_element();
        }
        if t.center {
            node = node.justify_center()
        } else {
            node = node.px(px(5.))
        }
        if matches!(role, Button | Primary | Active | Warn | Input | Editing) {
            node = node
                .border_1()
                .border_color(rgb(if matches!(role, Primary | Active) {
                    p.focus
                } else {
                    p.divider
                }))
                .rounded(px(3.));
        }
        if role == Active && matches!(t.target, Target::Button(_)) {
            node = node.font_weight(FontWeight::SEMIBOLD);
            if matches!(
                t.target,
                Target::Button(
                    taba_classic::Button::Confirm
                        | taba_classic::Button::Overwrite
                        | taba_classic::Button::Quit
                )
            ) {
                node = node
                    .bg(rgb(p.alert))
                    .text_color(rgb(p.error))
                    .border_color(rgb(p.error));
            }
        }
        if matches!(t.target, Target::Item(_)) {
            node = node.cursor_pointer();
            if role == Text {
                node = node.hover(|s| s.bg(rgb(p.hover)));
            }
        }
        if matches!(role, Popup) {
            node = node.border_1().border_color(rgb(p.border)).shadow_lg()
        }
        if matches!(role, Title | Selected | Primary) {
            node = node.font_weight(FontWeight::SEMIBOLD)
        }
        if matches!(role, Hint | Status | Head | Muted | Scroll) {
            node = node.text_size(px(13.))
        }
        if matches!(
            role,
            Head | Status
                | Menu
                | Button
                | Tool(_)
                | ToolOff(_)
                | Off
                | Primary
                | Active
                | Warn
                | Scroll
        ) {
            node = node.cursor_pointer()
        }
        if matches!(role, Menu | Button | Head | Tool(_)) {
            node = node.hover(|style| style.bg(rgb(p.hover)));
            if self
                .ui
                .capture
                .as_ref()
                .is_some_and(|c| !c.moved && c.target == t.target)
            {
                node = node.bg(rgb(p.pressed));
            }
        }
        if role == Divider {
            node = node.cursor(CursorStyle::ResizeLeftRight)
        }
        if let Decoration::Tool(i, disabled) = t.decoration {
            let reason = self.ui.reason(i).unwrap_or_default();
            let tip = format!(
                "{}  {}  {}",
                i.localized(self.language),
                self.ui.shortcut(i),
                reason
            );
            return node
                .flex_col()
                .gap(px(2.))
                .justify_center()
                .items_center()
                .when(matches!(i, Cmd::Test | Cmd::Delete | Cmd::Info), |node| {
                    node.border_r_1().border_color(rgb(p.divider))
                })
                .child(
                    img(self.icons.tools[&i].clone())
                        .size(px(28.))
                        .opacity(if disabled { 0.47 } else { 1. }),
                )
                .child(div().min_w_0().truncate().child(t.text.clone()))
                .id(i.id())
                .when(show_tip, |node| {
                    node.tooltip(move |w, c| {
                        gpui_component::tooltip::Tooltip::new(tip.trim_end().to_owned()).build(w, c)
                    })
                })
                .into_any_element();
        }
        if role == Divider {
            node = node
                .bg(rgb(p.header))
                .justify_center()
                .px_0()
                .child(div().w(px(1.)).h(px(17.)).bg(rgb(p.border)));
        }
        if show_tip && matches!(role, Hint | Status) && !t.text.is_empty() {
            let text = t.text.clone();
            return node
                .child(div().min_w_0().truncate().child(text.clone()))
                .id(("status", a.x as usize))
                .tooltip(move |w, c| {
                    gpui_component::tooltip::Tooltip::new(text.clone()).build(w, c)
                })
                .into_any_element();
        }
        node.child(div().min_w_0().truncate().child(t.text.clone()))
            .into_any_element()
    }
}
pub(super) struct DisplayedImage {
    token: u64,
    image: std::sync::Arc<RenderImage>,
    width: f32,
    height: f32,
}

impl Desktop {
    /// Decoding, bounds checks and rotation are finished before this frame
    /// arrives. GPUI consumes the BGRA bytes without another conversion.
    fn picture_layer(&mut self, window: &mut Window) -> Option<Div> {
        let frame = self.ui.viewer_frame();
        if self
            .picture
            .as_ref()
            .is_some_and(|p| Some(p.token) != frame.as_ref().map(|f| f.token))
            && let Some(previous) = self.picture.take()
        {
            let _ = window.drop_image(previous.image);
        }
        let frame = frame?;
        if let Some(pixels) = frame.pixels {
            let buf = image::RgbaImage::from_raw(pixels.width, pixels.height, pixels.bgra)?;
            self.picture = Some(DisplayedImage {
                token: frame.token,
                image: std::sync::Arc::new(RenderImage::new([image::Frame::new(buf)])),
                width: pixels.width as f32,
                height: pixels.height as f32,
            });
        }
        if !frame.visible {
            return None;
        }
        let picture = self.picture.as_ref()?;
        let rect = self.scene.modal_content;
        let (w, h) = (rect.w.max(1) as f32, rect.h.max(1) as f32);
        let zoom =
            (w / picture.width).min(h / picture.height).min(1.0) * f32::from(frame.zoom) / 100.;
        let (iw, ih) = (picture.width * zoom, picture.height * zoom);
        let position = |span: f32, side: f32, pan: i32| {
            let spare = span - side;
            if spare >= 0. {
                spare / 2.
            } else {
                (spare / 2. + pan as f32).clamp(spare, 0.)
            }
        };
        Some(
            div()
                .absolute()
                .left(px(rect.x as f32))
                .top(px(rect.y as f32))
                .w(px(w))
                .h(px(h))
                .overflow_hidden()
                .child(
                    img(picture.image.clone())
                        .absolute()
                        .left(px(position(w, iw, frame.pan.0)))
                        .top(px(position(h, ih, frame.pan.1)))
                        .w(px(iw))
                        .h(px(ih)),
                ),
        )
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::env::var_os("TABA_UI_PROBE").is_some() {
            let field = self.ui.dialogs.last().and_then(|d| d.fields.get(d.focus));
            let kind = match field.map(|f| &f.value) {
                Some(taba_classic::Value::Edit(_)) => "edit",
                Some(taba_classic::Value::Option(_, _)) => "option",
                Some(taba_classic::Value::Check(_)) => "check",
                _ => "other",
            };
            eprintln!(
                "TABA_UI frame active={} loading={} busy={} focus={:?} depth={} field={} type={} layout={:?} dark={} language={:?} marked={} menu={:?} item={} repair_ready={} revealed={}",
                window.is_window_active(),
                self.ui.is_loading(),
                self.ui.busy(),
                self.ui.focus,
                self.ui.dialogs.len(),
                field.map_or("-", |f| f.id),
                kind,
                self.ui
                    .dialogs
                    .last()
                    .and_then(|d| d.fields.iter().find_map(|f| match &f.value {
                        taba_classic::Value::Option(_, i) if f.id == "layout" => Some(*i),
                        _ => None,
                    })),
                self.theme.dark(false),
                self.language,
                self.ui.browser.pos.marked.len(),
                self.ui.menu,
                self.ui.menu_item,
                self.ui.reason(Cmd::Repair).is_none(),
                self.ui.dialogs.last().is_some_and(|d| d.show)
            );
        }
        let size = window.viewport_size();
        let (w, h) = (f32::from(size.width) as i32, f32::from(size.height) as i32);
        if w != self.scene.w || h != self.scene.h || self.scale != window.scale_factor() {
            if self.scale != window.scale_factor() {
                let next = icons::Icons::new(cx, self.theme, window.scale_factor());
                std::mem::replace(&mut self.icons, next).release(window);
                if let Some((_, other)) = self.other_icons.take() {
                    other.release(window);
                }
            }
            self.scale = window.scale_factor();
            self.ui.capture = None;
            self.ui.last_click = None;
        }
        let title = format!(
            "{}  —  Taba",
            taba_core::safe_text(&self.ui.browser.address())
        );
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        self.scene = Scene::build(&mut self.ui, w, h);
        let picture = self.picture_layer(window);
        self.file_icons
            .prepare(&self.scene, self.theme, self.scale, window);
        if std::env::var_os("TABA_UI_PROBE").is_some() {
            let (cached, pending, loaded) = self.file_icons.stats();
            let mut menu = String::new();
            let mut buttons = String::new();
            let mut navigation = String::new();
            for tile in &self.scene.tiles {
                if matches!(
                    tile.target,
                    Target::Tab(_)
                        | Target::CloseTab(_)
                        | Target::Branch(_)
                        | Target::TreeNode(_)
                        | Target::Completion(_)
                        | Target::Row(_)
                        | Target::Command(_)
                        | Target::Mark(_)
                        | Target::Item(_)
                        | Target::FieldPage(_)
                        | Target::EditMark(_)
                        | Target::EditColumn(_)
                ) {
                    use std::fmt::Write;
                    let r = tile.area;
                    let _ = write!(
                        navigation,
                        "{:?}@{},{},{},{}|",
                        tile.target, r.x, r.y, r.w, r.h
                    );
                }
                if let Target::Field(index) = tile.target
                    && let Some(field) = self.ui.dialogs.last().and_then(|d| d.fields.get(index))
                {
                    use std::fmt::Write;
                    let r = tile.area;
                    // Field IDs are static identifiers. Never inspect the value.
                    let _ = write!(
                        navigation,
                        "Field({})@{},{},{},{}|",
                        field.id, r.x, r.y, r.w, r.h
                    );
                }
                if let Target::Button(button) = tile.target {
                    use std::fmt::Write;
                    let rect = tile.area;
                    let _ = write!(
                        buttons,
                        "{button:?}@{},{},{},{}|",
                        rect.x, rect.y, rect.w, rect.h
                    );
                }
                if let Decoration::MenuEntry(cmd) = tile.decoration {
                    use std::fmt::Write;
                    let rect = tile.area;
                    let _ = write!(
                        menu,
                        "{}@{},{},{},{}|",
                        cmd.id(),
                        rect.x,
                        rect.y,
                        rect.w,
                        rect.h
                    );
                }
            }
            // Use only stable identifiers and counts. Never log text, paths or input.
            eprintln!(
                "TABA_UI layout viewport={w}x{h} scale={} rows={} cursor={} top={} cached={cached} pending={pending} loaded={loaded} system={} buttons={buttons} entries={menu} tabs={} active_tab={} tree={} modal={},{},{},{} targets={navigation}",
                window.scale_factor(),
                self.ui.browser.count(),
                self.ui.browser.pos.cursor,
                self.ui.browser.pos.top,
                self.file_icons.system_revision(),
                self.ui.tab_count(),
                self.ui.tab_id(),
                self.scene.list.x > 0,
                self.scene.modal.x,
                self.scene.modal.y,
                self.scene.modal.w,
                self.scene.modal.h
            );
        }
        if !self.ui.is_loading()
            && let Some(start) = self.startup.take()
        {
            let rows = self.ui.browser.count();
            let ok = self.ui.dialogs.is_empty()
                && !self.ui.browser.place().source.as_os_str().is_empty();
            window.on_next_frame(move |window,cx|{
                use std::io::Write;
                let time=start.elapsed().as_secs_f64()*1000.;
                let scale=window.scale_factor();
                let mut stream=std::io::stdout().lock();
                let _=writeln!(stream,r#"{{"ready":{ok},"ms_from_main":{time:.2},"scale":{scale},"width":{w},"height":{h},"rows":{rows}}}"#);
                let _=stream.flush();
                cx.spawn(async move |cx|{
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                    cx.update(|cx|cx.quit());
                }).detach();
            });
        }
        let surface = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .font_family(self.ui_font)
            .text_size(px(14.))
            .line_height(px(21.))
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, w, c| {
                    this.pointer(e.position, e.modifiers, Pointer::Left, w, c)
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, w, c| {
                    this.pointer(e.position, e.modifiers, Pointer::Right, w, c)
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, w, c| {
                    this.pointer(e.position, e.modifiers, Pointer::Up, w, c)
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, e: &MouseUpEvent, w, c| {
                    this.pointer(e.position, e.modifiers, Pointer::RightUp, w, c)
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, w, c| {
                this.pointer(e.position, e.modifiers, Pointer::Move, w, c)
            }))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, w, c| {
                let movement = e.delta.pixel_delta(px(24.));
                let delta = f32::from(movement.y);
                let horizontal = f32::from(movement.x);
                if horizontal.abs() > delta.abs() {
                    this.pointer(
                        e.position,
                        e.modifiers,
                        Pointer::Pan(if horizontal > 0. { -4 } else { 4 }),
                        w,
                        c,
                    )
                } else if delta != 0. {
                    this.pointer(
                        e.position,
                        e.modifiers,
                        Pointer::Wheel(if delta > 0. { -3 } else { 3 }),
                        w,
                        c,
                    )
                }
            }));
        // CF_HDROP on Windows. Direct, non-proxy Xdnd on Xwayland.
        // Native Wayland always uses its own data device.
        let surface = if self
            .files
            .as_ref()
            .is_some_and(files::Bridge::accepts_shell)
        {
            surface
                .on_drag_move(cx.listener(
                    |this, e: &gpui::DragMoveEvent<gpui::ExternalPaths>, _, _| {
                        if let Some(files) = &this.files {
                            files.shell_hover(e.event.position.x.into(), e.event.position.y.into());
                        }
                    },
                ))
                .on_drop(
                    cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                        if let Some(files) = &this.files {
                            let pos = window.mouse_position();
                            files.shell_hover(pos.x.into(), pos.y.into());
                            files.shell_drop(paths.paths().to_vec());
                            cx.notify();
                        }
                    }),
                )
                .on_file_drop_exit(cx.listener(|this, _: &gpui::FileDropEvent, _, _| {
                    if let Some(files) = &this.files {
                        files.shell_exit();
                    }
                }))
        } else {
            surface
        };
        surface
            .children(
                self.scene
                    .tiles
                    .iter()
                    .map(|tile| self.tile(tile, window.is_window_active())),
            )
            .children(picture)
            .when_some(
                self.files.as_ref().and_then(files::Bridge::zone),
                |root, zone| {
                    use taba_classic::DropZone;
                    let p = self.theme.palette(false);
                    let allow = self.ui.can_receive_files(zone);
                    let target = match zone {
                        DropZone::Open => "transfer.open",
                        DropZone::Create => "transfer.create",
                        DropZone::Append => "transfer.append",
                        DropZone::Disk => "transfer.auto",
                    };
                    let message = if allow {
                        self.ui.language().text(target).to_owned()
                    } else if zone == DropZone::Append {
                        self.ui
                            .reason(Cmd::Append)
                            .unwrap_or_else(|| self.ui.language().text("error.busy").into())
                    } else {
                        self.ui.language().text("error.busy").to_owned()
                    };
                    let accent = if allow { p.accent } else { p.error };
                    let offset = self.scene.list.y as f32;
                    let (top, height) = if matches!(zone, DropZone::Open | DropZone::Create) {
                        (2., offset - 4.)
                    } else {
                        (offset, h as f32 - offset - 3.)
                    };
                    root.child(
                        div()
                            .absolute()
                            .top(px(top))
                            .left(px(3.))
                            .right(px(3.))
                            .h(px(height.max(1.)))
                            .border_2()
                            .border_color(rgb(accent))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .px_4()
                                    .py_2()
                                    .rounded_md()
                                    .shadow_lg()
                                    .bg(rgb(accent))
                                    .text_color(rgb(p.on_accent))
                                    .child(message),
                            ),
                    )
                },
            )
    }
}
