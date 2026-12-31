mod dialog;
mod file_icons;
mod files;
mod icons;
mod paint;
#[cfg(test)]
mod tests;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use std::{path::PathBuf, time::Duration};
use taba_classic::{Mods, PlatformRequest, Pointer, Preferences, Scene, ThemeChoice, Ui};

struct Desktop {
    ui: Ui,
    scene: Scene,
    scale: f32,
    theme: ThemeChoice,
    hover_row: Option<usize>,
    ui_font: &'static str,
    language: taba_classic::Language,
    focus: FocusHandle,
    icons: icons::Icons,
    other_icons: Option<(ThemeChoice, icons::Icons)>,
    file_icons: file_icons::FileIcons,
    files: Option<files::Bridge>,
    edit: Option<(u64, usize, Entity<InputState>)>,
    title: String,
    startup: Option<std::time::Instant>,
    change: Option<Subscription>,
}
impl Desktop {
    fn new(ui: Ui, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut ui = ui;
        let scene = Scene::build(&mut ui, 1000, 660);
        let files = files::Bridge::attach(window, &mut ui);
        let mut view = Self {
            files,
            ui,
            scene,
            scale: window.scale_factor(),
            theme: ThemeChoice::Light,
            hover_row: None,
            ui_font: paint::ui_font(cx),
            language: taba_classic::Language::System,
            focus,
            file_icons: file_icons::FileIcons::new(cx),
            icons: icons::Icons::new(cx, ThemeChoice::Light, window.scale_factor()),
            other_icons: None,
            edit: None,
            title: String::new(),
            startup: None,
            change: None,
        };
        view.appearance(window, cx);
        cx.observe_window_appearance(window, |this, window, cx| {
            this.appearance(window, cx);
            cx.notify();
        })
        .detach();
        view.ui.poll();
        let keys = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            if std::env::var_os("TABA_UI_PROBE").is_some() {
                eprintln!("TABA_UI key");
            }
            let k = &event.keystroke;
            if k.key == "tab"
                || k.key == "escape"
                || k.modifiers.control && matches!(k.key.as_str(), "x" | "c" | "insert")
                || k.modifiers.shift && k.key == "delete"
            {
                let _ = keys.update(cx, |view, cx| {
                    if k.modifiers.control && matches!(k.key.as_str(), "x" | "c" | "insert")
                        || k.modifiers.shift && k.key == "delete"
                    {
                        if view.ui.editor().is_some_and(|v| v.secret) {
                            cx.stop_propagation();
                        }
                        return;
                    }
                    if view
                        .edit
                        .as_ref()
                        .is_some_and(|(_, _, e)| e.read(cx).is_composing())
                    {
                        return;
                    }
                    view.pull(cx);
                    view.ui.key(
                        if k.key == "escape" {
                            "escape"
                        } else if k.modifiers.shift {
                            "shift-tab"
                        } else {
                            "tab"
                        },
                        false,
                    );
                    view.sync(window, cx);
                    cx.stop_propagation();
                });
            }
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                if this
                    .edit
                    .as_ref()
                    .is_none_or(|(_, _, e)| !e.read(cx).is_composing())
                {
                    this.pull(cx);
                }
                this.ui.focus_lost();
                this.hover_row = None;
            }
            cx.notify();
        })
        .detach();
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |this, cx| {
                this.ui.request_exit();
                cx.notify();
                this.ui.exit
            })
            .unwrap_or(true)
        });
        cx.spawn_in(window, async move |this, cx| {
            let mut delay = 8;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                if this
                    .update_in(cx, |this, window, cx| {
                        let events = this
                            .files
                            .as_mut()
                            .is_some_and(|f| f.poll(window, &mut this.ui, &this.scene));
                        delay = if this.files.as_ref().is_some_and(files::Bridge::fast) {
                            12
                        } else if this.ui.busy() {
                            50
                        } else if this.ui.is_loading() || this.ui.mapping_pending() {
                            12
                        } else {
                            85
                        };
                        if this.file_icons.poll(window) {
                            cx.notify();
                        }
                        if this.ui.poll() || events {
                            this.sync(window, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        view
    }
    fn pull(&mut self, cx: &App) {
        if let Some((serial, i, state)) = &self.edit
            && *serial == self.ui.serial
            && self.ui.dialogs.last().map_or(0, |d| d.focus) == *i
            && let Some(ed) = self.ui.editor()
        {
            let text = state.read(cx).value();
            if text.as_ref() != ed.text.as_str() {
                ed.set(text.chars().filter(|c| !c.is_control()).collect::<String>());
                self.ui.changed();
            }
        }
    }
    fn appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_component::{Theme, ThemeMode};
        let system_dark = ThemeMode::from(window.appearance()).is_dark();
        let theme = self.ui.theme().resolved(system_dark);
        let dark = theme.dark(system_dark);
        let lang = self.ui.language();
        if self.theme != theme || self.language == taba_classic::Language::System {
            if self.theme != theme {
                let next = match self.other_icons.take() {
                    Some((id, cached)) if id == theme => cached,
                    other => {
                        if let Some((_, stale)) = other {
                            stale.release(window);
                        }
                        icons::Icons::new(cx, theme, self.scale)
                    }
                };
                self.other_icons = Some((self.theme, std::mem::replace(&mut self.icons, next)));
            }
            self.theme = theme;
            Theme::change(
                if dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                },
                Some(window),
                cx,
            );
        }
        if self.language != lang {
            self.language = lang;
            gpui_component::set_locale(lang.tag());
        }
    }
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.appearance(window, cx);
        if self.ui.exit {
            window.remove_window();
            return;
        }
        if let Some(files) = self.files.as_mut() {
            files.send(&mut self.ui);
        }
        if let Some(text) = self.ui.clipboard.take() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        // Headless GPUI tests supply the result at the OS picker boundary.
        if !cfg!(test)
            && let Some(kind) = self.ui.native.take()
        {
            let file = kind == PlatformRequest::File;
            let Some(form) = self.ui.dialogs.last() else {
                return;
            };
            let start = form.directory.join(form.get(form.browse_key));
            let token = form.token;
            let owner = dialog::parent(window);
            let lang = self.language;
            let receiver = cx
                .background_executor()
                .spawn(async move { dialog::choose(file, start, owner, lang) });
            cx.spawn_in(window, async move |this, cx| {
                let response = receiver.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.ui.dialogs.last().is_none_or(|d| d.token != token) {
                        return;
                    }
                    match response {
                        Ok(path) => this.ui.finish_native(path),
                        _ => this.ui.fail(taba_core::Error::option("picker.failed")),
                    }
                    this.sync(window, cx);
                });
            })
            .detach();
        }
        let serial = self.ui.serial;
        let index = self.ui.dialogs.last().map_or(0, |d| d.focus);
        let show = self.ui.dialogs.last().is_some_and(|d| d.show);
        if let Some(ed) = self.ui.editor() {
            if self
                .edit
                .as_ref()
                .is_none_or(|(s, i, _)| *s != serial || *i != index)
            {
                let state = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(ed.secret && !show)
                        .context_menu(!ed.secret || !show)
                });
                state.update(cx, |input, cx| {
                    input.set_value(ed.text.to_string(), window, cx);
                    input.focus(window, cx);
                    input.select_all(window, cx)
                });
                self.change = Some(cx.subscribe_in(
                    &state,
                    window,
                    |this, field, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change)
                            && !field.read(cx).is_composing()
                            && this.edit.as_ref().is_some_and(|(_, _, s)| s == field)
                        {
                            this.pull(cx);
                            cx.notify();
                        }
                    },
                ));
                self.edit = Some((serial, index, state));
            } else if let Some((_, _, state)) = &self.edit
                && !state.read(cx).focus_handle(cx).is_focused(window)
                && !state.read(cx).is_composing()
            {
                // A click on the current field's label can blur GPUI's child
                // input without changing the controller's logical field.
                // Restore the existing editor and its selection, not its value.
                state.update(cx, |input, cx| input.focus(window, cx));
            }
        } else {
            self.edit = None;
            self.change = None;
            if !self.focus.is_focused(window) {
                self.focus.focus(window, cx)
            }
        }
        cx.notify();
    }
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &e.keystroke;
        let code = key.key.to_ascii_lowercase();
        // GPUI still dispatches the captured KeyDown after an interceptor
        // stops the key binding phase. Tab and Escape were handled above.
        if matches!(code.as_str(), "tab" | "escape") {
            return;
        }
        let m = key.modifiers;
        let prefix = if m.control {
            "ctrl-"
        } else if m.alt {
            "alt-"
        } else if m.shift {
            "shift-"
        } else {
            ""
        };
        let k = format!("{prefix}{code}");
        if let Some((_, _, input)) = &self.edit {
            if input.read(cx).is_composing() {
                return;
            }
            if matches!(k.as_str(), "ctrl-c" | "ctrl-x")
                && self.ui.editor().is_some_and(|e| e.secret)
            {
                cx.stop_propagation();
                return;
            }
            let history = self.ui.dialogs.is_empty()
                && self.ui.focus == taba_classic::Focus::Address
                && matches!(k.as_str(), "down" | "alt-down");
            if !history
                && !matches!(
                    k.as_str(),
                    "enter" | "escape" | "tab" | "shift-tab" | "f1" | "f11" | "f12"
                )
            {
                return;
            }
        }
        self.pull(cx);
        self.ui.key(&k, e.is_held);
        self.sync(window, cx);
        cx.stop_propagation();
    }
    fn pointer(
        &mut self,
        position: Point<Pixels>,
        m: Modifiers,
        e: Pointer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if e != Pointer::Move {
            self.pull(cx);
        }
        let (x, y) = (f32::from(position.x) as i32, f32::from(position.y) as i32);
        if self
            .files
            .as_mut()
            .is_some_and(|files| files.drag_start(&mut self.ui, x, y, e))
        {
            self.sync(window, cx);
            return;
        }
        let row = match (e, self.scene.hit(x, y)) {
            (Pointer::Move, taba_classic::Target::Row(i) | taba_classic::Target::Mark(i)) => {
                Some(i)
            }
            _ => None,
        };
        if row != self.hover_row {
            self.hover_row = row;
            cx.notify();
        }
        self.ui.pointer(
            &self.scene,
            x,
            y,
            e,
            Mods {
                ctrl: m.control,
                shift: m.shift,
            },
        );
        if self.ui.dirty {
            self.sync(window, cx)
        }
    }
}
pub fn run(target: Option<PathBuf>) {
    taba_core::with_archive_cleanup(|| desktop(target))
}
fn desktop(target: Option<PathBuf>) {
    // Opt-in timing for the product binary. It emits no filename or contents.
    let start = std::time::Instant::now();
    let measure =
        std::env::var_os("TABA_STARTUP_PROBE").is_some_and(|v| v == "1") && target.is_some();
    // The directory remembered by settings may live on an unavailable share.
    // Start its probe and listing while GPUI brings up the window.
    let mut ui = Ui::desktop(target, Preferences::load());
    ui.resume_edits();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let open = move |cx: &mut App| {
                let rect = Bounds::centered(None, size(px(1000.), px(660.)), cx);
                gpui_kit::open_window(
                    WindowOptions {
                        focus: !measure,
                        #[cfg(target_os = "linux")]
                        app_id: Some("taba".into()),
                        window_bounds: Some(WindowBounds::Windowed(rect)),
                        window_min_size: Some(size(px(540.), px(480.))),
                        ..Default::default()
                    },
                    cx,
                    move |window, cx| {
                        window.set_window_title("Taba");
                        cx.new(|cx| {
                            let mut view = Desktop::new(ui, window, cx);
                            view.startup = measure.then_some(start);
                            view
                        })
                    },
                )
                .detach_and_log_err(cx);
                if !measure {
                    cx.activate(true);
                }
            };
            // GPUI 0.3 starts XIM before the first turn of the event loop.
            // An immediate FocusIn from KWin otherwise sends CREATE_IC with
            // an unopened IM and GPUI drops that connection. Give the X11
            // events a few turns before mapping, without blocking navigation
            // or waiting on a potentially absent input-method server.
            #[cfg(target_os = "linux")]
            if cx.compositor_name() == "X11"
                && std::env::var("XMODIFIERS").is_ok_and(|m| m.starts_with("@im=") && m.len() > 4)
            {
                cx.spawn(async move |cx| {
                    for _ in 0..4 {
                        cx.background_executor()
                            .timer(Duration::from_millis(8))
                            .await;
                    }
                    cx.update(open);
                })
                .detach();
                return;
            }
            open(cx);
        })
}

#[cfg(all(test, windows))]
mod frames;
