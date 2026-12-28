use super::*;
use gpui_component::{Sizable, input::Input as TextBox};
use taba_classic::{Decoration, Role, Target, Tile};
#[cfg(windows)]
const UI_FONT: &str = "Microsoft YaHei UI";
#[cfg(windows)]
const SYMBOL_FONT: &str = "Segoe UI Symbol";
#[cfg(not(windows))]
const UI_FONT: &str = "Noto Sans CJK SC";
#[cfg(not(windows))]
const SYMBOL_FONT: &str = UI_FONT;
fn checkbox(checked: bool, partial: bool, emphasized: bool) -> Div {
    let fg = if emphasized { 0x195a97 } else { 0xffffff };
    let bg = if (checked || partial) && !emphasized {
        0x1762ac
    } else {
        0xffffff
    };
    div()
        .flex_none()
        .size(px(15.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(2.))
        .border_1()
        .border_color(rgb(if emphasized { 0xffffff } else { 0x7794af }))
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
fn colors(role: Role) -> (u32, u32) {
    use Role::*;
    match role {
        Bar | Tool(_) | Menu => (0x233344, 0xf4f6f9),
        ToolOff(_) | Off => (0x778390, 0xf4f6f9),
        Head => (0x30455a, 0xe7edf4),
        Divider => (0xb8c6d4, 0xd0dbe7),
        Button => (0x183751, 0xeff4fa),
        Primary | Active => (0xffffff, 0x1762ac),
        Warn => (0xa22b24, 0xfff1ed),
        Input | Editing | Base | Row | Text | Popup => (0x1b2c3c, 0xffffff),
        Cursor => (0x124475, 0xe1effe),
        Selected => (0xffffff, 0x245f9f),
        Marked => (0x133f6e, 0xc8e2ff),
        Folder => (0x16588d, 0xffffff),
        Muted => (0x607185, 0xffffff),
        Status => (0x203d57, 0xe7eff7),
        Hint => (0x475f75, 0xf5f8fb),
        Error => (0x9d2b1e, 0xfff1e6),
        Title | Top => (0xffffff, 0x194b7b),
        Scroll => (0x506174, 0xf1f3f6),
        Thumb => (0x30465a, 0x9dabb9),
        Progress => (0x124e35, 0xd4f1e1),
        Shade => (0, 0),
    }
}
impl Desktop {
    fn tile(&self, t: &Tile) -> AnyElement {
        use Role::*;
        let a = t.area;
        let role = t.role;
        let (fg, bg) = colors(role);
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
        if role == Shade {
            return node.bg(rgba(0x0b203447)).into_any_element();
        }
        if role == Editing
            && let Some((_, _, edit)) = &self.edit
        {
            return node
                .px_1()
                .child(TextBox::new(edit).small())
                .into_any_element();
        }
        match t.decoration {
            Decoration::Mark {
                selected,
                partial,
                here,
                anchor,
            } => {
                let flag = if here {
                    "›"
                } else if anchor {
                    "•"
                } else {
                    ""
                };
                return node
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(12.))
                            .flex()
                            .justify_center()
                            .text_size(px(16.))
                            .child(flag),
                    )
                    .child(checkbox(selected, partial, role == Selected))
                    .into_any_element();
            }
            Decoration::File(glyph) => {
                return node
                    .px(px(5.))
                    .gap(px(6.))
                    .child(
                        img(self.icons[7 + glyph as usize].clone())
                            .flex_none()
                            .size(px(16.)),
                    )
                    .child(div().min_w_0().truncate().child(t.text.clone()))
                    .into_any_element();
            }
            Decoration::Check(checked) => {
                let focused = role == Active;
                return node
                    .bg(rgb(if focused { 0x1762ac } else { 0xffffff }))
                    .cursor_pointer()
                    .px(px(8.))
                    .gap(px(9.))
                    .child(checkbox(checked, false, focused))
                    .child(t.text.clone())
                    .into_any_element();
            }
            Decoration::Choice => {
                return node
                    .cursor_pointer()
                    .px(px(8.))
                    .border_1()
                    .border_color(rgb(0xb1c2d4))
                    .rounded(px(2.))
                    .justify_between()
                    .child(t.text.clone())
                    .child("▾")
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
                .bg(rgb(0x82cda4));
            return node
                .border_1()
                .border_color(rgb(0x85bfa2))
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
                    0x15508b
                } else {
                    0xc7d3df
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
                node = node.bg(rgb(0xA22B24)).border_color(rgb(0x7F231D));
            }
        }
        if matches!(t.target, Target::Item(_)) {
            node = node.cursor_pointer();
            if role == Text {
                node = node.hover(|s| s.bg(rgb(0xe1effe)));
            }
        }
        if matches!(role, Popup) {
            node = node.border_1().border_color(rgb(0x738ba4)).shadow_lg()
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
            node = node.hover(|style| style.bg(rgb(0xdceafa)))
        }
        if role == Divider {
            node = node.cursor(CursorStyle::ResizeLeftRight)
        }
        if matches!(t.target, Target::Row(_) | Target::Mark(_)) && role == Role::Row {
            node = node.hover(|s| s.bg(rgb(0xf0f6fe)))
        }
        if let Decoration::Tool(i, disabled) = t.decoration {
            node = node
                .flex_col()
                .gap(px(2.))
                .justify_center()
                .items_center()
                .border_r_1()
                .border_color(rgb(0xdce3eb))
                .child(
                    img(self.icons[i].clone())
                        .size(px(32.))
                        .opacity(if disabled { 0.47 } else { 1. }),
                );
        }
        node.child(div().min_w_0().truncate().child(t.text.clone()))
            .into_any_element()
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
                "TABA_UI frame active={} loading={} busy={} focus={:?} depth={} field={} type={} layout={:?}",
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
                    }))
            );
        }
        let size = window.viewport_size();
        let (w, h) = (f32::from(size.width) as i32, f32::from(size.height) as i32);
        if w != self.scene.w || h != self.scene.h || self.scale != window.scale_factor() {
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
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .font_family(UI_FONT)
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
            }))
            .children(self.scene.tiles.iter().map(|tile| self.tile(tile)))
    }
}
