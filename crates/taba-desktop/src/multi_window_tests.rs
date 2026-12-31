//! Real GPUI test windows share one App and keep independent controllers, focus
//! and background updates. Fixtures are synthetic and removed by TempDir.
//! The test platform's quit operation is a no-op. Closing is exercised here,
//! while the product uses GPUI's LastWindowClosed policy on every platform.
use super::{Desktop, Preferences, Ui, classic_chord};
use gpui::{
    AnyWindowHandle, AppContext, Entity, EntityInputHandler, Focusable, Keystroke, Modifiers,
    Subscription, TestAppContext, VisualTestContext, px, size,
};
use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Once;
use std::time::{Duration, Instant};

static INIT: Once = Once::new();

fn init_runtime(cx: &mut TestAppContext) {
    INIT.call_once(|| {
        let backend = taba_core::backend_path();
        fs::create_dir_all(backend.parent().unwrap()).unwrap();
        if !backend.exists() {
            #[cfg(windows)]
            fs::copy("../../engine/7z.dll", &backend).unwrap();
            #[cfg(not(windows))]
            panic!("缺少已构建的归档后端：{}", backend.display());
        }
    });
    cx.update(gpui_kit::init);
}

fn open_ui(cx: &mut TestAppContext, ui: Ui) -> (AnyWindowHandle, Entity<Desktop>) {
    let mut view = None;
    let handle = cx.open_window(size(px(800.), px(520.)), |window, cx| {
        let desktop = cx.new(|cx| Desktop::new(ui, window, cx));
        view = Some(desktop.clone());
        gpui_kit::base::Root::new(desktop, window, cx)
    });
    (handle.into(), view.unwrap())
}

fn preferences() -> Preferences {
    Preferences {
        language: taba_classic::Language::Chinese,
        ..Preferences::default()
    }
}

fn open_window(cx: &mut TestAppContext, dir: &Path) -> (AnyWindowHandle, Entity<Desktop>) {
    let mut prefs = preferences();
    prefs.last = Some(dir.to_owned());
    open_ui(cx, Ui::new(dir, false, prefs))
}

fn tick(window: &mut VisualTestContext, view: &Entity<Desktop>) {
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            if view.ui.poll() {
                view.sync(window, cx);
            }
        });
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
}

fn settle(window: &mut VisualTestContext, view: &Entity<Desktop>) {
    let start = Instant::now();
    loop {
        tick(window, view);
        let idle = window.update(|_, cx| {
            let view = view.read(cx);
            !view.ui.is_loading() && !view.ui.busy() && !view.ui.mapping_pending()
        });
        if idle {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "窗口未完成初始化"
        );
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn press(window: &mut VisualTestContext, view: &Entity<Desktop>, keys: &str) {
    for key in keys.split_whitespace() {
        window.simulate_keystrokes(key);
        tick(window, view);
    }
}

fn routed(window: &mut VisualTestContext, view: &Entity<Desktop>) -> Vec<String> {
    window.update(|_, cx| view.read(cx).routed.clone())
}

fn desktop_view(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Entity<Desktop> {
    cx.update(|cx| {
        handle
            .update(cx, |root, _, cx| {
                let root = root
                    .downcast::<gpui_kit::base::Root>()
                    .expect("window should use the component root");
                let view = root.read(cx).view().clone();
                view.downcast::<Desktop>()
                    .expect("window should contain a desktop view")
            })
            .expect("window should still be open")
    })
}

fn wait_for_windows(cx: &mut TestAppContext, expected: usize) {
    let start = Instant::now();
    loop {
        cx.run_until_parked();
        if cx.windows().len() == expected {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "expected {expected} windows, found {}",
            cx.windows().len()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn close_window(window: &mut VisualTestContext) {
    window.update(|window, _| window.remove_window());
    window.run_until_parked();
}

fn settle_ui(ui: &mut Ui) {
    let start = Instant::now();
    loop {
        ui.poll();
        if !ui.is_loading() && !ui.busy() && !ui.mapping_pending() {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "控制器未完成初始化"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn focus_ui(ui: &mut Ui, name: &str) {
    let row = ui.browser.view.pos(name).unwrap();
    ui.browser.cursor(row, false);
    ui.browser.ensure_visible(ui.page);
}

fn two_tab_ui(root: &Path) -> Ui {
    let first = root.join("第一页");
    fs::create_dir_all(&first).unwrap();
    fs::write(first.join("甲.txt"), b"first page").unwrap();
    fs::write(root.join("乙.txt"), b"second page").unwrap();
    fs::write(root.join("丙.txt"), b"spare").unwrap();

    let mut ui = Ui::new(root, false, preferences());
    settle_ui(&mut ui);
    focus_ui(&mut ui, "第一页");
    ui.key("enter", false);
    settle_ui(&mut ui);
    assert_eq!(ui.current_dir(), first);
    focus_ui(&mut ui, "甲.txt");
    ui.key("space", false);
    ui.prefs.widths[0] = 42;

    ui.key("ctrl-t", false);
    settle_ui(&mut ui);
    assert_eq!(ui.tab_count(), 2);
    ui.prefs.widths[0] = 73;
    ui.key("backspace", false);
    settle_ui(&mut ui);
    assert_eq!(ui.current_dir(), root);
    focus_ui(&mut ui, "乙.txt");
    ui.key("space", false);
    assert!(ui.browser.pos.marked.contains("乙.txt"));
    ui
}

#[gpui::test]
fn escape_in_one_window_keeps_the_other_windows_menu_open(cx: &mut TestAppContext) {
    init_runtime(cx);
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("窗口甲");
    let second = temp.path().join("窗口乙");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    fs::write(first.join("甲.txt"), b"first").unwrap();
    fs::write(second.join("乙.txt"), b"second").unwrap();

    let (first_handle, first_view) = open_window(cx, &first);
    let (second_handle, second_view) = open_window(cx, &second);
    let mut first_window = VisualTestContext::from_window(first_handle, cx);
    let mut second_window = VisualTestContext::from_window(second_handle, cx);
    settle(&mut first_window, &first_view);
    settle(&mut second_window, &second_view);

    second_window.simulate_keystrokes("f9");
    tick(&mut second_window, &second_view);
    let menu = second_window.update(|_, cx| second_view.read(cx).ui.menu);
    assert!(menu.is_some(), "F9 should open a menu in its own window");

    first_window.simulate_keystrokes("escape");
    tick(&mut first_window, &first_view);
    tick(&mut second_window, &second_view);
    let menu = second_window.update(|_, cx| second_view.read(cx).ui.menu);
    assert!(
        menu.is_some(),
        "Escape from the first window reached the second window"
    );
    close_window(&mut first_window);
    close_window(&mut second_window);
}

#[test]
fn classic_chords_keep_all_modifiers_in_lowercase() {
    let mut key = Keystroke::parse("ctrl-shift-tab").unwrap();
    assert_eq!(classic_chord(&key), "ctrl-shift-tab");
    key.key = "TAB".into();
    assert_eq!(classic_chord(&key), "ctrl-shift-tab");

    for (source, expected) in [
        ("ctrl-tab", "ctrl-tab"),
        ("ctrl-shift-tab", "ctrl-shift-tab"),
        ("ctrl-shift-t", "ctrl-shift-t"),
        ("ctrl-t", "ctrl-t"),
        ("ctrl-w", "ctrl-w"),
        ("ctrl-shift-n", "ctrl-shift-n"),
        ("alt-1", "alt-1"),
        ("alt-2", "alt-2"),
        ("alt-3", "alt-3"),
        ("alt-4", "alt-4"),
        ("alt-5", "alt-5"),
        ("alt-6", "alt-6"),
        ("alt-7", "alt-7"),
        ("alt-8", "alt-8"),
        ("alt-9", "alt-9"),
        ("alt-left", "alt-left"),
        ("alt-right", "alt-right"),
        ("ctrl-shift-left", "ctrl-shift-left"),
        ("ctrl-shift-right", "ctrl-shift-right"),
    ] {
        let key = Keystroke::parse(source).unwrap();
        assert_eq!(classic_chord(&key), expected);
    }

    let capital = Keystroke {
        modifiers: Modifiers {
            control: true,
            shift: true,
            ..Default::default()
        },
        key: "T".into(),
        key_char: None,
    };
    assert_eq!(classic_chord(&capital), "ctrl-shift-t");
}

#[gpui::test]
fn every_window_routes_its_own_tab_and_navigation_shortcuts(cx: &mut TestAppContext) {
    init_runtime(cx);
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("窗口一");
    let second = temp.path().join("窗口二");
    for dir in [&first, &second] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("甲.txt"), b"first").unwrap();
        fs::write(dir.join("乙.txt"), b"second").unwrap();
    }

    let (first_handle, first_view) = open_window(cx, &first);
    let (second_handle, second_view) = open_window(cx, &second);
    let mut first_window = VisualTestContext::from_window(first_handle, cx);
    let mut second_window = VisualTestContext::from_window(second_handle, cx);
    settle(&mut first_window, &first_view);
    settle(&mut second_window, &second_view);

    let shortcuts = [
        "ctrl-t",
        "ctrl-tab",
        "ctrl-shift-tab",
        "ctrl-shift-left",
        "ctrl-shift-right",
        "alt-1",
        "alt-2",
        "alt-3",
        "alt-4",
        "alt-5",
        "alt-6",
        "alt-7",
        "alt-8",
        "alt-9",
        "alt-left",
        "alt-right",
        "ctrl-w",
        "ctrl-shift-t",
    ];
    for shortcut in shortcuts {
        press(&mut first_window, &first_view, shortcut);
        if matches!(shortcut, "ctrl-t" | "ctrl-w" | "ctrl-shift-t") {
            settle(&mut first_window, &first_view);
        }
        assert_eq!(
            routed(&mut first_window, &first_view).last().unwrap(),
            shortcut
        );
        assert!(routed(&mut second_window, &second_view).is_empty());
    }
    let first_routes = routed(&mut first_window, &first_view);
    assert_eq!(first_routes, shortcuts);

    for shortcut in shortcuts {
        press(&mut second_window, &second_view, shortcut);
        if matches!(shortcut, "ctrl-t" | "ctrl-w" | "ctrl-shift-t") {
            settle(&mut second_window, &second_view);
        }
        assert_eq!(
            routed(&mut second_window, &second_view).last().unwrap(),
            shortcut
        );
    }
    assert_eq!(routed(&mut first_window, &first_view), first_routes);
    assert_eq!(routed(&mut second_window, &second_view), shortcuts);
    close_window(&mut first_window);
    close_window(&mut second_window);
}

#[gpui::test]
fn shortcut_does_not_steal_word_selection_from_the_window_editor(cx: &mut TestAppContext) {
    init_runtime(cx);
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("说明.txt"), b"text").unwrap();
    let (handle, view) = open_window(cx, temp.path());
    let mut window = VisualTestContext::from_window(handle, cx);
    settle(&mut window, &view);

    press(&mut window, &view, "ctrl-l");
    window.simulate_input("one two");
    tick(&mut window, &view);
    press(&mut window, &view, "ctrl-shift-left");
    let selected = window.update(|_, cx| {
        let state = view.read(cx).edit.as_ref().unwrap().2.clone();
        state.read(cx).selected_text().to_string()
    });
    assert_eq!(selected, "two");

    press(&mut window, &view, "ctrl-a left");
    press(&mut window, &view, "ctrl-shift-right");
    let selected = window.update(|_, cx| {
        let state = view.read(cx).edit.as_ref().unwrap().2.clone();
        state.read(cx).selected_text().to_string()
    });
    assert_eq!(selected, "one");
    press(&mut window, &view, "alt-left alt-right");
    assert_eq!(
        window.update(|_, cx| view.read(cx).ui.address.text.to_string()),
        "one two"
    );
    assert_eq!(
        routed(&mut window, &view),
        ["ctrl-l"],
        "text editing shortcuts must stay with the focused GPUI input"
    );
    close_window(&mut window);
}

#[gpui::test]
fn detaching_a_tab_creates_an_independent_window(cx: &mut TestAppContext) {
    init_runtime(cx);
    let temp = tempfile::tempdir().unwrap();
    let ui = two_tab_ui(temp.path());
    let (first_handle, first_view) = open_ui(cx, ui);
    let mut first_window = VisualTestContext::from_window(first_handle, cx);
    settle(&mut first_window, &first_view);

    press(&mut first_window, &first_view, "ctrl-l");
    press(&mut first_window, &first_view, "ctrl-shift-n");
    wait_for_windows(&mut first_window.cx, 2);
    let new_handle = first_window
        .cx
        .windows()
        .into_iter()
        .find(|handle| *handle != first_handle)
        .unwrap();
    let new_view = desktop_view(&mut first_window.cx, new_handle);
    let base = first_window.cx.clone();
    let mut new_window = VisualTestContext::from_window(new_handle, &base);
    tick(&mut first_window, &first_view);
    settle(&mut new_window, &new_view);

    let original = first_window.update(|_, cx| {
        let view = first_view.read(cx);
        (
            view.ui.tab_count(),
            view.ui.current_dir(),
            view.ui.prefs.widths[0],
            view.ui.browser.pos.marked.contains("甲.txt"),
            view.ui.dialogs.is_empty(),
        )
    });
    assert_eq!(original, (1, temp.path().join("第一页"), 42, true, true));
    assert_eq!(
        routed(&mut first_window, &first_view),
        ["ctrl-l", "ctrl-shift-n"]
    );

    let detached = new_window.update(|_, cx| {
        let view = new_view.read(cx);
        (
            view.ui.tab_count(),
            view.ui.current_dir(),
            view.ui.prefs.widths[0],
            view.ui.browser.pos.marked.contains("乙.txt"),
            view.ui.dialogs.is_empty(),
        )
    });
    assert_eq!(detached, (1, temp.path().to_owned(), 73, true, true));
    assert_eq!(routed(&mut new_window, &new_view), Vec::<String>::new());
    new_window.update(|window, cx| {
        let input = &new_view
            .read(cx)
            .edit
            .as_ref()
            .expect("detached address editor")
            .2;
        assert!(input.read(cx).focus_handle(cx).is_focused(window));
    });

    press(&mut new_window, &new_view, "escape f9");
    assert!(new_window.update(|_, cx| new_view.read(cx).ui.menu.is_some()));
    press(&mut first_window, &first_view, "escape");
    assert!(
        new_window.update(|_, cx| new_view.read(cx).ui.menu.is_some()),
        "focus in the original window must not close the detached menu"
    );
    close_window(&mut new_window);
    close_window(&mut first_window);
}

#[gpui::test]
fn pending_detach_blocks_source_commands_and_close_until_window_result(cx: &mut TestAppContext) {
    init_runtime(cx);
    let temp = tempfile::tempdir().unwrap();
    let (handle, view) = open_ui(cx, two_tab_ui(temp.path()));
    let mut window = VisualTestContext::from_window(handle, cx);
    settle(&mut window, &view);
    window
        .cx
        .dispatch_keystroke(handle, Keystroke::parse("ctrl-shift-n").unwrap());
    assert!(window.update(|_, cx| view.read(cx).detaching));
    window
        .cx
        .dispatch_keystroke(handle, Keystroke::parse("ctrl-o").unwrap());
    assert!(!window.simulate_close());
    assert!(window.update(|_, cx| view.read(cx).ui.dialogs.is_empty()));
    assert_eq!(routed(&mut window, &view), ["ctrl-shift-n"]);
    wait_for_windows(&mut window.cx, 2);
    assert!(!window.update(|_, cx| view.read(cx).detaching));
    assert_eq!(window.update(|_, cx| view.read(cx).ui.tab_count()), 1);
    let child = window
        .cx
        .windows()
        .into_iter()
        .find(|other| *other != handle)
        .unwrap();
    let mut child = VisualTestContext::from_window(child, cx);
    close_window(&mut child);
    close_window(&mut window);
}

#[gpui::test]
fn failed_detach_restores_the_original_tab_and_page(cx: &mut TestAppContext) {
    init_runtime(cx);
    let temp = tempfile::tempdir().unwrap();
    let ui = two_tab_ui(temp.path());
    let (handle, view) = open_ui(cx, ui);
    let mut window = VisualTestContext::from_window(handle, cx);
    settle(&mut window, &view);
    window.update(|_, cx| view.update(cx, |view, _| view.fail_detach = true));

    press(&mut window, &view, "ctrl-shift-n");
    assert_eq!(window.cx.windows().len(), 1);
    let state = window.update(|_, cx| {
        let view = view.read(cx);
        (
            view.ui.tab_count(),
            view.ui.current_dir(),
            view.ui.prefs.widths[0],
            view.ui.browser.pos.marked.contains("乙.txt"),
            view.ui
                .dialogs
                .last()
                .is_some_and(|dialog| !dialog.error.is_empty()),
        )
    });
    assert_eq!(
        state,
        (2, temp.path().to_owned(), 73, true, true),
        "a failed window launch must keep the original tab, address, layout, selection and report the failure"
    );
    close_window(&mut window);
}

#[gpui::test]
fn closing_windows_leaves_the_other_window_usable_until_last_close(cx: &mut TestAppContext) {
    init_runtime(cx);
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("甲");
    let second = temp.path().join("乙");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    let closes = Rc::new(Cell::new(0));
    let sink = closes.clone();
    let _subscription = cx.update(|cx| cx.on_window_closed(move |_, _| sink.set(sink.get() + 1)));

    let (first_handle, first_view) = open_window(cx, &first);
    let (second_handle, second_view) = open_window(cx, &second);
    let mut first_window = VisualTestContext::from_window(first_handle, cx);
    let mut second_window = VisualTestContext::from_window(second_handle, cx);
    settle(&mut first_window, &first_view);
    settle(&mut second_window, &second_view);

    assert!(first_window.simulate_close());
    close_window(&mut first_window);
    assert_eq!(closes.get(), 1);
    assert_eq!(second_window.cx.windows().len(), 1);
    press(&mut second_window, &second_view, "f9");
    assert!(second_window.update(|_, cx| second_view.read(cx).ui.menu.is_some()));

    assert!(second_window.simulate_close());
    close_window(&mut second_window);
    assert_eq!(closes.get(), 2);
    assert!(second_window.cx.windows().is_empty());
}

#[gpui::test]
fn tab_shortcuts_keep_the_other_windows_editor_and_clipboard_intact(cx: &mut TestAppContext) {
    init_runtime(cx);
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("合成.txt"), b"synthetic").unwrap();
    let (first_handle, first_view) = open_window(cx, temp.path());
    let (second_handle, second_view) = open_window(cx, temp.path());
    let mut first = VisualTestContext::from_window(first_handle, cx);
    let mut second = VisualTestContext::from_window(second_handle, cx);
    settle(&mut first, &first_view);
    settle(&mut second, &second_view);

    press(&mut first, &first_view, "ctrl-l");
    first.simulate_input("first text");
    tick(&mut first, &first_view);
    press(&mut first, &first_view, "ctrl-a ctrl-c");
    press(&mut second, &second_view, "ctrl-l ctrl-v");
    tick(&mut second, &second_view);
    assert_eq!(
        second.update(|_, cx| second_view.read(cx).ui.address.text.to_string()),
        "first text"
    );
    second.simulate_input("second text");
    tick(&mut second, &second_view);
    let input = second.update(|_, cx| second_view.read(cx).edit.as_ref().unwrap().2.clone());
    let value = second.update(|_, cx| input.read(cx).value());

    for shortcut in [
        "ctrl-t",
        "ctrl-tab",
        "ctrl-shift-tab",
        "ctrl-w",
        "ctrl-shift-t",
        "alt-1",
        "alt-9",
    ] {
        press(&mut first, &first_view, "ctrl-l");
        press(&mut first, &first_view, shortcut);
        settle(&mut first, &first_view);
        assert_eq!(routed(&mut first, &first_view).last().unwrap(), shortcut);
        second.update(|window, cx| {
            assert_eq!(second_view.read(cx).edit.as_ref().unwrap().2, input);
            assert!(input.read(cx).focus_handle(cx).is_focused(window));
            assert_eq!(input.read(cx).value(), value);
        });
    }
    assert_eq!(routed(&mut second, &second_view), ["ctrl-l"]);
    close_window(&mut first);
    close_window(&mut second);
}

#[gpui::test]
fn composing_in_one_window_does_not_block_the_other_windows_shortcuts(cx: &mut TestAppContext) {
    init_runtime(cx);
    let temp = tempfile::tempdir().unwrap();
    let (first_handle, first_view) = open_window(cx, temp.path());
    let (second_handle, second_view) = open_window(cx, temp.path());
    let mut first = VisualTestContext::from_window(first_handle, cx);
    let mut second = VisualTestContext::from_window(second_handle, cx);
    settle(&mut first, &first_view);
    settle(&mut second, &second_view);
    press(&mut first, &first_view, "ctrl-l");
    let input = first.update(|_, cx| first_view.read(cx).edit.as_ref().unwrap().2.clone());
    first.update(|window, cx| {
        input.update(cx, |state, cx| {
            state.select_all(window, cx);
            state.replace_and_mark_text_in_range(None, "ceshi", Some(5..5), window, cx);
        });
    });
    tick(&mut first, &first_view);
    for shortcut in [
        "tab",
        "escape",
        "ctrl-t",
        "ctrl-tab",
        "ctrl-shift-tab",
        "ctrl-shift-n",
        "alt-1",
        "ctrl-shift-left",
    ] {
        press(&mut first, &first_view, shortcut);
        assert_eq!(routed(&mut first, &first_view), ["ctrl-l"]);
        assert_eq!(first.update(|_, cx| first_view.read(cx).ui.tab_count()), 1);
    }
    press(&mut second, &second_view, "ctrl-t");
    settle(&mut second, &second_view);
    assert_eq!(
        second.update(|_, cx| second_view.read(cx).ui.tab_count()),
        2
    );
    first.update(|window, cx| {
        assert!(input.read(cx).focus_handle(cx).is_focused(window));
        input.update(cx, |state, cx| {
            state.replace_text_in_range(None, "测试", window, cx);
            assert!(!state.is_composing());
        });
    });
    tick(&mut first, &first_view);
    assert_eq!(
        first.update(|_, cx| first_view.read(cx).ui.address.text.to_string()),
        "测试"
    );
    close_window(&mut first);
    close_window(&mut second);
}

#[gpui::test]
fn closing_a_loading_window_releases_its_subscriptions_and_stops_polling(cx: &mut TestAppContext) {
    init_runtime(cx);
    let temp = tempfile::tempdir().unwrap();
    let (other_handle, other_view) = open_window(cx, temp.path());
    let mut other = VisualTestContext::from_window(other_handle, cx);
    settle(&mut other, &other_view);
    let drops = Rc::new(Cell::new(0));
    for index in 0..3 {
        let dir = temp.path().join(format!("loading-{index}"));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("仅合成数据.txt"), b"loading").unwrap();
        let (handle, view) = open_window(cx, &dir);
        let weak = view.downgrade();
        let sink = drops.clone();
        cx.update(|cx| {
            view.update(cx, |view, _| {
                let keys = view._keys.take().unwrap();
                view._keys = Some(Subscription::join(
                    keys,
                    Subscription::new(move || sink.set(sink.get() + 1)),
                ));
            })
        });
        let mut closing = VisualTestContext::from_window(handle, cx);
        drop(view);
        close_window(&mut closing);
        cx.update(|_| {});
        assert!(
            weak.upgrade().is_none(),
            "closed view retained by a task or callback"
        );
        assert_eq!(drops.get(), index + 1);
        // Drive another window beyond the old polling delay after removal.
        cx.executor().advance_clock(Duration::from_millis(100));
        tick(&mut other, &other_view);
        assert_eq!(cx.windows(), [other_handle]);
    }
    press(&mut other, &other_view, "f9 escape");
    assert_eq!(routed(&mut other, &other_view), ["f9", "escape"]);
    close_window(&mut other);
}
