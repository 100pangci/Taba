//! Exercise GPUI's in-memory test platform, the actual component tree and the
//! bundled 7-Zip backend without a display server.
//! Win32's IFileOpenDialog and display/IME hardware are outside this boundary.
use super::{Desktop, PlatformRequest, Preferences, Ui};
use gpui::{
    AppContext, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext,
    point, px, size,
};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::time::Duration;
use std::{fs, time::Instant};
use taba_classic::{Button, Cmd, Menu, Target};

// Optional interop run. The PowerShell acceptance script creates a fresh, isolated
// directory and supplies a leaf name only. No fixture or test secret enters the app.
fn cross_dir(mouse: bool) -> Option<std::path::PathBuf> {
    let leaf = std::env::var("TABA_CROSS_RUN").ok()?;
    assert!(
        leaf.starts_with("cross-") && leaf.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    );
    let root = std::path::absolute(std::path::Path::new("../../qa").join(leaf)).unwrap();
    assert!(root.join("prepared.json").is_file());
    let dir = root.join(if mouse { "gpui-mouse" } else { "gpui-keys" });
    fs::create_dir_all(&dir).unwrap();
    Some(dir)
}

/// Count only the input classes, never keys, user text or selected paths.
/// File-dialog callbacks are platform boundary injections, not input events.
struct InputAudit {
    case: &'static str,
    pointer: bool,
    keys: usize,
    mouse: usize,
    edits: usize,
    pickers: usize,
}
impl Drop for InputAudit {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let route = if self.pointer { "mouse" } else { "keys" };
            println!(
                "TABA_INPUT {} {} keyboard={} mouse={} edits={} pickers={}",
                self.case, route, self.keys, self.mouse, self.edits, self.pickers
            );
        }
    }
}
struct Harness<'a> {
    audit: Option<InputAudit>,
    cx: &'a mut VisualTestContext,
    view: Entity<Desktop>,
    temp: tempfile::TempDir,
}
fn harness(cx: &mut TestAppContext, width: f32, height: f32) -> Harness<'_> {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let backend = taba_core::backend_path();
        fs::create_dir_all(backend.parent().unwrap()).unwrap();
        if !backend.exists() {
            #[cfg(windows)]
            fs::copy("../../engine/7z.dll", &backend).unwrap();
            #[cfg(not(windows))]
            panic!("缺少已构建的归档后端：{}", backend.display());
        }
        fs::create_dir_all("../../qa").unwrap();
    });
    let temp = tempfile::tempdir_in("../../qa").unwrap();
    let dir = std::path::absolute(temp.path()).unwrap();
    fs::copy(
        "../taba-core/tests/data/打印机驱动.zip",
        dir.join("打印机驱动.zip"),
    )
    .unwrap();
    fs::create_dir(dir.join("输出")).unwrap();
    let ui = Ui::new(
        &dir,
        false,
        Preferences {
            language: taba_classic::Language::Chinese,
            ..Preferences::default()
        },
    );
    cx.update(gpui_kit::init);
    let mut view = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let v = cx.new(|cx| Desktop::new(ui, window, cx));
        view = Some(v.clone());
        gpui_kit::base::Root::new(v, window, cx)
    });
    cx.simulate_resize(size(px(width), px(height)));
    let mut s = Harness {
        audit: None,
        cx,
        view: view.unwrap(),
        temp,
    };
    s.settle();
    s
}
impl Harness<'_> {
    fn single_route(&mut self, pointer: bool, case: &'static str) {
        assert!(self.audit.is_none());
        self.audit = Some(InputAudit {
            case,
            pointer,
            keys: 0,
            mouse: 0,
            edits: 0,
            pickers: 0,
        });
    }
    fn note_pointer(&mut self) {
        if let Some(a) = self.audit.as_mut() {
            assert!(a.pointer, "mouse input in a keyboard-only route");
            a.mouse += 1;
        }
    }
    fn inspect<T>(&mut self, f: impl FnOnce(&Desktop) -> T) -> T {
        let view = self.view.clone();
        self.cx.update(|_, cx| f(view.read(cx)))
    }
    fn tick(&mut self) {
        let view = self.view.clone();
        self.cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                if v.ui.poll() {
                    v.sync(window, cx)
                }
            });
            window.draw(cx).clear(cx)
        });
        self.cx.run_until_parked();
    }
    fn settle(&mut self) {
        let start = Instant::now();
        loop {
            self.tick();
            if self.inspect(|v| !v.ui.is_loading() && !v.ui.busy() && !v.ui.mapping_pending()) {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "worker did not finish"
            );
            std::thread::sleep(Duration::from_millis(3));
        }
    }
    fn key(&mut self, keys: &str) {
        for key in keys.split(' ') {
            if let Some(a) = self.audit.as_mut() {
                assert!(!a.pointer, "command key in a mouse-only route");
                a.keys += 1;
            }
            self.cx.simulate_keystrokes(key);
            self.tick();
        }
    }
    fn input(&mut self, text: &str) {
        if let Some(a) = self.audit.as_mut() {
            use gpui::Focusable;
            let view = self.view.clone();
            let focused = self.cx.update(|window, cx| {
                view.read(cx)
                    .edit
                    .as_ref()
                    .is_some_and(|(_, _, field)| field.read(cx).focus_handle(cx).is_focused(window))
            });
            assert!(
                focused && !text.chars().any(char::is_control),
                "free text needs a focused editor"
            );
            a.edits += 1;
        }
        self.cx.simulate_input(text);
        self.tick()
    }
    fn at(&mut self, target: Target) -> Point<Pixels> {
        self.inspect(|v| {
            let tile = v
                .scene
                .tiles
                .iter()
                .find(|t| {
                    let a = t.area;
                    t.target == target
                        && (0..v.scene.w).contains(&(a.x + a.w / 2))
                        && (0..v.scene.h).contains(&(a.y + a.h / 2))
                        && v.scene.hit(a.x + a.w / 2, a.y + a.h / 2) == target
                })
                .unwrap_or_else(|| {
                    panic!(
                        "unreachable GPUI target {target:?} / {:?}",
                        v.ui.dialogs.last().map(|v| &v.title)
                    )
                });
            let a = tile.area;
            point(px((a.x + a.w / 2) as f32), px((a.y + a.h / 2) as f32))
        })
    }
    fn click(&mut self, target: Target) {
        self.note_pointer();
        let p = self.at(target);
        self.cx.simulate_click(p, Modifiers::default());
        self.tick();
    }
    fn open(&mut self, id: &str) {
        let row = self.inspect(|v| v.ui.browser.view.pos(id)).unwrap();
        self.click(Target::Row(row));
        self.click(Target::Row(row));
        self.settle();
    }
    fn context(&mut self, target: Target, cmd: Cmd) {
        self.open_context(target);
        let index = self.inspect(|v| {
            assert_eq!(v.ui.menu, Some(Menu::Context));
            v.ui.commands(Menu::Context)
                .iter()
                .position(|&item| item == cmd)
                .unwrap()
        });
        self.click(Target::MenuItem(index));
    }
    fn open_context(&mut self, target: Target) {
        self.note_pointer();
        let p = self.at(target);
        self.cx
            .simulate_mouse_down(p, MouseButton::Right, Modifiers::default());
        self.cx
            .simulate_mouse_up(p, MouseButton::Right, Modifiers::default());
        self.tick();
    }
    fn folder(&mut self) {
        self.choose_output(std::path::absolute(self.temp.path().join("输出")).unwrap())
    }
    fn choose_output(&mut self, path: std::path::PathBuf) {
        if let Some(a) = self.audit.as_mut() {
            a.pickers += 1;
        }
        let view = self.view.clone();
        self.cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                assert_eq!(v.ui.native.take(), Some(PlatformRequest::Folder));
                v.ui.finish_native(Some(path));
                v.sync(window, cx)
            })
        });
        self.tick()
    }
    fn compare(&mut self, mouse: bool) {
        self.settle();
        let out = self.temp.path().join("输出");
        assert_eq!(fs::read_dir(&out).unwrap().count(), 2);
        for (file, hash) in [
            (
                "打印机.cat",
                "40c100c684bebe4f796012239d8e4ee8217b5273a7805e0c461eab8912e866b9",
            ),
            (
                "打印机.inf",
                "3f3f8764e650c300b736c259964d1d1a4936c6010bace1d935e6036648376ea0",
            ),
        ] {
            assert_eq!(
                taba_core::sha256_hex(&fs::read(out.join(file)).unwrap()),
                hash
            )
        }
        if let Some(d) = cross_dir(mouse) {
            let pair = d.join("pair");
            fs::create_dir(&pair).unwrap();
            for f in ["打印机.cat", "打印机.inf"] {
                fs::copy(out.join(f), pair.join(f)).unwrap();
            }
        }
    }
}
#[gpui::test]
fn desktop_keyboard_route(cx: &mut TestAppContext) {
    let mut h = harness(cx, 800., 520.);
    h.single_route(false, "driver");
    h.key("ctrl-o");
    h.input("打印机驱动.zip");
    h.key("enter");
    h.settle();
    assert!(h.inspect(|v| v.ui.browser.archive().is_some()));
    h.key("enter");
    h.settle();
    h.key("down enter");
    h.settle();
    assert_eq!(
        h.inspect(|v| v.ui.browser.place().base.clone()),
        "Drivers/x64"
    );
    h.key("space down space alt-e");
    assert!(h.inspect(|v| v.edit.is_some() && v.ui.dialogs.len() == 1));
    h.key("tab");
    assert_eq!(h.inspect(|v| v.ui.dialogs[0].focus), 1);
    h.key("enter");
    h.folder();
    h.key("enter");
    h.compare(false);
    h.key("enter");
    for _ in 0..3 {
        h.key("backspace");
        h.settle()
    }
    assert_eq!(
        h.inspect(|v| v.ui.browser.row().unwrap().id.clone()),
        "打印机驱动.zip"
    );
}
#[gpui::test]
fn desktop_pointer_route(cx: &mut TestAppContext) {
    let mut h = harness(cx, 1000., 660.);
    h.single_route(true, "driver");
    h.open("打印机驱动.zip");
    h.open("Drivers");
    h.open("Drivers/x64");
    h.click(Target::Mark(1));
    h.click(Target::Mark(2));
    h.context(Target::Row(1), Cmd::Extract);
    h.wait_title("解压到");
    h.click(Target::Field(1));
    h.folder();
    h.click(Target::Button(Button::Ok));
    h.compare(true);
    h.click(Target::Button(Button::Ok));
    for _ in 0..3 {
        h.click(Target::Command(Cmd::Up));
        h.settle()
    }
    assert_eq!(
        h.inspect(|v| v.ui.browser.row().unwrap().id.clone()),
        "打印机驱动.zip"
    );
    assert!(h.inspect(|v| v.ui.browser.pos.marked.contains("打印机驱动.zip")));
}

impl Harness<'_> {
    fn command(&mut self, mouse: bool, cmd: Cmd, key: &str) {
        if mouse {
            self.click(Target::Command(cmd))
        } else {
            self.key(key)
        }
        #[cfg(any(windows, target_os = "linux"))]
        if cmd == Cmd::Test
            && self.inspect(|v| v.ui.dialogs.last().is_some_and(|d| d.title == "完整性测试"))
        {
            self.accept(mouse);
        }
    }
    fn action(&mut self, mouse: bool, button: Button, keys: &str) {
        if mouse {
            self.click(Target::Button(button))
        } else {
            self.key(keys)
        }
    }
    fn accept(&mut self, mouse: bool) {
        self.action(mouse, Button::Ok, "enter")
    }
    fn tab_to_ok(&mut self) {
        let limit = self.inspect(|v| v.ui.dialogs.last().unwrap().fields.len() + 4);
        for _ in 0..limit {
            if self.inspect(|v| v.ui.dialogs.last().unwrap().button() == Some(Button::Ok)) {
                return;
            }
            self.key("tab");
        }
        panic!("OK must be reachable by sequential keyboard focus");
    }
    fn menu(&mut self, mouse: bool, cmd: Cmd) {
        let tab = cmd.menu();
        if mouse {
            self.click(Target::Menu(tab))
        } else {
            self.key("f9");
            for _ in 0..tab {
                self.key("right")
            }
        }
        let index = self.inspect(|v| {
            v.ui.commands(Menu::Main(tab))
                .iter()
                .position(|&c| c == cmd)
                .unwrap()
        });
        if mouse {
            self.click(Target::MenuItem(index))
        } else {
            for _ in 0..index {
                self.key("down")
            }
            self.key("enter")
        }
    }
    fn goto(&mut self, id: &str) {
        let row = self
            .inspect(|v| v.ui.browser.view.pos(id))
            .unwrap_or_else(|| panic!("missing {id}"));
        self.key("home");
        for _ in 0..row {
            self.key("down")
        }
        assert_eq!(self.inspect(|v| v.ui.browser.row().unwrap().id.clone()), id);
    }
    fn mark(&mut self, mouse: bool, id: &str) {
        if mouse {
            let pos = self.inspect(|v| v.ui.browser.view.pos(id)).unwrap();
            self.click(Target::Mark(pos));
        } else {
            self.goto(id);
            self.key("space")
        }
    }
    fn enter(&mut self, mouse: bool, id: &str) {
        if mouse {
            self.open(id)
        } else {
            self.goto(id);
            self.key("enter");
            self.settle()
        }
    }
    fn up(&mut self, mouse: bool) {
        self.command(mouse, Cmd::Up, "backspace");
        self.settle();
    }
    fn title(&mut self, s: &str) {
        let actual = self.inspect(|v| v.ui.dialogs.last().map(|d| d.title.clone()));
        assert!(
            actual.as_ref().is_some_and(|n| n.contains(s)),
            "missing {s}, actual {actual:?}"
        );
    }
    fn filename(&mut self) -> String {
        self.inspect(|v| v.ui.browser.row().unwrap().id.clone())
    }
    fn fixtures(&mut self, mouse: bool) {
        let dir = self.temp.path();
        fs::create_dir_all(dir.join("素材/空目录")).unwrap();
        if let Some(root) = cross_dir(mouse) {
            let src = root.parent().unwrap().join("sources");
            for f in [
                "素材/-中文.txt",
                "素材/@文書.txt",
                "素材/日本語/こんにちは.txt",
                "素材/更多/分支/1 & [2].txt",
                "素材/空 文件.txt",
                "素材/e\u{301}-😀.txt",
                "说明.txt",
            ] {
                fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
                fs::copy(src.join(f), dir.join(f)).unwrap();
            }
        } else {
            fs::write(dir.join("素材/@文書.txt"), b"read only").unwrap();
            fs::write(dir.join("说明.txt"), "交付说明").unwrap();
        }
        fs::copy(
            "../taba-core/tests/data/打印机驱动.zip",
            dir.join("删除副本.zip"),
        )
        .unwrap();
        let sample = std::path::Path::new("../../qa/gpui/大型.zip");
        if sample.is_file() {
            fs::copy(sample, dir.join("搜索.zip")).unwrap();
        } else {
            fs::copy("../taba-core/tests/data/搜索.zip", dir.join("搜索.zip")).unwrap();
        }
        self.command(mouse, Cmd::Refresh, "f5");
        self.settle();
    }
    fn package(&mut self, mouse: bool, seven: bool) {
        let dir = self.temp.path().to_owned();
        self.menu(mouse, Cmd::Clear);
        self.mark(mouse, "素材");
        self.mark(mouse, "说明.txt");
        self.command(mouse, Cmd::Add, "alt-a");
        self.title("添加到新压缩包");
        let name = format!(
            "{}.{}",
            dir.file_name().unwrap().to_string_lossy(),
            if seven { "7z" } else { "zip" }
        );
        if seven {
            if mouse {
                self.click(Target::Field(3));
                self.click(Target::Option(1))
            } else {
                self.key("tab tab tab right");
                self.tab_to_ok();
            }
        }
        assert_eq!(
            self.inspect(|v| v.ui.dialogs[0].get("name").to_owned()),
            name
        );
        self.accept(mouse);
        self.settle();
        self.title("添加 · 完成");
        self.accept(mouse);
        assert_eq!(self.filename(), name);
        self.command(mouse, Cmd::Test, "alt-t");
        self.settle();
        self.title("测试 · 完成");
        self.accept(mouse);
        self.command(mouse, Cmd::Info, "alt-enter");
        self.settle();
        self.title("压缩包信息");
        self.accept(mouse);
        self.enter(mouse, &name);
        assert!(self.inspect(|v| v.ui.browser.view.pos("素材").is_some()));
        let out = dir.join(if seven { "out7" } else { "outz" });
        let archive = self.inspect(|v| v.ui.browser.archive().cloned()).unwrap();
        let req = taba_core::ExtractRequest {
            selection: taba_core::Selection::all(),
            dest: out.clone(),
            conflict: taba_core::Conflict::Fail,
        };
        taba_core::extract(&archive, &req, None, &taba_core::Control::default()).unwrap();
        assert!(out.join("素材/空目录").is_dir());
        for item in ["素材/@文書.txt", "说明.txt"] {
            assert_eq!(
                fs::read(out.join(item)).unwrap(),
                fs::read(dir.join(item)).unwrap()
            );
        }
        if let Some(root) = cross_dir(mouse) {
            fs::copy(
                dir.join(&name),
                root.join(if seven { "交付.7z" } else { "交付.zip" }),
            )
            .unwrap();
        }
        self.up(mouse);
    }
    fn search(&mut self, mouse: bool) {
        self.enter(mouse, "搜索.zip");
        self.inspect(|v| assert!(v.ui.browser.count() >= 128));
        if mouse {
            self.click(Target::Header(0))
        } else {
            self.key("tab tab tab tab enter")
        }
        self.settle();
        assert!(self.inspect(|v| v.ui.browser.view.sort.reverse));
        if mouse {
            self.click(Target::Scroll)
        } else {
            self.key("pagedown")
        }
        assert!(self.inspect(|v| v.ui.browser.pos.top > 0));
        self.command(mouse, Cmd::Find, "ctrl-f");
        self.input("目标说明");
        self.accept(mouse);
        self.settle();
        assert_eq!(self.filename(), "资料/日本語/目标说明.txt");
        self.command(mouse, Cmd::Preview, "alt-v");
        self.settle();
        self.title("纯文本");
        if mouse {
            self.click(Target::Page(1));
            self.click(Target::Button(Button::Copy))
        } else {
            self.key("pagedown tab enter shift-tab")
        }
        assert!(self.inspect(|v| v.ui.dialogs[0].top > 0));
        self.accept(mouse);
        self.menu(mouse, Cmd::Locate);
        self.settle();
        assert_eq!(
            self.inspect(|v| v.ui.browser.place().base.clone()),
            "资料/日本語"
        );
        self.mark(mouse, "资料/日本語/目标说明.txt");
        self.command(mouse, Cmd::Extract, "alt-e");
        if mouse {
            self.click(Target::Field(1))
        } else {
            self.key("tab enter")
        }
        self.folder();
        self.accept(mouse);
        self.settle();
        self.title("解压到 · 完成");
        self.accept(mouse);
        let out = self.temp.path().join("输出");
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
        assert_eq!(
            fs::read_to_string(out.join("目标说明.txt")).unwrap(),
            "安全なテキスト • Taba 说明\n".repeat(200)
        );
        for _ in 0..3 {
            self.up(mouse)
        }
    }
    fn remove_entry(&mut self, mouse: bool) {
        let copy = self.temp.path().join("删除副本.zip");
        let before = fs::read(&copy).unwrap();
        for id in ["删除副本.zip", "Drivers", "Drivers/x64"] {
            self.enter(mouse, id)
        }
        self.mark(mouse, "Drivers/x64/打印机.inf");
        self.command(mouse, Cmd::Delete, "delete");
        self.settle();
        self.title("从压缩包移除");
        self.action(mouse, Button::Confirm, "tab enter");
        self.title("再次确认删除");
        self.action(mouse, Button::Close, "enter");
        self.title("从压缩包移除");
        self.action(mouse, Button::Close, "escape");
        assert_eq!(fs::read(&copy).unwrap(), before);
        self.command(mouse, Cmd::Delete, "delete");
        self.settle();
        self.title("从压缩包移除");
        for _ in 0..2 {
            self.action(mouse, Button::Confirm, "tab enter")
        }
        self.settle();
        self.title("删除 · 完成");
        self.accept(mouse);
        assert!(self.inspect(|v| v.ui.browser.view.pos("Drivers/x64/打印机.inf").is_none()));
        assert!(self.inspect(|v| {
            v.ui.browser
                .archive()
                .unwrap()
                .entries
                .iter()
                .any(|e| e.path == "Drivers/arm64/打印机.inf")
        }));
        assert_eq!(
            fs::read(self.temp.path().join("打印机驱动.zip")).unwrap(),
            before
        );
    }
}
fn desktop_workflow(cx: &mut TestAppContext, mouse: bool) {
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "desktop_workflow");
    h.fixtures(mouse);
    h.package(mouse, false);
    h.package(mouse, true);
    h.search(mouse);
    h.remove_entry(mouse);
    for _ in 0..3 {
        h.up(mouse)
    }
    assert_eq!(h.filename(), "删除副本.zip");
    if let Some(root) = cross_dir(mouse) {
        // Both pointer and keyboard paths open, test and extract the packages
        // created by the portable CLI and by the real TUI process.
        for source in ["cli", "tui-keys", "tui-mouse"] {
            for ext in ["zip", "7z"] {
                let name = format!("{source}.{ext}");
                let foreign = root.parent().unwrap().join("foreign").join(&name);
                // Reuse a fixed name so the pointer target is visible at 800 x 520.
                let local = format!("0.{ext}");
                fs::copy(&foreign, h.temp.path().join(&local)).unwrap();
                h.command(mouse, Cmd::Refresh, "f5");
                h.settle();
                h.enter(mouse, &local);
                assert!(h.inspect(|v| v.ui.browser.view.pos("说明.txt").is_some()));
                h.command(mouse, Cmd::Test, "alt-t");
                h.settle();
                h.title("测试 · 完成");
                h.accept(mouse);
                h.command(mouse, Cmd::Extract, "alt-e");
                h.title("解压到");
                if mouse {
                    h.click(Target::Field(1))
                } else {
                    h.key("tab enter")
                }
                let dest = root.join(format!("from-{name}"));
                fs::create_dir(&dest).unwrap();
                h.choose_output(dest.clone());
                h.accept(mouse);
                h.settle();
                h.title("解压到 · 完成");
                h.accept(mouse);
                assert!(dest.join("说明.txt").is_file());
                h.up(mouse);
                println!(
                    "GPUI {} 已打开、测试和提取 {name}",
                    if mouse { "鼠标" } else { "键盘" }
                );
            }
        }
    }
}
#[gpui::test]
fn pointer_package_search_remove(cx: &mut TestAppContext) {
    desktop_workflow(cx, true)
}
#[gpui::test]
fn keyboard_package_search_remove(cx: &mut TestAppContext) {
    desktop_workflow(cx, false)
}

impl Harness<'_> {
    fn wait_for(&mut self, condition: impl Fn(&Ui) -> bool) {
        let start = Instant::now();
        loop {
            self.tick();
            if self.inspect(|v| condition(&v.ui)) {
                break;
            }
            if start.elapsed() > Duration::from_secs(20) {
                let state = self.inspect(|v| v.ui.dialogs.last().map(|d| d.title.clone()));
                panic!("timed out waiting for desktop state, top sheet {state:?}");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn wait_title(&mut self, name: &str) {
        self.wait_for(|ui| ui.dialogs.last().is_some_and(|d| d.title.contains(name)));
    }
    fn typed_secret(&mut self, password: &str) {
        self.input(password);
        self.inspect(|v| {
            assert!(v.ui.dialogs.last().is_some_and(|d| !d.show));
            assert!(!v.scene.tiles.iter().any(|t| t.text.contains(password)));
        })
    }
    fn pause_task(&mut self, mouse: bool, cancel: bool, action: &str) {
        use taba_core::Phase;
        self.wait_for(|ui| ui.progress().is_some_and(|v| v.bytes > 262144));
        self.action(mouse, Button::Pause, "left left space");
        self.wait_for(|ui| ui.progress().is_some_and(|v| v.phase == Phase::Paused));
        let before = self.inspect(|v| v.ui.progress().unwrap());
        std::thread::sleep(Duration::from_millis(180));
        let after = self.inspect(|v| v.ui.progress().unwrap());
        assert_eq!(
            (before.bytes, before.done, before.elapsed),
            (after.bytes, after.done, after.elapsed)
        );
        assert_eq!(before.id, after.id);
        eprintln!(
            "GPUI {} {action}, paused 180 ms, physical bytes {} -> {}, cancel={cancel}",
            if mouse { "pointer" } else { "keys" },
            before.bytes,
            after.bytes
        );
        if cancel {
            self.action(mouse, Button::Cancel, "right right right space")
        } else {
            self.action(mouse, Button::Pause, "space")
        }
        self.wait_title(&format!(
            "{action} · {}",
            if cancel { "已取消" } else { "完成" }
        ));
        self.accept(mouse);
        self.settle()
    }
}
fn protected_delivery(cx: &mut TestAppContext, mouse: bool) {
    use std::{
        hash::{BuildHasher, RandomState},
        io::Write,
    };
    let mut h = harness(cx, 1000., 660.);
    h.single_route(mouse, "protected_delivery");
    let root = h.temp.path().to_owned();
    let src = root.join("数据.bin");
    {
        let mut out = fs::File::create_new(&src).unwrap();
        let mut state = 0xabc91288u32;
        let mut buf = vec![0; 262144];
        for _ in 0..48 {
            for n in buf.as_chunks_mut::<4>().0 {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                n.copy_from_slice(&state.to_le_bytes());
            }
            out.write_all(&buf).unwrap();
        }
    }
    let secret = taba_core::Secret::new(format!("{:016x}", RandomState::new().hash_one(42)));
    let bad = taba_core::Secret::new(format!("{:016x}", RandomState::new().hash_one(7)));
    let before = Sha256::digest(fs::read(&src).unwrap());
    h.command(mouse, Cmd::Refresh, "f5");
    h.settle();
    h.mark(mouse, "数据.bin");
    h.command(mouse, Cmd::Add, "f2");
    if mouse {
        h.click(Target::Field(3));
        h.click(Target::Option(1));
        h.click(Target::Field(6));
        h.click(Target::Field(0));
        h.click(Target::Option(2));
        h.click(Target::Field(2));
    } else {
        h.key("tab tab tab right tab tab enter right right tab tab")
    }
    h.title("字典、分卷与密码");
    h.input("4");
    if mouse {
        h.click(Target::Field(4))
    } else {
        h.key("tab tab")
    }
    h.typed_secret(&secret);
    if mouse {
        h.click(Target::Field(5))
    } else {
        h.key("tab")
    }
    h.typed_secret(&secret);
    if mouse {
        h.click(Target::Field(7))
    } else {
        h.key("tab tab space");
        h.tab_to_ok();
    }
    h.accept(mouse);
    h.title("添加到新压缩包");
    h.accept(mouse);
    h.pause_task(mouse, false, "添加");
    let first = "数据.7z.001";
    assert_eq!(h.filename(), first);
    let a = taba_core::list(
        &root.join(first),
        Some(&secret),
        &taba_core::Control::default(),
    )
    .unwrap();
    assert!(a.header_encrypted && a.parts.len() >= 3);
    assert!(a.entries[0].method.contains("LZMA2:20"));
    assert_eq!(a.stamps[0].size, 4 << 20);
    let part = &a.parts[1];
    let moved = root.join("missing-part");
    fs::rename(part, &moved).unwrap();
    h.command(mouse, Cmd::Test, "f7");
    h.settle();
    h.title("测试 · 失败");
    assert!(h.inspect(|v| {
        v.ui.dialogs[0]
            .lines
            .iter()
            .any(|line| line.contains("数据.7z.002"))
    }));
    h.accept(mouse);
    fs::rename(&moved, part).unwrap();
    h.command(mouse, Cmd::Test, "f7");
    h.wait_title("请输入密码");
    h.action(mouse, Button::Close, "escape");
    h.settle();
    h.command(mouse, Cmd::Test, "f7");
    h.wait_title("请输入密码");
    let id = h.inspect(|v| v.ui.progress().unwrap().id);
    h.typed_secret(&bad);
    h.accept(mouse);
    h.wait_title("请重试密码");
    assert_eq!(id, h.inspect(|v| v.ui.progress().unwrap().id));
    h.typed_secret(&secret);
    h.accept(mouse);
    h.wait_title("测试 · 完成");
    h.accept(mouse);
    h.settle();
    if mouse {
        let row = h.inspect(|v| v.ui.browser.pos.cursor);
        h.click(Target::Row(row));
        h.click(Target::Row(row));
    } else {
        h.key("enter")
    }
    h.wait_title("请输入密码");
    h.typed_secret(&secret);
    h.accept(mouse);
    h.settle();
    h.mark(mouse, "数据.bin");
    h.command(mouse, Cmd::Extract, "f6");
    h.title("解压到");
    if mouse {
        h.click(Target::ClearField(0))
    }
    h.input(".");
    h.accept(mouse);
    h.wait_title("请输入密码");
    h.typed_secret(&secret);
    h.accept(mouse);
    h.wait_title("文件冲突");
    assert_eq!(
        h.inspect(|v| v.ui.dialogs.last().unwrap().button()),
        Some(Button::Close)
    );
    h.action(mouse, Button::Rename, "tab tab enter");
    h.wait_title("解压到 · 完成");
    h.accept(mouse);
    assert_eq!(
        Sha256::digest(fs::read(root.join("数据 (1).bin")).unwrap()),
        before
    );
    h.up(mouse);
    h.menu(mouse, Cmd::Clear);
    h.mark(mouse, "数据.bin");
    h.command(mouse, Cmd::Add, "f2");
    h.accept(mouse);
    h.pause_task(mouse, true, "添加");
    assert!(!root.join("数据.zip").exists());
    assert_eq!(Sha256::digest(fs::read(src).unwrap()), before);
    assert!(!fs::read_dir(root).unwrap().any(|p| {
        p.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".taba-")
    }));
}
#[gpui::test]
fn pointer_encryption_conflict_cancel(cx: &mut TestAppContext) {
    protected_delivery(cx, true)
}
#[gpui::test]
fn keyboard_encryption_conflict_cancel(cx: &mut TestAppContext) {
    protected_delivery(cx, false)
}

#[gpui::test]
fn secret_reconceal_keeps_in_progress_value(cx: &mut TestAppContext) {
    use std::hash::{BuildHasher, RandomState};
    let password = taba_core::Secret::new(format!("{:016x}", RandomState::new().hash_one(852)));
    let mut h = harness(cx, 800., 520.);
    h.key("f2");
    h.click(Target::Field(6));
    assert!(h.inspect(|v| v.ui.dialogs.last().unwrap().focus == 4));
    h.click(Target::Field(6)); // Temporarily show, no screenshots or logs.
    h.click(Target::Field(4));
    h.input(&password);
    assert!(h.inspect(|v| {
        let d = v.ui.dialogs.last().unwrap();
        d.show && d.get("pass") == password.as_str()
    }));
    h.key("ctrl-a ctrl-c ctrl-x");
    h.cx.update(|_, cx| {
        assert!(
            !cx.read_from_clipboard()
                .and_then(|v| v.text())
                .is_some_and(|v| v.contains(password.as_str()))
        )
    });
    let view = h.view.clone();
    h.cx.update(|_, cx| {
        view.update(cx, |v, _| {
            v.ui.dialogs.last_mut().unwrap().reveal_until = Some(Instant::now())
        });
    });
    h.tick();
    assert!(h.inspect(|v| {
        let d = v.ui.dialogs.last().unwrap();
        !d.show
            && d.get("pass") == password.as_str()
            && !v
                .scene
                .tiles
                .iter()
                .any(|t| t.text.contains(password.as_str()))
    }));
    h.key("ctrl-a ctrl-c ctrl-x");
    h.cx.update(|_, cx| {
        assert!(
            !cx.read_from_clipboard()
                .and_then(|v| v.text())
                .is_some_and(|v| v.contains(password.as_str()))
        )
    });
    h.key("tab");
    h.typed_secret(&password);
    h.key("enter");
    h.title("添加到新压缩包");
    h.key("escape");
}

fn menu_and_edit(cx: &mut TestAppContext, mouse: bool) {
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "menu_and_edit");
    h.fixtures(mouse);
    h.menu(mouse, Cmd::All);
    assert!(h.inspect(|v| v.ui.browser.count() == v.ui.browser.pos.marked.len()));
    h.menu(mouse, Cmd::Invert);
    assert!(h.inspect(|v| v.ui.browser.pos.marked.is_empty()));
    if mouse {
        h.click(Target::Row(1))
    } else {
        h.key("home down")
    }
    h.menu(mouse, Cmd::Anchor);
    if mouse {
        h.click(Target::Row(3))
    } else {
        h.key("down down")
    }
    h.menu(mouse, Cmd::Range);
    assert_eq!(h.inspect(|v| v.ui.browser.pos.marked.len()), 3);
    h.menu(mouse, Cmd::Clear);
    h.menu(mouse, Cmd::Filter);
    h.input("打印机");
    h.accept(mouse);
    h.settle();
    assert_eq!(h.filename(), "打印机驱动.zip");
    assert_eq!(h.inspect(|v| v.ui.browser.count()), 1);
    h.menu(mouse, Cmd::Unfilter);
    h.settle();
    h.menu(mouse, Cmd::Settings);
    h.title("设置");
    if mouse {
        h.click(Target::Field(1));
        h.click(Target::Option(2));
    } else {
        h.key("tab enter down escape shift-tab")
    }
    h.action(mouse, Button::Close, "escape");
    h.menu(mouse, Cmd::Layout);
    h.title("显示与排序");
    h.action(mouse, Button::Close, "escape");
    h.menu(mouse, Cmd::Help);
    h.title("操作与快捷键");
    if mouse {
        h.click(Target::Page(1));
    } else {
        h.key("pagedown")
    }
    assert!(h.inspect(|v| v.ui.dialogs.last().unwrap().top > 0));
    h.accept(mouse);
    h.menu(mouse, Cmd::About);
    h.title("关于 Taba");
    h.accept(mouse);
    h.menu(mouse, Cmd::Tasks);
    h.title("任务列表");
    h.accept(mouse);
    if mouse {
        h.click(Target::Command(Cmd::Actions));
        h.click(Target::Popup);
    } else {
        h.key("shift-f10 escape")
    }
    assert!(h.inspect(|v| v.ui.menu.is_none()));
    if mouse {
        h.click(Target::Address);
    } else {
        h.key("ctrl-l")
    }
    h.input("这里没有文件.zip");
    if mouse {
        h.click(Target::Go)
    } else {
        h.key("enter")
    }
    h.settle();
    h.title("操作未完成");
    h.accept(mouse);
    assert!(h.inspect(|v| v.ui.focus == taba_classic::Focus::Address
        && v.ui.address.text.as_str() == "这里没有文件.zip"));
    if mouse {
        h.click(Target::ClearAddress);
    } else {
        h.key("ctrl-a")
    }
    h.input("素材");
    if mouse {
        h.click(Target::Go)
    } else {
        h.key("enter")
    }
    h.settle();
    assert!(h.inspect(|v| v.ui.browser.place().source.ends_with("素材")));
    h.command(mouse, Cmd::Back, "alt-left");
    h.settle();
    assert!(h.inspect(|v| v.ui.browser.view.pos("打印机驱动.zip").is_some()));
    h.command(mouse, Cmd::Next, "alt-right");
    h.settle();
    assert!(h.inspect(|v| v.ui.browser.place().source.ends_with("素材")));
}
#[gpui::test]
fn pointer_menus_and_recovery(cx: &mut TestAppContext) {
    menu_and_edit(cx, true)
}
#[gpui::test]
fn keyboard_menus_and_recovery(cx: &mut TestAppContext) {
    menu_and_edit(cx, false)
}

#[gpui::test]
fn desktop_context_menu_states_its_scope(cx: &mut TestAppContext) {
    let mut h = harness(cx, 1000., 660.);
    h.single_route(true, "context_scope");
    for path in ["打印机驱动.zip", "Drivers", "Drivers/x64"] {
        h.enter(true, path);
    }
    let row = h
        .inspect(|v| v.ui.browser.view.pos("Drivers/x64/打印机.cat"))
        .unwrap();
    h.mark(true, "Drivers/x64/打印机.cat");
    h.mark(true, "Drivers/x64/说明.txt");
    // A marked row keeps the selection of the menu.
    h.open_context(Target::Row(row));
    assert_eq!(h.inspect(|v| v.ui.menu), Some(Menu::Context));
    assert_eq!(
        h.inspect(|v| v.ui.context_scope()),
        Some("已选 2 项".to_owned())
    );
    let tiles = h.inspect(|v| {
        v.scene
            .tiles
            .iter()
            .map(|t| t.text.clone())
            .collect::<Vec<_>>()
    });
    assert!(
        tiles.iter().any(|t| t.contains("解压到（2 项）")),
        "{tiles:?}"
    );
    assert!(tiles.iter().any(|t| t.contains("已选 2 项")), "{tiles:?}");
    assert!(tiles.iter().any(|t| t.contains("F6")), "{tiles:?}");
    // The extract entry shows one chord. (Alt+Enter of Info is another item.)
    assert!(
        tiles
            .iter()
            .all(|t| !t.contains("解压到（2 项）  F6  Alt+E")),
        "{tiles:?}"
    );
    // The entry still runs from the menu.
    let index = h.inspect(|v| {
        v.ui.commands(Menu::Context)
            .iter()
            .position(|&c| c == Cmd::Extract)
            .unwrap()
    });
    h.click(Target::MenuItem(index));
    h.settle();
    h.title("解压到");
}

#[gpui::test]
fn desktop_context_menu_runs_from_the_keyboard(cx: &mut TestAppContext) {
    let mut h = harness(cx, 1000., 660.);
    h.single_route(false, "context_keys");
    for path in ["打印机驱动.zip", "Drivers", "Drivers/x64"] {
        h.enter(false, path);
    }
    h.key("down shift-f10");
    assert_eq!(h.inspect(|v| v.ui.menu), Some(Menu::Context));
    let tiles = h.inspect(|v| {
        v.scene
            .tiles
            .iter()
            .map(|t| t.text.clone())
            .collect::<Vec<_>>()
    });
    assert!(
        tiles.iter().any(|t| t.contains("解压到（1 项）")),
        "{tiles:?}"
    );
    h.key("down enter");
    h.settle();
    h.title("解压到");
}

fn overwrite_dialog(cx: &mut TestAppContext, mouse: bool) {
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "overwrite_dialog");
    let target = h.temp.path().join("输出/打印机.cat");
    fs::write(&target, b"old sentinel").unwrap();
    for path in ["打印机驱动.zip", "Drivers", "Drivers/x64"] {
        h.enter(mouse, path)
    }
    h.mark(mouse, "Drivers/x64/打印机.cat");
    h.command(mouse, Cmd::Extract, "f6");
    if mouse {
        h.click(Target::Field(1));
    } else {
        h.key("tab enter");
    }
    h.folder();
    if mouse {
        h.click(Target::Field(3));
        h.click(Target::Option(4));
    } else {
        #[cfg(any(windows, target_os = "linux"))]
        h.key("shift-tab shift-tab shift-tab left left");
        #[cfg(not(any(windows, target_os = "linux")))]
        h.key("shift-tab shift-tab left left");
        assert_eq!(
            h.inspect(|v| v.ui.dialogs.last().unwrap().index("conflict")),
            4
        );
        h.tab_to_ok();
    }
    h.accept(mouse);
    h.title("确认覆盖同名文件");
    h.action(mouse, Button::Close, "enter");
    assert_eq!(fs::read(&target).unwrap(), b"old sentinel");
    h.title("解压到");
    h.accept(mouse);
    h.title("确认覆盖同名文件");
    h.action(mouse, Button::Overwrite, "tab enter");
    h.settle();
    h.title("解压到 · 完成");
    h.accept(mouse);
    assert_eq!(
        taba_core::sha256_hex(&fs::read(target).unwrap()),
        "40c100c684bebe4f796012239d8e4ee8217b5273a7805e0c461eab8912e866b9"
    );
}
#[gpui::test]
fn pointer_overwrite_requires_consent(cx: &mut TestAppContext) {
    overwrite_dialog(cx, true)
}
#[gpui::test]
fn keyboard_overwrite_requires_consent(cx: &mut TestAppContext) {
    overwrite_dialog(cx, false)
}

fn ordinary_seven_and_zip_aes(cx: &mut TestAppContext, mouse: bool) {
    use std::hash::{BuildHasher, RandomState};
    use taba_core::{
        Conflict, Control, CreateOptions, ExtractRequest, Format, Selection, create, extract, list,
    };
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "ordinary_seven_and_zip_aes");
    let root = std::path::absolute(h.temp.path()).unwrap();
    let src = root.join("附件.txt");
    fs::write(&src, "随包说明 • 原始内容").unwrap();
    let control = Control::default();
    let sample = list(&root.join("打印机驱动.zip"), None, &control).unwrap();
    extract(
        &sample,
        &ExtractRequest {
            selection: Selection::all(),
            dest: root.clone(),
            conflict: Conflict::Fail,
        },
        None,
        &control,
    )
    .unwrap();
    let review = root.join("Drivers/复核");
    fs::create_dir(&review).unwrap();
    for i in 0..8u8 {
        fs::write(review.join(format!("清单{i}.txt")), [i]).unwrap();
    }
    let copy = root.join("保留.7z");
    create(
        &copy,
        &[root.join("Drivers")],
        &CreateOptions {
            format: Format::Seven,
            ..Default::default()
        },
        &control,
    )
    .unwrap();
    let before = Sha256::digest(fs::read(&copy).unwrap());
    h.command(mouse, Cmd::Refresh, "f5");
    h.settle();
    for id in ["保留.7z", "Drivers"] {
        h.enter(mouse, id)
    }
    h.mark(mouse, "Drivers/复核");
    h.command(mouse, Cmd::Delete, "delete");
    h.settle();
    h.title("从压缩包移除");
    let n = h.inspect(|v| v.ui.dialogs[0].lines.len());
    h.action(mouse, Button::Expand, "tab tab enter");
    for i in 0..8 {
        assert!(h.inspect(|v| {
            v.ui.dialogs[0]
                .lines
                .concat()
                .contains(&format!("清单{i}.txt"))
        }));
    }
    h.action(mouse, Button::Collapse, "enter");
    assert_eq!(h.inspect(|v| v.ui.dialogs[0].lines.len()), n);
    h.action(mouse, Button::Close, "escape");
    assert_eq!(Sha256::digest(fs::read(&copy).unwrap()), before);
    h.mark(mouse, "Drivers/复核");
    h.enter(mouse, "Drivers/x64");
    h.mark(mouse, "Drivers/x64/打印机.inf");
    h.command(mouse, Cmd::Delete, "delete");
    h.settle();
    h.action(mouse, Button::Confirm, "tab enter");
    h.action(mouse, Button::Close, "enter");
    h.action(mouse, Button::Close, "escape");
    assert_eq!(Sha256::digest(fs::read(&copy).unwrap()), before);
    h.command(mouse, Cmd::Delete, "delete");
    h.settle();
    h.action(mouse, Button::Confirm, "tab enter");
    h.action(mouse, Button::Confirm, "tab enter");
    h.settle();
    h.title("删除 · 完成");
    h.accept(mouse);
    let after = list(&copy, None, &control).unwrap();
    assert!(
        !after
            .entries
            .iter()
            .any(|e| e.path == "Drivers/x64/打印机.inf")
    );
    let out = root.join("比对");
    extract(
        &after,
        &ExtractRequest {
            selection: Selection::all(),
            dest: out.clone(),
            conflict: Conflict::Fail,
        },
        None,
        &control,
    )
    .unwrap();
    assert!(out.join("Drivers/空目录").is_dir());
    for name in [
        "Drivers/arm64/打印机.inf",
        "Drivers/x64/打印机.cat",
        "Drivers/x64/说明.txt",
    ] {
        assert_eq!(
            fs::read(root.join(name)).unwrap(),
            fs::read(out.join(name)).unwrap()
        );
    }
    for _ in 0..3 {
        h.up(mouse);
    }
    h.menu(mouse, Cmd::Clear);
    h.mark(mouse, "附件.txt");
    h.command(mouse, Cmd::Add, "f2");
    let sentinel = root.join("同名.zip");
    fs::write(&sentinel, b"keep this").unwrap();
    if mouse {
        h.click(Target::ClearField(0));
    }
    h.input("同名.zip");
    if mouse {
        h.click(Target::Field(6))
    } else {
        h.key("tab tab tab tab tab enter")
    }
    h.title("字典、分卷与密码");
    let secret = taba_core::Secret::new(format!("{:016x}", RandomState::new().hash_one(8)));
    let wrong = taba_core::Secret::new(format!("{:016x}", RandomState::new().hash_one(3)));
    if mouse {
        h.click(Target::Field(4))
    }
    h.typed_secret(&secret);
    assert!(
        h.inspect(|v| v.ui.dialogs.last().unwrap().get("pass") == secret.as_str()),
        "first field did not receive text"
    );
    if mouse {
        h.click(Target::Field(5))
    } else {
        h.key("tab")
    }
    h.typed_secret(&wrong);
    assert!(
        h.inspect(|v| v.ui.dialogs.last().unwrap().get("again") == wrong.as_str()),
        "second field did not receive text"
    );
    h.accept(mouse);
    assert!(
        h.inspect(|v| v.ui.dialogs.last().unwrap().error.contains("不一致")),
        "password mismatch was not shown, dialog state {:?}",
        h.inspect(|v| v.ui.dialogs.last().map(|d| (
            d.title.clone(),
            d.focus,
            d.button(),
            d.error.chars().count()
        )))
    );
    if mouse {
        h.click(Target::ClearField(5));
        assert!(
            h.inspect(|v| v.ui.dialogs.last().unwrap().get("again").is_empty()),
            "failed to clear"
        );
    } else {
        h.key("ctrl-a")
    }
    h.typed_secret(&secret);
    assert!(
        h.inspect(|v| v.ui.dialogs.last().unwrap().get("again") == secret.as_str()),
        "corrected field did not receive text"
    );
    h.accept(mouse);
    h.title("添加到新压缩包");
    h.accept(mouse);
    h.settle();
    h.title("添加到新压缩包");
    assert!(h.inspect(|v| v.ui.dialogs[0].error.contains("修改文件名")));
    assert_eq!(fs::read(&sentinel).unwrap(), b"keep this");
    if mouse {
        h.click(Target::ClearField(0));
    }
    h.input("附件.zip");
    h.accept(mouse);
    h.settle();
    h.title("添加 · 完成");
    assert_eq!(fs::read(&sentinel).unwrap(), b"keep this");
    assert!(h.inspect(|v| v.ui.dialogs[0].lines.iter().any(|s| s.contains("AES-256"))));
    h.accept(mouse);
    h.command(mouse, Cmd::Test, "f7");
    h.wait_title("请输入密码");
    h.typed_secret(&wrong);
    h.accept(mouse);
    h.wait_title("请重试密码");
    h.typed_secret(&secret);
    h.accept(mouse);
    h.wait_title("测试 · 完成");
    h.accept(mouse);
    h.enter(mouse, "附件.zip");
    h.mark(mouse, "附件.txt");
    assert!(h.inspect(|v| v.ui.reason(Cmd::Delete).is_some_and(|s| s.contains("加密"))));
    h.command(mouse, Cmd::Preview, "f4");
    h.wait_title("查看");
    assert!(h.inspect(|v| {
        let prompt = v.ui.dialogs.last().unwrap();
        prompt.button() == Some(Button::Close) && prompt.lines.iter().any(|s| s.contains("明文"))
    }));
    h.action(mouse, Button::Confirm, "tab enter");
    h.wait_title("请输入密码");
    h.typed_secret(&secret);
    h.accept(mouse);
    h.wait_title("纯文本");
    assert!(h.inspect(|v| v.ui.dialogs[0].lines[0].contains("随包说明")));
    h.accept(mouse);
    h.command(mouse, Cmd::Extract, "f6");
    if mouse {
        h.click(Target::ClearField(0))
    }
    h.input("输出");
    h.accept(mouse);
    h.wait_title("请输入密码");
    h.typed_secret(&secret);
    h.accept(mouse);
    h.wait_title("解压到 · 完成");
    h.accept(mouse);
    assert_eq!(
        Sha256::digest(fs::read(src).unwrap()),
        Sha256::digest(fs::read(root.join("输出/附件.txt")).unwrap())
    );
}
#[gpui::test]
fn pointer_seven_delete_and_zip_aes(cx: &mut TestAppContext) {
    ordinary_seven_and_zip_aes(cx, true)
}
#[gpui::test]
fn keyboard_seven_delete_and_zip_aes(cx: &mut TestAppContext) {
    ordinary_seven_and_zip_aes(cx, false)
}

#[gpui::test]
fn ime_composition_does_not_navigate_or_move_focus(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler as _;
    use taba_classic::Focus;
    let mut h = harness(cx, 800., 520.);
    h.key("space ctrl-l ctrl-a delete");
    assert!(h.inspect(|v| v.ui.address.text.is_empty()));
    let input = h.inspect(|v| v.edit.as_ref().unwrap().2.clone());
    for key in ["tab", "escape", "enter"] {
        h.cx.update(|window, cx| {
            input.update(cx, |state, cx| {
                state.select_all(window, cx);
                state.replace_and_mark_text_in_range(None, "dayin", Some(5..5), window, cx);
                assert!(state.is_composing());
            })
        });
        h.tick();
        h.key(key);
        assert!(
            h.inspect(|v| v.ui.focus == Focus::Address
                && v.ui.dialogs.is_empty()
                && !v.ui.is_loading()
                && v.ui.browser.archive().is_none()
                && v.edit.as_ref().is_some_and(|(_, _, field)| *field == input)),
            "controller took over an IME key ({key})"
        );
    }
    h.cx.update(|window, cx| {
        input.update(cx, |state, cx| {
            state.replace_text_in_range(None, "打印机驱动", window, cx);
            assert!(!state.is_composing());
        })
    });
    h.tick();
    h.input(".zip");
    assert!(h.inspect(|v| v.ui.address.text.as_str() == "打印机驱动.zip"));
    h.key("enter");
    h.settle();
    assert!(h.inspect(
        |v| v.ui.browser.archive().is_some() && v.ui.browser.view.pos("Drivers").is_some()
    ));
}

fn rar_read_only(cx: &mut TestAppContext, mouse: bool) {
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "rar_read_only");
    for (tag, name, entry, sha) in [
        (
            "rar_windows",
            "传统资料.rar",
            "testdir/test.txt",
            "2d45c5f87d1b6cef59a1d67a0ddeea9c75a7df81e5b64d30ecff39199b411bd9",
        ),
        (
            "rar5_compressed",
            "新版资料.rar",
            "test.bin",
            "588870a2dade35c2650fbb7898c9a9c7f21fce7c281198604e8d0c9737f2c375",
        ),
    ] {
        let source = h.temp.path().join(name);
        fs::copy(
            format!("../taba-core/tests/data/libarchive/test_read_format_{tag}.rar"),
            &source,
        )
        .unwrap();
        let before = fs::read(&source).unwrap();
        h.command(mouse, Cmd::Refresh, "f5");
        h.settle();
        h.enter(mouse, name);
        let format = if tag.starts_with("rar5") {
            "RAR5"
        } else {
            "RAR"
        };
        assert_eq!(
            h.inspect(|v| v.ui.browser.archive().unwrap().format.name()),
            format
        );
        h.command(mouse, Cmd::Info, "alt-enter");
        h.settle();
        h.title("压缩包信息");
        h.accept(mouse);
        h.command(mouse, Cmd::Test, "f7");
        h.settle();
        h.title("测试 · 完成");
        h.accept(mouse);
        if let Some((parent, _)) = entry.rsplit_once('/') {
            h.enter(mouse, parent);
        }
        h.mark(mouse, entry);
        h.command(mouse, Cmd::Delete, "delete");
        assert!(h.inspect(|v| v.ui.dialogs.is_empty() && v.ui.message.contains("只读")));
        h.command(mouse, Cmd::Extract, "f6");
        h.title("解压到");
        if mouse {
            h.click(Target::ClearField(0))
        }
        h.input(tag);
        h.accept(mouse);
        h.settle();
        h.title("解压到 · 完成");
        h.accept(mouse);
        let output = h.temp.path().join(tag);
        assert_eq!(fs::read_dir(&output).unwrap().count(), 1);
        let bytes = fs::read(output.join(entry.rsplit('/').next().unwrap())).unwrap();
        assert_eq!(taba_core::sha256_hex(&bytes), sha);
        assert_eq!(before, fs::read(&source).unwrap());
        for _ in entry.split('/') {
            h.up(mouse)
        }
    }
}

#[gpui::test]
fn pointer_rar_and_rar5(cx: &mut TestAppContext) {
    rar_read_only(cx, true)
}
#[gpui::test]
fn keyboard_rar_and_rar5(cx: &mut TestAppContext) {
    rar_read_only(cx, false)
}

fn pause_read_tasks(cx: &mut TestAppContext, mouse: bool) {
    use std::io::Write;
    use taba_core::{Control, CreateOptions, Format, Level};
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "pause_read_tasks");
    let root = h.temp.path().to_path_buf();
    let source = root.join("数据.bin");
    let archive = root.join("进度.7z");
    let dest = root.join("输出");
    {
        let mut out = fs::File::create_new(&source).unwrap();
        let mut seed = 0x73decab9_u32;
        let mut bytes = vec![0; 256 * 1024];
        for _ in 0..48 {
            for block in bytes.as_chunks_mut::<4>().0 {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                block.copy_from_slice(&(seed & 0x0f0f0f0f).to_le_bytes());
            }
            out.write_all(&bytes).unwrap();
        }
    }
    taba_core::create(
        &archive,
        std::slice::from_ref(&source),
        &CreateOptions {
            format: Format::Seven,
            level: Level::Fast,
            dictionary: Some(1 << 20),
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap();
    let sha = |path: &std::path::Path| {
        let mut input = fs::File::open(path).unwrap();
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = input.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        taba_core::hex_lower(&hasher.finalize())
    };
    let initial = sha(&archive);
    let expected = sha(&source);
    h.command(mouse, Cmd::Refresh, "f5");
    h.settle();
    h.enter(mouse, "进度.7z");
    for cmd in [Cmd::Test, Cmd::Extract] {
        for cancel in [true, false] {
            if cmd == Cmd::Test {
                h.command(mouse, cmd, "f7")
            } else {
                h.command(mouse, cmd, "f6");
                h.title("解压到");
                if mouse {
                    h.click(Target::ClearField(0))
                }
                h.input("输出");
                h.accept(mouse);
            }
            h.pause_task(mouse, cancel, cmd.label());
            if !cancel && cmd == Cmd::Extract {
                assert_eq!(sha(&dest.join("数据.bin")), expected);
            } else {
                assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
            }
            assert_eq!(initial, sha(&archive));
            assert!(!fs::read_dir(&dest).unwrap().any(|p| {
                p.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".taba-")
            }));
        }
    }
}
#[gpui::test]
fn pointer_pause_read_tasks(cx: &mut TestAppContext) {
    pause_read_tasks(cx, true)
}
#[gpui::test]
fn keyboard_pause_read_tasks(cx: &mut TestAppContext) {
    pause_read_tasks(cx, false)
}

fn zip_header_warning(cx: &mut TestAppContext, mouse: bool) {
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "zip_header_warning");
    let name = "日期待核对.zip";
    let p = h.temp.path().join(name);
    fs::copy(format!("../taba-core/tests/data/{name}"), &p).unwrap();
    let original = fs::read(&p).unwrap();
    h.command(mouse, Cmd::Refresh, "f5");
    h.settle();
    h.enter(mouse, name);
    assert!(h.inspect(|v| v.ui.message.contains("包头警告 0x2")));
    h.command(mouse, Cmd::Info, "alt-enter");
    h.title("压缩包信息");
    assert!(h.inspect(|v| {
        v.ui.dialogs
            .last()
            .unwrap()
            .lines
            .concat()
            .contains("包头警告 0x2")
            && v.scene
                .tiles
                .iter()
                .any(|t| t.role == taba_classic::Role::Text && t.text.contains("包头警告 0x2"))
    }));
    h.accept(mouse);
    h.command(mouse, Cmd::Test, "f7");
    h.settle();
    h.title("测试 · 部分完成");
    h.accept(mouse);
    h.mark(mouse, "核对.txt");
    h.command(mouse, Cmd::Delete, "delete");
    assert!(h.inspect(|v| v.ui.message.contains("无法保证保留内容") && v.ui.dialogs.is_empty()));
    h.command(mouse, Cmd::Extract, "f6");
    h.title("解压到");
    assert!(h.inspect(|v| {
        v.ui.dialogs
            .last()
            .unwrap()
            .lines
            .concat()
            .contains("包头警告 0x2")
    }));
    h.accept(mouse);
    h.settle();
    h.title("解压到 · 部分完成");
    assert!(h.inspect(|v| {
        v.ui.dialogs
            .last()
            .unwrap()
            .lines
            .concat()
            .contains("包头警告 0x2")
    }));
    assert_eq!(
        fs::read(h.temp.path().join("日期待核对/核对.txt")).unwrap(),
        b"Taba text"
    );
    assert_eq!(fs::read(&p).unwrap(), original);
    h.accept(mouse);
    h.menu(mouse, Cmd::Tasks);
    h.title("任务列表");
    if mouse {
        h.click(Target::Item(1))
    } else {
        h.key("down enter")
    }
    h.title("任务记录");
    assert!(h.inspect(|v| {
        v.ui.dialogs
            .last()
            .unwrap()
            .lines
            .concat()
            .contains("测试 · 部分完成")
    }));
    h.action(mouse, Button::Copy, "tab enter");
    h.action(mouse, Button::Ok, "escape");
    h.title("任务列表");
    assert_eq!(h.inspect(|v| v.ui.dialogs.last().unwrap().chosen), 1);
    h.action(mouse, Button::Ok, "escape");
}
#[gpui::test]
fn pointer_zip_header_warning(cx: &mut TestAppContext) {
    zip_header_warning(cx, true)
}
#[gpui::test]
fn keyboard_zip_header_warning(cx: &mut TestAppContext) {
    zip_header_warning(cx, false)
}

fn recovery_notice(cx: &mut TestAppContext, mouse: bool) {
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "recovery_notice");
    let name = ".taba-a1b2c3d4e5f6g7h8";
    let stage = h.temp.path().join(name);
    let note = "Taba 暂存说明.txt";
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join(note), "测试暂存说明，确认来源后再处理。").unwrap();
    fs::write(stage.join("14"), b"belongs to the first process").unwrap();
    h.command(mouse, Cmd::Refresh, "f5");
    h.settle();
    assert!(h.inspect(|v| v.ui.message.contains("暂存待核对") && v.ui.message.contains(name)));
    h.enter(mouse, name);
    assert!(h.inspect(|v| v.ui.message.contains("请先查看")));
    h.enter(mouse, note);
    h.title("纯文本");
    assert!(h.inspect(|v| {
        v.ui.dialogs
            .last()
            .unwrap()
            .lines
            .concat()
            .contains("确认来源")
    }));
    h.accept(mouse);
    h.up(mouse);
    h.mark(mouse, name);
    h.command(mouse, Cmd::Add, "f2");
    h.title("添加到新压缩包");
    h.accept(mouse);
    h.settle();
    assert!(h.inspect(|v| {
        v.ui.dialogs
            .last()
            .unwrap()
            .lines
            .concat()
            .contains("任务暂存目录")
    }));
    assert_eq!(
        fs::read(stage.join("14")).unwrap(),
        b"belongs to the first process"
    );
    assert_eq!(fs::read_dir(h.temp.path()).unwrap().count(), 3);
}

#[gpui::test]
fn pointer_stage_recovery(cx: &mut TestAppContext) {
    recovery_notice(cx, true)
}
#[gpui::test]
fn keyboard_stage_recovery(cx: &mut TestAppContext) {
    recovery_notice(cx, false)
}

fn address_history(cx: &mut TestAppContext, mouse: bool) {
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "address_history");
    assert!(h.inspect(|v| v.ui.reason(Cmd::History).is_some()));
    h.enter(mouse, "打印机驱动.zip");
    h.enter(mouse, "Drivers");
    h.enter(mouse, "Drivers/x64");
    h.mark(mouse, "Drivers/x64/打印机.cat");
    h.up(mouse);
    assert_eq!(h.filename(), "Drivers/x64");
    let parent = h.inspect(|v| v.ui.browser.address());
    if mouse {
        h.click(Target::Address)
    } else {
        h.key("ctrl-l")
    }
    h.input("这段草稿不应写入历史");
    if mouse {
        h.click(Target::Command(Cmd::History))
    } else {
        h.key("down")
    }
    h.title("地址历史");
    assert!(h.inspect(|v| {
        let d = v.ui.dialogs.last().unwrap();
        d.chosen == 0
            && d.lines.len() == 3
            && d.lines[0].ends_with(r" » \Drivers\x64")
            && !d.lines.iter().any(|s| s.contains("草稿"))
    }));
    h.action(mouse, Button::Close, "escape");
    assert!(h.inspect(|v| v.ui.focus == taba_classic::Focus::Address
        && v.ui.address.text.as_str() == "这段草稿不应写入历史"));
    if mouse {
        h.click(Target::Restore)
    } else {
        h.key("escape")
    }
    if mouse {
        h.click(Target::Command(Cmd::History))
    } else {
        h.key("alt-down")
    }
    h.title("地址历史");
    if mouse {
        h.click(Target::Item(0))
    } else {
        h.key("enter")
    }
    assert!(h.inspect(|v| v.ui.focus == taba_classic::Focus::Address
        && v.ui.address.text.ends_with(r" » \Drivers\x64")
        && v.ui.browser.address() == parent
        && v.ui.dialogs.is_empty()));
    if mouse {
        h.click(Target::Go)
    } else {
        h.key("enter")
    }
    h.settle();
    assert!(h.inspect(|v| v.ui.browser.place().base == "Drivers/x64"
        && v.ui.browser.pos.marked.len() == 1
        && v.ui.browser.pos.marked.contains("Drivers/x64/打印机.cat")));
    h.menu(mouse, Cmd::History);
    h.title("地址历史");
    if mouse {
        h.click(Target::Item(2))
    } else {
        h.key("end enter")
    }
    if mouse {
        h.click(Target::Go)
    } else {
        h.key("enter")
    }
    h.settle();
    assert!(h.inspect(|v| v.ui.browser.archive().is_none() && v.ui.browser.count() == 2));
}
#[gpui::test]
fn pointer_address_history(cx: &mut TestAppContext) {
    address_history(cx, true)
}
#[gpui::test]
fn keyboard_address_history(cx: &mut TestAppContext) {
    address_history(cx, false)
}

fn large_scope(cx: &mut TestAppContext, mouse: bool) {
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "large_scope");
    h.fixtures(mouse);
    h.enter(mouse, "搜索.zip");
    let n = h.inspect(|v| v.ui.browser.count());
    assert!(n >= 128);
    let first = "文書 000000.txt";
    if mouse {
        let index = h.inspect(|v| v.ui.browser.view.pos(first)).unwrap();
        h.click(Target::Row(index));
        h.click(Target::All);
    } else {
        h.goto(first);
        h.key("ctrl-a");
    }
    let selection = h.inspect(|v| v.ui.browser.pos.marked.len());
    assert_eq!(n, selection);
    h.command(mouse, Cmd::Extract, "f6");
    h.title("解压到");
    assert!(h.inspect(|v| {
        let taba_classic::Review::Extract { request, .. } = v.ui.review().unwrap() else {
            return false;
        };
        request.selection.entries.len() == n
            && v.ui.dialogs[0].lines.join(" ").contains(&format!("{n} 项"))
    }));
    h.action(mouse, Button::Close, "escape");
    // Cursor stays on the now unmarked file. Explicitly request just that row.
    h.mark(mouse, first);
    assert_eq!(h.filename(), first);
    assert!(h.inspect(|v| v.ui.browser.pos.marked.len() == n - 1));
    h.command(mouse, Cmd::Extract, "alt-e");
    if mouse {
        h.click(Target::OnlyCurrent)
    } else {
        h.key("tab tab right right")
    }
    h.settle();
    assert!(h.inspect(|v| {
        let taba_classic::Review::Extract { request, .. } = v.ui.review().unwrap() else {
            return false;
        };
        request.selection.entries == [first] && v.ui.dialogs[0].lines.join(" ").contains("仅当前项")
    }));
    if mouse {
        h.click(Target::Field(1))
    } else {
        h.key("shift-tab enter")
    }
    h.folder();
    h.accept(mouse);
    h.settle();
    h.title("解压到 · 完成");
    let output = h.temp.path().join("输出");
    assert_eq!(fs::read_dir(&output).unwrap().count(), 1);
    assert_eq!(fs::read(output.join(first)).unwrap(), b"0");
    eprintln!("GPUI {n} marked, switched to one unmarked current file, verified sole output");
}
#[gpui::test]
fn pointer_large_scope(cx: &mut TestAppContext) {
    large_scope(cx, true)
}
#[gpui::test]
fn keyboard_large_scope(cx: &mut TestAppContext) {
    large_scope(cx, false)
}

fn implicit_parents(cx: &mut TestAppContext, mouse: bool) {
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "implicit_parents");
    let root = h.temp.path().to_owned();
    fs::copy("../taba-core/tests/data/搜索.zip", root.join("隐式.zip")).unwrap();
    let folder = root.join("保留层");
    fs::create_dir_all(folder.join("显式")).unwrap();
    fs::write(folder.join("显式/移除.txt"), b"remove").unwrap();
    fs::write(folder.join("保留.txt"), b"saved").unwrap();
    taba_core::create(
        &root.join("显式.zip"),
        &[folder],
        &Default::default(),
        &Default::default(),
    )
    .unwrap();
    h.command(mouse, Cmd::Refresh, "f5");
    h.settle();
    for (name, parents, file, current) in [
        (
            "隐式.zip",
            ["资料", "资料/日本語"],
            "资料/日本語/目标说明.txt",
            "",
        ),
        (
            "显式.zip",
            ["保留层", "保留层/显式"],
            "保留层/显式/移除.txt",
            "保留层/显式",
        ),
    ] {
        h.enter(mouse, name);
        h.enter(mouse, parents[0]);
        h.enter(mouse, parents[1]);
        h.mark(mouse, file);
        h.command(mouse, Cmd::Delete, "delete");
        h.settle();
        for _ in 0..2 {
            h.action(mouse, Button::Confirm, "tab enter");
        }
        h.settle();
        h.title("删除 · 完成");
        assert!(h.inspect(|v| v.ui.dialogs[0].error.is_empty()));
        h.accept(mouse);
        assert!(h.inspect(
            |v| v.ui.browser.place().base == current && v.ui.browser.view.pos(file).is_none()
        ));
        if current.is_empty() {
            assert_eq!(h.filename(), "文書 000000.txt");
            assert!(h.inspect(|v| {
                v.ui.browser
                    .address_history()
                    .iter()
                    .all(|s| !s.contains("资料"))
            }));
            h.command(mouse, Cmd::Back, "alt-left");
            h.settle();
        } else {
            assert_eq!(h.inspect(|v| v.ui.browser.count()), 0);
            for _ in 0..3 {
                h.up(mouse)
            }
        }
        assert_eq!(h.filename(), name);
        assert!(h.inspect(|v| v.ui.browser.archive().is_none()));
    }
}
#[gpui::test]
fn pointer_implicit_parents(cx: &mut TestAppContext) {
    implicit_parents(cx, true)
}
#[gpui::test]
fn keyboard_implicit_parents(cx: &mut TestAppContext) {
    implicit_parents(cx, false)
}

#[gpui::test]
fn help_reports_pointer_delivery_and_size(cx: &mut TestAppContext) {
    let mut h = harness(cx, 800., 520.);
    h.open("打印机驱动.zip");
    h.context(Target::Row(1), Cmd::Info);
    h.settle();
    h.title("压缩包信息");
    h.accept(true);
    h.menu(true, Cmd::Help);
    h.wait_for(|ui| {
        ui.dialogs
            .last()
            .is_some_and(|d| d.lines.iter().any(|line| line.contains("7-Zip 26.06")))
    });
    let status = h.inspect(|v| v.ui.dialogs.last().unwrap().lines.join("\n"));
    for term in ["窗口 800 × 520 逻辑像素", "双击行 1", "右键 1/1", "已找到"] {
        assert!(status.contains(term), "{term} missing in {status}");
    }
    h.cx.simulate_resize(size(px(1000.), px(660.)));
    h.tick();
    h.title("操作与快捷键");
    assert!(h.inspect(|v| v.ui.dialogs[0].lines[1].contains("窗口 1000 × 660")));
    h.accept(true);
    h.key("f1");
    assert!(h.inspect(|v| v.ui.dialogs[0].lines[1].contains("窗口 1000 × 660")));
}

fn changed_target_and_cancelled_conflict(cx: &mut TestAppContext, mouse: bool) {
    use std::{fs::File, io::Write};
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "changed_target_and_cancelled_conflict");
    let dir = h.temp.path().join("输出");
    let cat = dir.join("打印机.cat");
    let inf = dir.join("打印机.inf");
    fs::write(&cat, b"version A").unwrap();
    fs::write(&inf, b"sentinel").unwrap();
    let original_time = cat.metadata().unwrap().modified().unwrap();
    for path in ["打印机驱动.zip", "Drivers", "Drivers/x64"] {
        h.enter(mouse, path)
    }
    for name in ["Drivers/x64/打印机.cat", "Drivers/x64/打印机.inf"] {
        h.mark(mouse, name);
    }
    for attempt in 0..2 {
        h.command(mouse, Cmd::Extract, "f6");
        if mouse {
            h.click(Target::Field(1))
        } else {
            h.key("tab enter")
        }
        h.folder();
        h.accept(mouse);
        h.wait_title("文件冲突");
        assert!(h.inspect(|v| {
            v.ui.dialogs
                .last()
                .unwrap()
                .lines
                .join("")
                .contains("打印机.cat")
                && v.scene
                    .tiles
                    .iter()
                    .filter(|t| t.role == taba_classic::Role::Text)
                    .map(|t| t.text.as_str())
                    .collect::<String>()
                    .contains("打印机.cat")
        }));
        if attempt == 0 {
            h.action(mouse, Button::Skip, "tab enter");
            h.wait_for(|ui| {
                ui.dialogs.last().is_some_and(|d| {
                    d.title == "文件冲突" && d.lines.join("").contains("打印机.inf")
                })
            });
            h.action(mouse, Button::Close, "enter");
            h.settle();
            h.title("解压到 · 已取消");
            assert!(h.inspect(|v| {
                v.ui.dialogs
                    .last()
                    .unwrap()
                    .lines
                    .iter()
                    .any(|s| s == "跳过  打印机.cat")
            }));
            assert_eq!(fs::read(&cat).unwrap(), b"version A");
        } else {
            let mut f = File::options().write(true).open(&cat).unwrap();
            f.write_all(b"version B").unwrap();
            f.set_modified(original_time).unwrap();
            drop(f);
            h.action(mouse, Button::Overwrite, "tab tab tab enter");
            h.wait_title("解压到 · 失败");
            assert!(h.inspect(|v| {
                v.ui.dialogs
                    .last()
                    .unwrap()
                    .lines
                    .join("")
                    .contains("已变化")
            }));
            assert_eq!(fs::read(&cat).unwrap(), b"version B");
        }
        h.accept(mouse);
        assert_eq!(fs::read(&inf).unwrap(), b"sentinel");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    }
}

#[gpui::test]
fn pointer_changed_target_and_cancelled_conflict(cx: &mut TestAppContext) {
    changed_target_and_cancelled_conflict(cx, true)
}
#[gpui::test]
fn keyboard_changed_target_and_cancelled_conflict(cx: &mut TestAppContext) {
    changed_target_and_cancelled_conflict(cx, false)
}

#[gpui::test]
fn mixed_keyboard_marks_and_pointer_confirmation(cx: &mut TestAppContext) {
    let mut h = harness(cx, 800., 520.);
    for path in ["打印机驱动.zip", "Drivers", "Drivers/x64"] {
        h.open(path);
    }
    h.key("home down space");
    h.click(Target::Mark(2));
    assert_eq!(h.inspect(|v| v.ui.browser.pos.marked.len()), 2);
    h.key("f6");
    h.title("解压到");
    h.click(Target::Field(1));
    h.folder();
    h.click(Target::Button(Button::Ok));
    h.settle();
    h.title("解压到 · 完成");
    h.accept(true);
    let dir = h.temp.path().join("输出");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    for (name, expected) in [
        (
            "打印机.cat",
            "40c100c684bebe4f796012239d8e4ee8217b5273a7805e0c461eab8912e866b9",
        ),
        (
            "打印机.inf",
            "3f3f8764e650c300b736c259964d1d1a4936c6010bace1d935e6036648376ea0",
        ),
    ] {
        assert_eq!(
            taba_core::sha256_hex(&fs::read(dir.join(name)).unwrap()),
            expected
        );
    }
    assert_eq!(h.inspect(|v| v.ui.browser.pos.marked.len()), 2);
}

impl Harness<'_> {
    fn wheel(&mut self, at: Point<Pixels>, lines: f32) {
        self.note_pointer();
        self.cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Lines(point(0., lines)),
            ..Default::default()
        });
        self.tick()
    }
    fn drag(&mut self, start: Point<Pixels>, end: Point<Pixels>) {
        self.note_pointer();
        self.cx
            .simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        self.cx
            .simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        self.tick();
        self.cx
            .simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        self.tick();
    }
}

#[gpui::test]
fn pointer_drag_wheel_scale_and_release(cx: &mut TestAppContext) {
    let mut h = harness(cx, 800., 520.);
    let root = h.temp.path().to_owned();
    fs::copy("../taba-core/tests/data/搜索.zip", root.join("缩放.zip")).unwrap();
    h.click(Target::Command(Cmd::Refresh));
    h.settle();
    h.open("缩放.zip");
    let first = h.at(Target::Row(1));
    h.wheel(first, -1.);
    assert_eq!(h.inspect(|v| v.ui.browser.pos.top), 3);
    let start = h.at(Target::Divider(0));
    let end = point(start.x - px(32.), start.y);
    h.drag(start, end);
    let shifted = h.at(Target::Divider(0));
    assert!((f32::from(start.x - shifted.x) - 32.).abs() <= 1.);
    let mark = 4;
    h.click(Target::Mark(mark));
    let id = h.inspect(|v| v.ui.browser.view.at(mark).unwrap().id.clone());
    let command = h.at(Target::Command(Cmd::Extract));
    let row = h.at(Target::Row(mark));
    h.drag(command, row);
    assert!(h.inspect(|v| v.ui.dialogs.is_empty() && v.ui.browser.pos.marked.contains(&id)));
    h.cx.simulate_mouse_down(command, MouseButton::Left, Modifiers::default());
    h.cx.simulate_resize(size(px(1000.), px(660.)));
    h.tick();
    let release = h.at(Target::Command(Cmd::Extract));
    h.cx.simulate_mouse_up(release, MouseButton::Left, Modifiers::default());
    h.tick();
    assert!(h.inspect(|v| v.ui.dialogs.is_empty() && v.ui.capture.is_none()));
    let mut selected = true;
    for k in [1., 1.25, 1.5, 2.] {
        h.cx.simulate_scale_factor_change(k);
        h.tick();
        assert_eq!(h.cx.update(|w, _| w.scale_factor()), k);
        let pos = h.inspect(|v| v.ui.browser.view.pos(&id)).unwrap();
        h.click(Target::Mark(pos));
        selected = !selected;
        assert_eq!(
            h.inspect(|v| v.ui.browser.pos.marked.contains(&id)),
            selected,
            "scale {k}"
        );
    }
    h.menu(true, Cmd::Help);
    let close = h.at(Target::Button(Button::Ok));
    h.wheel(close, -1.);
    assert_eq!(h.inspect(|v| v.ui.dialogs.last().unwrap().top), 0);
    let body = h.inspect(|v| v.scene.modal_content);
    h.wheel(point(px((body.x + 3) as f32), px((body.y + 4) as f32)), -1.);
    assert_eq!(h.inspect(|v| v.ui.dialogs.last().unwrap().top), 3);
    h.accept(true);
    assert_eq!(h.inspect(|v| v.ui.browser.pos.top), 3);
    assert!(h.inspect(|v| v.ui.browser.pos.marked.contains(&id)));
    println!(
        "GPUI TestPlatform logical scale inputs 1.0, 1.25, 1.5, 2.0. Drag, wheel and resize preserve marked ID."
    );
}

#[gpui::test]
fn native_close_callback_while_backend_paused(cx: &mut TestAppContext) {
    use std::io::Write;
    use taba_core::Phase;
    let mut h = harness(cx, 800., 520.);
    let root = h.temp.path().to_owned();
    let src = root.join("停机样本.bin");
    {
        let mut f = fs::File::create_new(&src).unwrap();
        let mut data = vec![0u8; 256 * 1024];
        let mut seed = 0x386d1f71_u32;
        for _ in 0..48 {
            for word in data.as_chunks_mut::<4>().0 {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                word.copy_from_slice(&seed.to_le_bytes());
            }
            f.write_all(&data).unwrap();
        }
    }
    let sha = || {
        let mut file = fs::File::open(&src).unwrap();
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = file.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        taba_core::hex_lower(&hasher.finalize())
    };
    let prior = sha();
    let handle = h.view.clone();
    h.cx.update(|_, cx| handle.update(cx, |v, _| v.ui.prefs.last = Some(v.ui.current_dir())));
    h.command(true, Cmd::Refresh, "f5");
    h.settle();
    h.mark(true, "停机样本.bin");
    h.command(true, Cmd::Add, "f2");
    h.accept(true);
    h.wait_for(|ui| ui.progress().is_some_and(|p| p.bytes > 262144));
    h.click(Target::Button(Button::Pause));
    h.wait_for(|ui| ui.progress().is_some_and(|p| p.phase == Phase::Paused));
    let before = h.inspect(|v| v.ui.progress().unwrap());
    for round in 0..2 {
        assert!(!h.cx.simulate_close());
        h.tick();
        h.title("任务尚未结束");
        assert_eq!(
            h.inspect(|v| v.ui.dialogs.last().unwrap().button()),
            Some(Button::Close)
        );
        if round == 0 {
            h.key("enter");
            h.title("任务进度");
            let now = h.inspect(|v| v.ui.progress().unwrap());
            assert_eq!(now.id, before.id);
            assert_eq!(now.bytes, before.bytes);
            assert_eq!(now.phase, Phase::Paused);
        }
    }
    let quit = h.at(Target::Button(Button::Quit));
    h.cx.simulate_click(quit, Modifiers::default());
    let started = Instant::now();
    while !h.cx.cx.read(|cx| handle.read(cx).ui.exit) {
        h.cx.update(|window, cx| {
            handle.update(cx, |v, cx| {
                if v.ui.poll() {
                    v.sync(window, cx);
                }
            })
        });
        h.cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(4));
        assert!(started.elapsed() < Duration::from_secs(12));
    }
    assert!(
        h.cx.cx
            .read(|cx| cx.windows().is_empty() && !handle.read(cx).ui.busy())
    );
    assert_eq!(prior, sha());
    assert!(!root.join("停机样本.zip").exists());
    assert!(!fs::read_dir(&root).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".taba-")
    }));
    println!(
        "GPUI TestPlatform close callback: returned to same paused task, cancelled, joined and closed with no output or temporary files."
    );
}

#[gpui::test]
fn pointer_shift_click_from_cursor_and_fast_ctrl_toggle(cx: &mut TestAppContext) {
    let mut h = harness(cx, 800., 520.);
    for path in ["打印机驱动.zip", "Drivers", "Drivers/x64"] {
        h.open(path);
    }
    assert_eq!(h.inspect(|v| v.ui.browser.pos.cursor), 1);
    let last = h.at(Target::Row(3));
    h.cx.simulate_mouse_down(
        last,
        MouseButton::Left,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    h.cx.simulate_mouse_up(last, MouseButton::Left, Modifiers::default());
    h.tick();
    assert_eq!(h.inspect(|v| v.ui.browser.pos.marked.len()), 3);
    h.menu(true, Cmd::Clear);
    h.click(Target::Row(3));
    h.cx.simulate_mouse_down(
        last,
        MouseButton::Left,
        Modifiers {
            control: true,
            ..Default::default()
        },
    );
    h.cx.simulate_mouse_up(last, MouseButton::Left, Modifiers::default());
    h.settle();
    assert!(h.inspect(|v| v.ui.dialogs.is_empty() && v.ui.browser.pos.marked.is_empty()));
}

fn zip64_limits(cx: &mut TestAppContext, mouse: bool) {
    let mut h = harness(cx, 800., 520.);
    h.single_route(mouse, "zip64_limits");
    let root = std::path::absolute(h.temp.path()).unwrap();
    // A one-byte file only. Adjust the declared length in both ZIP64
    // records in the test copy without ever creating a large source.
    for (name, size) in [("上限.zip", (1u64 << 40) + 1), ("容量.zip", 1u64 << 40)] {
        let image = include_bytes!("../../taba-core/tests/data/单字节.zip");
        let mut data = image.to_vec();
        let fields = image
            .windows(12)
            .enumerate()
            .filter(|(_, window)| *window == b"\x01\x00\x08\x00\x01\x00\x00\x00\x00\x00\x00\x00")
            .map(|(i, _)| i + 4)
            .collect::<Vec<_>>();
        assert_eq!(fields.len(), 2);
        for offset in fields {
            data[offset..offset + 8].copy_from_slice(&size.to_le_bytes());
        }
        let archive = root.join(name);
        fs::write(&archive, &data).unwrap();
        h.command(mouse, Cmd::Refresh, "f5");
        h.settle();
        h.enter(mouse, name);
        h.mark(mouse, "one.txt");
        h.command(mouse, Cmd::Extract, "f6");
        h.title("解压到");
        h.accept(mouse);
        h.settle();
        h.title("解压到 · 失败");
        let detail = h.inspect(|v| v.ui.dialogs.last().unwrap().lines.concat());
        let dest = archive.with_extension("");
        let expected = if size > (1u64 << 40) {
            "单次展开上限"
        } else if detail.contains("空间不足") {
            assert!(
                h.inspect(|v| v
                    .ui
                    .dialogs
                    .last()
                    .unwrap()
                    .lines
                    .concat()
                    .contains(dest.to_str().unwrap())),
                "{detail}"
            );
            "空间不足"
        } else {
            // For volumes with more than 1 TiB free, the size mismatch
            // should still prevent the file from being delivered.
            "数据或校验码损坏"
        };
        assert!(
            detail.contains(expected) && !detail.contains(".taba-"),
            "{detail}"
        );
        assert!(!dest.exists());
        assert_eq!(fs::read(&archive).unwrap(), data);
        assert!(fs::read_dir(&root).unwrap().all(|i| {
            !i.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".taba-")
        }));
        h.accept(mouse);
        h.up(mouse);
        println!("GPUI ZIP64 {expected}, no destination or residual stage");
    }
}
#[gpui::test]
fn pointer_zip64_limits(cx: &mut TestAppContext) {
    zip64_limits(cx, true)
}
#[gpui::test]
fn keyboard_zip64_limits(cx: &mut TestAppContext) {
    zip64_limits(cx, false)
}
