#[cfg(target_os = "linux")]
#[path = "../../lease_test.rs"]
mod lease_test;

use super::*;
use std::{collections::HashSet, fs, thread, time::Duration};

fn sandbox() -> tempfile::TempDir {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        #[cfg(windows)]
        {
            let dll = backend_path();
            fs::create_dir_all(dll.parent().unwrap()).unwrap();
            if !dll.exists() {
                fs::copy("../../engine/7z.dll", dll).unwrap();
            }
        }
        #[cfg(target_os = "linux")]
        assert!(backend_path().is_file(), "缺少 Linux 原生引擎");
        fs::create_dir_all("../../qa").unwrap();
    });
    let temp = tempfile::tempdir_in("../../qa").unwrap();
    let root = temp.path();
    fs::copy(
        "../taba-core/tests/data/打印机驱动.zip",
        root.join("打印机驱动.zip"),
    )
    .unwrap();
    fs::create_dir(root.join("输出")).unwrap();
    fs::create_dir_all(root.join("素材/空目录")).unwrap();
    fs::write(root.join("说明.txt"), "file").unwrap();
    temp
}
fn run(path: &Path, terminal: bool) -> Ui {
    let mut v = Ui::new(
        path,
        terminal,
        Preferences {
            language: Language::Chinese,
            ..Preferences::default()
        },
    );
    settle(&mut v);
    v.prefs.last = v.last_open.clone();
    v
}
fn settle(ui: &mut Ui) {
    let first = Instant::now();
    loop {
        ui.poll();
        if !ui.is_loading() && !ui.busy() && !ui.mapping_pending() {
            break;
        }
        assert!(first.elapsed() < Duration::from_secs(8), "timeout");
        thread::sleep(Duration::from_millis(1));
    }
}
fn frame(ui: &mut Ui) -> Scene {
    let (w, h) = if ui.terminal { (80, 24) } else { (800, 520) };
    Scene::build(ui, w, h)
}
fn point(scene: &Scene, target: &Target) -> (i32, i32) {
    for tile in &scene.tiles {
        let a = tile.area;
        let (x, y) = (a.x + a.w / 2, a.y + a.h / 2);
        if &tile.target == target
            && scene.hit(x, y) == *target
            && (0..scene.w).contains(&x)
            && (0..scene.h).contains(&y)
        {
            return (x, y);
        }
    }
    panic!("unreachable {target:?} on {}x{}", scene.w, scene.h);
}
fn click(ui: &mut Ui, target: Target) {
    let s = frame(ui);
    let (x, y) = point(&s, &target);
    ui.pointer(&s, x, y, Pointer::Left, Mods::default());
    ui.pointer(&s, x, y, Pointer::Up, Mods::default());
}
fn keys(ui: &mut Ui, s: &str) {
    for key in s.split_whitespace() {
        ui.key(key, false)
    }
}
fn menu(ui: &mut Ui, cmd: Cmd, mouse: bool) {
    let index = cmd.menu();
    if mouse {
        click(ui, Target::Menu(index))
    } else {
        ui.key(if ui.terminal { "m" } else { "f9" }, false);
        for _ in 0..index {
            ui.key("right", false)
        }
    }
    let current = Menu::Main(index);
    assert_eq!(ui.menu, Some(current));
    let slot = ui.commands(current).iter().position(|&v| v == cmd).unwrap();
    assert_eq!(ui.reason(cmd), None, "{cmd:?}");
    if mouse {
        click(ui, Target::MenuItem(slot))
    } else {
        for _ in 0..slot {
            ui.key("down", false)
        }
        ui.key("enter", false)
    }
    wait_for_preflight(ui);
}
fn wait_for_preflight(ui: &mut Ui) {
    let start = Instant::now();
    while ui.preflight.is_some() {
        ui.poll_preflight();
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::yield_now();
    }
}
fn fields(ui: &Ui, ids: &[&str]) {
    let dialog = ui.dialogs.last().expect("sheet");
    assert_eq!(dialog.fields.iter().map(|f| f.id).collect::<Vec<_>>(), ids);
}
fn x64(dir: &Path, terminal: bool) -> Ui {
    let mut v = run(&dir.join("打印机驱动.zip"), terminal);
    keys(&mut v, "enter");
    settle(&mut v);
    keys(&mut v, "down enter");
    settle(&mut v);
    assert_eq!(v.browser.place().base, "Drivers/x64");
    v
}
fn focus(ui: &mut Ui, name: &str) {
    let i = ui.browser.view.pos(name).unwrap();
    ui.browser.cursor(i, false);
    ui.browser.ensure_visible(ui.page)
}

#[test]
fn command_ids_and_shortcuts_are_unique() {
    let mut ids = HashSet::new();
    let mut keys = HashSet::new();
    for &cmd in COMMANDS {
        assert!(ids.insert(cmd.id()));
        assert!(!cmd.label().is_empty());
        assert!(cmd.menu() < MENUS.len());
        for chord in cmd.keys() {
            assert!(keys.insert(chord), "duplicate {chord} in {cmd:?}")
        }
    }
    assert_eq!(
        TOOLBAR.map(Cmd::label),
        ["添加", "解压到", "测试", "查看", "删除", "查找", "信息"]
    );
}

#[test]
fn every_command_activates_from_both_menus_and_both_input_routes() {
    use Cmd::*;
    let root = sandbox();
    let dir = root.path();
    fs::write(dir.join("受损.rar"), b"Rar!\x1a\x07\x01\0").unwrap();
    for terminal in [false, true] {
        for mouse in [false, true] {
            for &cmd in COMMANDS {
                let mut ui = if matches!(
                    cmd,
                    Delete
                        | Extract
                        | Test
                        | Info
                        | Locate
                        | Unfilter
                        | Preview
                        | Append
                        | CopyFiles
                        | PasteFiles
                ) {
                    x64(dir, terminal)
                } else {
                    run(dir, terminal)
                };
                if !terminal && cmd == Mouse || terminal && cmd == DetachTab {
                    assert!(!ui.commands(Menu::Main(cmd.menu())).contains(&cmd));
                    continue;
                }
                if matches!(cmd, Locate | Unfilter) {
                    let loc = Location {
                        place: ui.browser.place().clone(),
                        filter: Some(taba_core::Filter {
                            query: "说明".into(),
                            recursive: true,
                        }),
                    };
                    ui.navigate(loc, Travel::Visit, None);
                    settle(&mut ui);
                }
                if matches!(cmd, Back | Next | History) {
                    ui.navigate(Place::disk(dir.join("素材")).into(), Travel::Visit, None);
                    settle(&mut ui);
                    if cmd == Next {
                        ui.execute(Back);
                        settle(&mut ui)
                    }
                }
                if matches!(cmd, Clear | Delete) {
                    ui.browser.toggle(1)
                }
                if cmd == Range {
                    ui.browser.anchor();
                    ui.browser.cursor(2, false)
                }
                if cmd == Preview {
                    focus(&mut ui, "Drivers/x64/说明.txt")
                }
                if cmd == Reset {
                    ui.prefs.widths = [7; 6]
                }
                if cmd == Up {
                    // The parent of the test directory is the project's isolated qa directory.
                    ui.navigate(Place::disk(dir.join("输出")).into(), Travel::Visit, None);
                    settle(&mut ui);
                }
                if cmd == Open {
                    ui.prefs.last = ui.last_open.clone();
                }
                if matches!(cmd, CopyFiles | PasteFiles) {
                    focus(&mut ui, "Drivers/x64/说明.txt");
                    if cmd == PasteFiles {
                        ui.execute(Cmd::CopyFiles);
                        settle(&mut ui);
                        assert!(ui.has_session_files());
                        ui.navigate(Place::disk(dir.join("输出")).into(), Travel::Visit, None);
                        settle(&mut ui);
                    }
                }
                if cmd == OpenWith {
                    focus(&mut ui, "说明.txt");
                }
                if cmd == OpenArchive {
                    focus(&mut ui, "打印机驱动.zip");
                }
                if cmd == Salvage {
                    focus(&mut ui, "受损.rar");
                    assert!(ui.reason(Salvage).is_none());
                }
                if cmd == Repair {
                    focus(&mut ui, "受损.rar");
                    assert!(ui.reason(Repair).is_some());
                    ui.reset_rar();
                    ui.rar_probe = Some(serde_json::json!({"repair":true}));
                }
                if matches!(
                    cmd,
                    CloseTab
                        | PrevTab
                        | NextTab
                        | TabLeft
                        | TabRight
                        | DetachTab
                        | ReopenTab
                        | CopyToTab
                        | MoveToTab
                ) {
                    ui.execute(DuplicateTab);
                    if cmd == ReopenTab {
                        ui.execute(CloseTab);
                    } else if matches!(cmd, CopyToTab | MoveToTab) {
                        ui.navigate(Place::disk(dir.join("输出")).into(), Travel::Visit, None);
                        settle(&mut ui);
                        ui.execute(PrevTab);
                    }
                }
                if matches!(cmd, Rename | CutFiles | CopyToTab | MoveToTab) {
                    focus(&mut ui, "说明.txt");
                }
                if matches!(cmd, Favorite | Favorites | SaveSession | RestoreSession) {
                    ui.prefs.navigation = Preferences::read(&Preferences::write_path())
                        .unwrap()
                        .0
                        .navigation;
                    if cmd == Favorites && ui.reason(Favorites).is_some() {
                        ui.execute(Favorite);
                        settle(&mut ui);
                    }
                    if cmd == RestoreSession {
                        ui.execute(SaveSession);
                        settle(&mut ui);
                    }
                }
                let old_id = ui.tab_id();
                let before = ui.tab_index();
                #[cfg(not(feature = "integration"))]
                if cmd == Integration {
                    assert!(ui.commands(Menu::Main(cmd.menu())).contains(&cmd));
                    assert_eq!(
                        ui.reason(cmd).as_deref(),
                        Some(ui.language().text("integration.full"))
                    );
                    ui.execute(cmd);
                    assert!(ui.dialogs.is_empty());
                    continue;
                }
                menu(&mut ui, cmd, mouse);
                match cmd {
                    Integration => assert_eq!(ui.dialogs[0].title, "系统集成"),
                    NewTab | DuplicateTab | ReopenTab | RestoreSession => {
                        settle(&mut ui);
                        assert_eq!(ui.tab_count(), 2);
                        assert_ne!(ui.tab_id(), old_id);
                        assert_eq!(ui.current_dir(), std::path::absolute(dir).unwrap());
                    }
                    CloseTab => {
                        assert_eq!(ui.tab_count(), 1);
                        assert_ne!(ui.tab_id(), old_id);
                        assert!(ui.reason(ReopenTab).is_none());
                    }
                    PrevTab | NextTab => assert_ne!(ui.tab_id(), old_id),
                    TabLeft | TabRight => {
                        assert_eq!(ui.tab_id(), old_id);
                        assert_ne!(ui.tab_index(), before);
                    }
                    DetachTab => {
                        let window = ui.take_detached().unwrap();
                        assert_eq!(window.browser.address(), ui.browser.address());
                        ui.finish_detach(true);
                        assert_eq!(ui.tab_count(), 1);
                    }
                    Tree => assert_eq!(ui.focus, Focus::Tree),
                    Favorite | SaveSession => {
                        settle(&mut ui);
                        assert!(ui.dialogs.is_empty());
                        let saved = Preferences::read(&Preferences::write_path()).unwrap().0;
                        assert_eq!(saved.navigation, ui.prefs.navigation);
                    }
                    Favorites => assert!(matches!(
                        ui.dialogs.last().map(|d| &d.sheet),
                        Some(Sheet::History)
                    )),
                    Rename => fields(&ui, &["name"]),
                    CopyToTab | MoveToTab => fields(&ui, &["member"]),
                    CutFiles => {
                        settle(&mut ui);
                        assert!(
                            ui.manages_command(PasteFiles),
                            "terminal={terminal} mouse={mouse} {} dialogs={} menu={:?}, history={:?}",
                            ui.message,
                            ui.dialogs.len(),
                            ui.menu,
                            ui.history
                                .iter()
                                .flatten()
                                .map(|line| line.render(ui.language()))
                                .collect::<Vec<_>>()
                        );
                        assert!(ui.take_file_request().is_none());
                    }
                    CopyFiles => {
                        settle(&mut ui);
                        assert!(ui.has_session_files());
                    }
                    PasteFiles => {
                        fields(&ui, &["path", "browse", "scope", "conflict", "smart"]);
                        let task = ui.review().unwrap();
                        assert!(
                            matches!(task,Review::Extract{request,..} if request.selection.entries==["说明.txt"]&&request.dest==std::path::absolute(dir.join("输出")).unwrap())
                        )
                    }
                    OpenWith => fields(&ui, &["program"]),
                    Edits => {
                        settle(&mut ui);
                        assert!(matches!(
                            ui.dialogs.last().map(|d| &d.sheet),
                            Some(Sheet::Document(DocumentDialog::Table(_)) | Sheet::Message)
                        ));
                    }
                    Append => fields(
                        &ui,
                        if terminal {
                            &["path", "browse", "mode", "include", "exclude"]
                        } else {
                            &["path", "browse", "file", "mode", "include", "exclude"]
                        },
                    ),
                    Repair | Salvage => fields(&ui, &["output"]),
                    Open => fields(
                        &ui,
                        if terminal {
                            &["path", "browse"]
                        } else {
                            &["path", "browse", "file"]
                        },
                    ),
                    Enter | OpenArchive | Up | Refresh | Back | Next | Unfilter | Locate => {
                        assert!(ui.is_loading(), "{cmd:?}");
                        settle(&mut ui);
                        assert!(ui.dialogs.is_empty());
                    }
                    Address => assert_eq!(ui.focus, Focus::Address),
                    History => assert!(matches!(
                        ui.dialogs.last().map(|d| &d.sheet),
                        Some(Sheet::History)
                    )),
                    Exit => assert!(ui.exit),
                    Add => {
                        fields(
                            &ui,
                            &[
                                "name",
                                "path",
                                "browse",
                                "format",
                                "level",
                                "method",
                                "advanced",
                                "preset",
                                "set_password",
                                #[cfg(any(windows, target_os = "linux"))]
                                "background",
                                "delete_sources",
                                "import_preset",
                                "export_preset",
                                "dict",
                                "split",
                                "volume",
                                "unit",
                                "solid",
                                "recovery",
                                "cache",
                                "algorithm",
                                "threads",
                                "rev",
                                "include",
                                "exclude",
                                "test_after",
                                "sfx",
                            ],
                        );
                        if mouse {
                            click(&mut ui, Target::Field(6))
                        } else {
                            keys(&mut ui, "tab tab tab tab tab enter")
                        }
                        fields(
                            &ui,
                            &[
                                "dict",
                                "split",
                                "volume",
                                "unit",
                                "pass",
                                "again",
                                "show",
                                "headers",
                                "solid",
                                "recovery",
                                "cache",
                                "cache_browse",
                                "encrypted",
                                "algorithm",
                                "threads",
                                "rev",
                                "include",
                                "exclude",
                                "test_after",
                                "sfx",
                            ],
                        )
                    }
                    Extract => fields(
                        &ui,
                        &[
                            "path",
                            "browse",
                            "scope",
                            "conflict",
                            #[cfg(any(windows, target_os = "linux"))]
                            "background",
                            "smart",
                        ],
                    ),
                    Test | Preview => {
                        #[cfg(any(windows, target_os = "linux"))]
                        if cmd == Test {
                            fields(&ui, &["background"]);
                            if mouse {
                                click(&mut ui, Target::Button(Button::Ok));
                            } else {
                                keys(&mut ui, "enter")
                            }
                        }
                        assert!(ui.busy());
                        settle(&mut ui);
                        let title = &ui.dialogs.last().unwrap().title;
                        assert!(
                            title.contains("测试 · 完成") || title.contains("纯文本"),
                            "{title}"
                        )
                    }
                    Find | Filter => fields(&ui, &["query"]),
                    Delete => {
                        assert!(ui.busy());
                        settle(&mut ui);
                        assert!(matches!(&ui.dialogs[0].sheet, Sheet::Delete { .. }));
                    }
                    Info => assert_eq!(ui.dialogs[0].title, "压缩包信息"),
                    Actions => assert_eq!(ui.menu, Some(Menu::Context)),
                    Tasks => assert_eq!(ui.dialogs[0].title, "任务列表"),
                    Select => assert_eq!(ui.browser.pos.marked.len(), 1),
                    All | Invert => assert_eq!(ui.browser.pos.marked.len(), ui.browser.count()),
                    Clear => assert!(ui.browser.pos.marked.is_empty()),
                    Anchor => assert!(ui.browser.pos.anchor.is_some()),
                    Range => assert_eq!(ui.browser.pos.marked.len(), 2),
                    Settings => fields(
                        &ui,
                        &[
                            "format",
                            "level",
                            "conflict",
                            "preset",
                            "preset_name",
                            "delete_preset",
                            "default_preset",
                            "recovery",
                            "cache",
                            "rar",
                            "solid",
                            "theme",
                            "language",
                            "remember_directory",
                            "start_tree",
                            "viewer_wrap",
                            "external_editor",
                            "task_order",
                            "reduce_motion",
                            "show_toolbar",
                            "status_counts",
                            "status_size",
                            "status_position",
                            "settings_query",
                            "settings_file",
                            "binding_cmd",
                            "binding_key",
                            "binding_op",
                            "settings_action",
                        ],
                    ),
                    Layout => fields(
                        &ui,
                        &[
                            "sort", "reverse", "column", "width", "offset", "visible", "visible",
                            "visible", "visible", "visible",
                        ],
                    ),
                    Reset => {
                        settle(&mut ui);
                        assert_eq!(ui.prefs.widths, Preferences::default().widths);
                    }
                    Mouse => assert!(!ui.mouse),
                    CycleTheme => assert_eq!(ui.theme(), ThemeChoice::Light),
                    CycleLanguage => assert_eq!(ui.language(), Language::English),
                    Help | About => assert!(ui.dialogs[0].lines.iter().any(|v| v.contains("Taba"))),
                }
            }
        }
    }
}

#[test]
fn identical_requests_and_disk_output_in_all_layouts() {
    let root = sandbox();
    let dir = root.path();
    let mut baseline = None;
    for terminal in [false, true] {
        for mouse in [false, true] {
            let mut ui = x64(dir, terminal);
            if mouse {
                click(&mut ui, Target::Mark(1));
                click(&mut ui, Target::Mark(2));
                click(&mut ui, Target::Command(Cmd::Extract));
            } else {
                keys(&mut ui, "space down space alt-e")
            }
            let extract = ui.review().unwrap();
            let Review::Extract { request, .. } = &extract else {
                panic!()
            };
            assert_eq!(request.selection.base, "Drivers/x64");
            assert_eq!(request.selection.entries, ["打印机.cat", "打印机.inf"]);
            assert_eq!(request.conflict, Conflict::Ask);
            let dest = std::path::absolute(dir.join(format!("out-{terminal}-{mouse}"))).unwrap();
            ui.editor().unwrap().insert(&dest.to_string_lossy());
            ui.changed();
            if mouse {
                click(&mut ui, Target::Button(Button::Ok))
            } else {
                ui.key("enter", false)
            }
            settle(&mut ui);
            let names = fs::read_dir(&dest)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect::<Vec<_>>();
            assert_eq!(names.len(), 2);
            assert_eq!(fs::read(dest.join("打印机.inf")).unwrap(), DRIVER_INF);
            assert_eq!(fs::read(dest.join("打印机.cat")).unwrap(), DRIVER_CAT);
            ui.close_dialog();
            menu(&mut ui, Cmd::Delete, mouse);
            settle(&mut ui);
            let delete = ui.review().unwrap();
            assert!(matches!(&delete,Review::Delete{request,..} if request.indices==[0,1]));
            ui.close_dialog();
            let mut ui = run(dir, terminal);
            for name in ["素材", "说明.txt"] {
                focus(&mut ui, name);
                if mouse {
                    let pos = ui.browser.pos.cursor;
                    click(&mut ui, Target::Mark(pos))
                } else {
                    ui.key("space", false)
                }
            }
            menu(&mut ui, Cmd::Add, mouse);
            assert!(
                matches!(ui.dialogs.last().map(|d| &d.sheet), Some(Sheet::Add { .. })),
                "Add failed, terminal={terminal}, mouse={mouse}, message={}",
                ui.message
            );
            if mouse {
                click(&mut ui, Target::Field(3));
                click(&mut ui, Target::Option(1));
                click(&mut ui, Target::Field(6));
                click(&mut ui, Target::Field(0));
                click(&mut ui, Target::Option(2));
            } else {
                keys(&mut ui, "tab tab tab right tab tab enter right right")
            }
            assert!(
                matches!(ui.dialogs.last().map(|d| &d.sheet), Some(Sheet::Advanced)),
                "Advanced not reached, terminal={terminal}, mouse={mouse}"
            );
            use std::hash::{BuildHasher, RandomState};
            let password = Secret::new(format!("{:016x}", RandomState::new().hash_one(512)));
            ui.dialogs
                .last_mut()
                .unwrap()
                .set("pass", password.to_string());
            ui.dialogs
                .last_mut()
                .unwrap()
                .set("again", password.to_string());
            let screen = frame(&mut ui);
            assert!(
                !screen
                    .tiles
                    .iter()
                    .any(|t| t.text.contains(password.as_str()))
            );
            ui.press(Button::Ok);
            assert!(
                matches!(ui.dialogs.last().map(|d| &d.sheet), Some(Sheet::Add { .. })),
                "Advanced rejected, terminal={terminal}, mouse={mouse}, message={}",
                ui.message
            );
            let create = ui.review().unwrap();
            let encoded = serde_json::to_string(&create).unwrap();
            assert!(!encoded.contains(password.as_str()));
            assert!(matches!(
                &create,
                Review::Add {
                    dictionary: Some(1048576),
                    format: Format::Seven,
                    encrypted: true,
                    ..
                }
            ));
            let reviews = [extract, delete, create];
            if let Some(ref expected) = baseline {
                assert_eq!(&reviews, expected)
            } else {
                baseline = Some(reviews)
            }
        }
    }
}
const DRIVER_INF: &[u8] = b"Taba demo, inert x64 text\r\n";
const DRIVER_CAT: &[u8] = b"CAT x64: not a signed catalog.\n";

#[test]
fn pinned_range_sort_history_and_hidden_selection() {
    let root = sandbox();
    for terminal in [false, true] {
        let mut v = x64(root.path(), terminal);
        click(&mut v, Target::Row(1));
        menu(&mut v, Cmd::Anchor, true);
        click(&mut v, Target::Row(2));
        menu(&mut v, Cmd::Range, true);
        let ids = v.browser.pos.marked.clone();
        assert_eq!(ids.len(), 2);
        click(&mut v, Target::Header(0));
        settle(&mut v);
        v.execute(Cmd::Refresh);
        settle(&mut v);
        assert_eq!(v.browser.pos.marked, ids);
        let origin = v.browser.view.location.clone();
        let current = v.browser.row().unwrap().id.clone();
        v.execute(Cmd::Filter);
        v.editor().unwrap().insert("说明");
        keys(&mut v, "enter");
        settle(&mut v);
        assert!(v.browser.pos.marked.is_empty());
        v.execute(Cmd::All);
        assert_eq!(v.browser.pos.marked.len(), 1);
        v.execute(Cmd::Extract);
        let Review::Extract { request, .. } = v.review().unwrap() else {
            panic!()
        };
        assert_eq!(request.selection.entries, ["说明.txt"]);
        if let Sheet::Extract { scopes, .. } = &v.dialogs[0].sheet {
            assert!(scopes.iter().all(|s| s.scope != Scope::Archive));
        }
        keys(&mut v, "escape escape");
        settle(&mut v);
        assert_eq!(v.browser.view.location, origin);
        assert_eq!(v.browser.pos.marked, ids);
        assert_eq!(v.browser.row().unwrap().id, current);
        v.execute(Cmd::Up);
        settle(&mut v);
        v.execute(Cmd::Back);
        settle(&mut v);
        assert_eq!(v.browser.pos.marked, ids);
        v.execute(Cmd::Clear);
        v.execute(Cmd::Extract);
        let Review::Extract { request, .. } = v.review().unwrap() else {
            panic!()
        };
        assert!(request.selection.entries.is_empty() && !request.selection.base.is_empty());
        click(&mut v, Target::OnlyCurrent);
        let Review::Extract { request, .. } = v.review().unwrap() else {
            panic!()
        };
        assert_eq!(request.selection.entries, [leaf(&current)]);
    }
}
#[test]
fn modal_refresh_does_not_lose_click_or_allow_click_through() {
    let temp = sandbox();
    for terminal in [false, true] {
        let mut v = run(temp.path(), terminal);
        v.execute(Cmd::Refresh);
        v.tell("完成", vec!["summary".into()]);
        let s = frame(&mut v);
        let (x, y) = point(&s, &Target::Button(Button::Ok));
        v.pointer(&s, x, y, Pointer::Left, Mods::default());
        let started = Instant::now();
        while v.is_loading() {
            v.dirty = false;
            let redraw = v.poll();
            if !v.is_loading() {
                assert!(redraw, "finished listing under modal must redraw");
            }
            assert!(started.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(1));
        }
        let s = frame(&mut v);
        v.pointer(&s, x, y, Pointer::Up, Mods::default());
        assert!(v.dialogs.is_empty());
        v.pointer(&s, x, y, Pointer::Up, Mods::default());
        assert!(v.dialogs.is_empty() && v.browser.pos.marked.is_empty());

        let s = frame(&mut v);
        let (x, y) = point(&s, &Target::Command(Cmd::Add));
        v.pointer(&s, x, y, Pointer::Left, Mods::default());
        let (tx, ty) = point(&s, &Target::Command(Cmd::Find));
        v.pointer(&s, tx, ty, Pointer::Up, Mods::default());
        assert!(v.dialogs.is_empty());
        v.pointer(&s, x, y, Pointer::Left, Mods::default());
        v.invalidate_input();
        v.pointer(&s, x, y, Pointer::Up, Mods::default());
        assert!(v.dialogs.is_empty());
        v.execute(Cmd::Add);
        v.editor().unwrap().insert("kept.zip");
        click(&mut v, Target::Field(3));
        keys(&mut v, "down escape");
        assert_eq!(v.dialogs[0].index("format"), 0);
        click(&mut v, Target::Field(6));
        keys(&mut v, "escape");
        assert_eq!(v.dialogs[0].get("name"), "kept.zip");
        assert_eq!(v.dialogs.len(), 1);
        keys(&mut v, "escape");
        assert!(v.dialogs.is_empty());
    }
}
#[test]
fn closing_picker_cancels_only_child_and_stale_results_are_ignored() {
    let dir = sandbox();
    let mut v = run(dir.path(), true);
    v.execute(Cmd::Add);
    v.editor().unwrap().insert("draft.zip");
    click(&mut v, Target::Field(2));
    v.key("escape", false);
    settle(&mut v);
    assert_eq!(v.dialogs.len(), 1);
    assert_eq!(v.dialogs[0].get("name"), "draft.zip");
    click(&mut v, Target::Field(2));
    settle(&mut v);
    click(&mut v, Target::Button(Button::New));
    v.editor().unwrap().insert("新位置");
    v.key("enter", false);
    settle(&mut v);
    assert!(dir.path().join("新位置").is_dir());
    click(&mut v, Target::Button(Button::Ok));
    assert!(v.dialogs[0].get("path").ends_with("新位置"));
    v.key("escape", false);
    let src = dir.path().join("打印机驱动.zip");
    v.navigate(Place::disk(&src).into(), Travel::Visit, None);
    settle(&mut v);
    let query = Location {
        place: v.browser.place().clone(),
        filter: Some(Filter {
            query: "打印机".into(),
            recursive: true,
        }),
    };
    v.navigate(query, Travel::Visit, None);
    let next = normal(&dir.path().join("输出")).unwrap();
    v.navigate(Place::disk(&next).into(), Travel::Visit, None);
    settle(&mut v);
    for t in v.readers.drain() {
        let _ = t.join();
    }
    v.poll();
    assert_eq!(v.browser.place().source, next);
    assert!(v.browser.view.location.filter.is_none());
}
#[test]
fn grapheme_edits_and_password_protection() {
    let mut ed = Editor::new("e\u{301}打印👩‍💻", false);
    ed.key("end");
    ed.key("backspace");
    assert_eq!(&*ed.text, "e\u{301}打印");
    ed.key("home");
    ed.key("shift-right");
    assert_eq!(ed.copy().as_deref(), Some("e\u{301}"));
    ed.key("delete");
    assert_eq!(&*ed.text, "打印");
    ed.insert("\x1b[2Jm\nq");
    assert!(!ed.text.chars().any(char::is_control));
    let mut secret = Editor::new("e\u{301}👩‍💻", true);
    secret.select();
    assert!(secret.copy().is_none());
    assert_eq!(secret.display(false), "••");
    assert_eq!(secret.cell_at(secret.caret, false), 2);
}

#[test]
fn disk_commands_obey_marks_not_a_moved_cursor() {
    let root = sandbox();
    for terminal in [true, false] {
        let mut ui = run(root.path(), terminal);
        focus(&mut ui, "打印机驱动.zip");
        ui.key("space", false);
        focus(&mut ui, "说明.txt");
        ui.execute(Cmd::Extract);
        settle(&mut ui);
        assert!(
            matches!(&ui.dialogs.last().unwrap().sheet,Sheet::Extract{arc,..} if arc.path.ends_with("打印机驱动.zip"))
        );
        ui.close_dialog();
        ui.key("space", false);
        for cmd in [Cmd::Extract, Cmd::Test, Cmd::Info] {
            assert!(ui.reason(cmd).is_some())
        }
        assert_eq!(ui.reason(Cmd::Add), None);
        ui.execute(Cmd::Add);
        ui.dialogs.last_mut().unwrap().set("name", "打印机驱动.zip");
        ui.dialogs.last_mut().unwrap().focus_button(Button::Ok);
        ui.press(Button::Ok);
        assert!(ui.busy());
        settle(&mut ui);
        let d = ui.dialogs.last().unwrap();
        assert!(d.error.contains("修改文件名"));
        assert_eq!(d.focus, 0);
    }
}

#[test]
fn header_skips_hidden_columns_keeps_focus_and_name_visible() {
    let root = sandbox();
    for terminal in [true, false] {
        let mut ui = x64(root.path(), terminal);
        ui.prefs.widths = [128; 6];
        ui.prefs.visible[1] = false;
        keys(&mut ui, "tab tab tab tab");
        for i in [0, 2, 3, 4, 5, 0] {
            let s = frame(&mut ui);
            assert_eq!(ui.active, i);
            point(&s, &Target::Header(i));
            point(&s, &Target::Header(0));
            ui.key("right", false);
        }
    }
}

#[test]
fn matrix_covers_every_command_once() {
    let matrix = include_str!("../../../docs/parity.md");
    let rows = matrix
        .lines()
        .filter(|l| l.starts_with("| `"))
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), COMMANDS.len());
    for (&cmd, row) in COMMANDS.iter().zip(rows) {
        let fields = row
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect::<Vec<_>>();
        assert_eq!(fields.len(), 9, "{cmd:?}");
        assert_eq!(fields[0], format!("`{}`", cmd.id()));
        assert_eq!(
            fields[1],
            format!(
                "{}（{}）",
                cmd.label(),
                Language::Chinese.text(MENUS[cmd.menu()])
            )
        );
        assert!(fields[2..].iter().all(|s| !s.is_empty()));
        assert_eq!(fields[2] == "不适用", cmd == Cmd::Mouse);
        assert_eq!(fields[3] == "不适用", cmd == Cmd::Mouse);
        assert!(fields[4..6].iter().all(|s| *s != "不适用"));
        assert!(fields[7].starts_with("C /"));
    }
}

#[test]
fn zip_advanced_disabled_fields_keep_separate_rows() {
    let temp = sandbox();
    for terminal in [false, true] {
        let mut ui = run(temp.path(), terminal);
        ui.execute(Cmd::Add);
        click(&mut ui, Target::Field(6));
        let sc = frame(&mut ui);
        let mut rows = HashSet::new();
        for i in 0..8 {
            let (_, y) = point(&sc, &Target::Field(i));
            assert!(rows.insert(y), "field {i} overlaps another field");
        }
        let pass = ui.dialogs.last().unwrap().focus;
        assert_eq!(pass, 4);
        click(&mut ui, Target::Field(0));
        let d = ui.dialogs.last().unwrap();
        assert_eq!(d.focus, pass);
        assert!(d.error.contains("LZMA2"));
        assert!(d.options.is_none());
    }
}

#[test]
fn disk_extract_keeps_its_archive_root_after_browsing_elsewhere() {
    let temp = sandbox();
    let a = Arc::new(
        list(
            &temp.path().join("打印机驱动.zip"),
            None,
            &Control::default(),
        )
        .unwrap(),
    );
    for terminal in [false, true] {
        let mut ui = x64(temp.path(), terminal);
        ui.browser.toggle(1);
        // A disk job returning after the user has changed the foreground view.
        ui.archive_action(a.clone(), Cmd::Extract);
        let Sheet::Extract { scopes, .. } = &ui.dialogs.last().unwrap().sheet else {
            panic!()
        };
        assert_eq!(scopes.len(), 1);
        assert_eq!(scopes[0].scope, Scope::Archive);
        assert_eq!(*scopes[0].selection, Selection::all());
    }
}

#[test]
fn selected_folder_size_is_deferred_and_versioned() {
    let tmp = sandbox();
    let dir = tmp.path();
    fs::create_dir(dir.join("素材/内层")).unwrap();
    fs::write(dir.join("素材/内层/说明.txt"), b"nested").unwrap();
    for terminal in [true, false] {
        let mut ui = run(dir, terminal);
        focus(&mut ui, "素材");
        ui.execute(Cmd::Select);
        ui.poll();
        assert_eq!(ui.selected_size_label(), "计算中");
        ui.prefs.language = Language::English;
        assert_eq!(ui.selected_size_label(), "Calculating");
        ui.prefs.language = Language::Chinese;
        let start = Instant::now();
        while ui.selected_size_label() == "计算中" {
            thread::sleep(Duration::from_millis(4));
            assert!(start.elapsed() < Duration::from_secs(5));
            ui.poll();
        }
        assert_eq!(ui.selected_size_label(), size(6));
        focus(&mut ui, "说明.txt");
        ui.execute(Cmd::Select);
        ui.poll();
        assert_eq!(ui.selected_size_label(), "计算中");
        thread::sleep(Duration::from_millis(200));
        ui.poll();
        ui.execute(Cmd::Clear);
        ui.execute(Cmd::Select);
        ui.poll();
        assert_eq!(ui.selected_size_label(), size(4));
        // A stopped calculation cannot overwrite the new plain-file selection.
        thread::sleep(Duration::from_millis(10));
        ui.poll();
        assert_eq!(ui.selected_size_label(), size(4));
        let ui = x64(dir, terminal);
        let cat = &ui.browser.view.catalog;
        let selected = HashSet::from([
            "Drivers/x64".into(),
            "Drivers/x64/打印机.inf".into(),
            "Drivers/空目录".into(),
        ]);
        assert_eq!(
            cat.selected_size(&selected, &Control::default()).unwrap(),
            Some(107)
        );
        let c = Control::default();
        c.cancel();
        assert_eq!(
            cat.selected_size(&selected, &c).unwrap_err().code,
            Code::Cancelled
        );
    }
}

#[test]
fn terminal_mouse_text_controls_keep_focus_and_never_copy_passwords() {
    let tmp = sandbox();
    let mut ui = run(tmp.path(), true);
    ui.execute(Cmd::Address);
    ui.editor().unwrap().insert("测试 m q 说明");
    click(&mut ui, Target::EditSelectAll);
    click(&mut ui, Target::EditCopy);
    click(&mut ui, Target::ClearAddress);
    click(&mut ui, Target::EditPaste);
    assert_eq!(ui.address.text.as_str(), "测试 m q 说明");
    assert_eq!(ui.focus, Focus::Address);
    click(&mut ui, Target::Restore);
    ui.execute(Cmd::Find);
    click(&mut ui, Target::EditPaste);
    assert_eq!(ui.dialogs.last().unwrap().get("query"), "测试 m q 说明");
    click(&mut ui, Target::Button(Button::Close));
    ui.execute(Cmd::Add);
    click(&mut ui, Target::Field(6));
    let ed = ui.editor().unwrap();
    assert!(ed.secret);
    ed.insert(&format!("{:?}", Instant::now()));
    ed.select();
    assert!(
        !frame(&mut ui)
            .tiles
            .iter()
            .any(|t| t.target == Target::EditCopy)
    );
    assert!(ui.editor().unwrap().copy().is_none());
    assert_eq!(ui.clipboard.as_deref(), Some("测试 m q 说明"));
}
#[test]
fn basic_context_targets_a_single_item_but_toolbar_keeps_no_mark_default() {
    let root = sandbox();
    for terminal in [false, true] {
        let mut ui = x64(root.path(), terminal);
        ui.execute(Cmd::Extract);
        assert!(
            matches!(ui.review().unwrap(),Review::Extract{request,..} if request.selection.entries.is_empty())
        );
        ui.close_dialog();
        focus(&mut ui, "Drivers/x64/打印机.cat");
        keys(&mut ui, "shift-f10 down enter");
        wait_for_preflight(&mut ui);
        assert!(
            matches!(ui.review().unwrap(),Review::Extract{request,..} if request.selection.entries==["打印机.cat"])
        );
        ui.close_dialog();
        ui.execute(Cmd::Clear);
        ui.browser.cursor(0, false);
        ui.execute(Cmd::Actions);
        assert_eq!(ui.menu, Some(Menu::Blank));
        assert!(!ui.commands(Menu::Blank).contains(&Cmd::Delete));
    }
}
#[test]
fn the_context_menu_states_its_scope_and_one_shortcut() {
    let root = sandbox();
    for terminal in [false, true] {
        let mut ui = x64(root.path(), terminal);
        ui.browser.toggle(1);
        ui.browser.toggle(2);
        ui.execute(Cmd::Actions);
        assert_eq!(ui.menu, Some(Menu::Context));
        assert_eq!(ui.context_scope().as_deref(), Some("已选 2 项"));
        let commands = ui.commands(Menu::Context);
        assert!(commands.contains(&Cmd::Extract));
        assert!(!commands.contains(&Cmd::Repair));
        assert!(commands.iter().all(|&cmd| ui.reason(cmd).is_none()));
        assert_eq!(ui.menu_label(Menu::Context, Cmd::Extract), "解压到（2 项）");
        assert_eq!(ui.menu_label(Menu::Context, Cmd::Delete), "删除（2 项）");
        assert_eq!(ui.menu_label(Menu::Context, Cmd::Test), "测试整个压缩包");
        // The main menu keeps its plain labels.
        assert_eq!(ui.menu_label(Menu::Main(1), Cmd::Extract), "解压到");
        // One chord is shown. The aliases stay bound.
        assert_eq!(Cmd::Extract.displayed_keys(terminal), "F6");
        assert!(Cmd::Extract.keys().contains(&"alt-e"));
        let scene = frame(&mut ui);
        let item = scene
            .tiles
            .iter()
            .find(|t| t.target == Target::MenuItem(1))
            .expect("the extract entry");
        assert!(item.text.contains("解压到（2 项）"), "{}", item.text);
        assert!(item.text.contains("F6"), "{}", item.text);
        assert!(!item.text.contains("Alt+E"), "{}", item.text);
        let status = scene
            .tiles
            .iter()
            .find(|t| t.text.contains("关闭菜单"))
            .expect("the popup footer");
        assert!(status.text.contains("已选 2 项"), "{}", status.text);
        ui.prefs.language = Language::English;
        assert_eq!(
            ui.menu_label(Menu::Context, Cmd::Test),
            "Test entire archive"
        );
        assert_eq!(ui.menu_label(Menu::Main(1), Cmd::Test), "Test");
    }
}
#[test]
fn context_menu_hides_commands_that_cannot_run_for_its_target() {
    let root = sandbox();
    for terminal in [false, true] {
        let mut ui = run(root.path(), terminal);
        focus(&mut ui, "说明.txt");
        ui.execute(Cmd::Actions);
        let commands = ui.commands(Menu::Context);
        assert!(commands.contains(&Cmd::Preview));
        assert!(!commands.contains(&Cmd::Extract));
        assert!(!commands.contains(&Cmd::Test));
        assert!(!commands.contains(&Cmd::Repair));
        assert!(commands.iter().all(|&cmd| ui.reason(cmd).is_none()));
    }
}
#[test]
fn archive_write_actions_follow_the_listing_snapshot_and_refresh() {
    let root = sandbox();
    let source = root.path().join("打印机驱动.zip");
    for terminal in [true, false] {
        let mut ui = run(&source, terminal);
        ui.enable_file_transfers();
        ui.execute(Cmd::All);
        assert!(ui.reason(Cmd::Append).is_none());
        let alias = root.path().join("alias.zip");
        fs::hard_link(&source, &alias).unwrap();
        // No new filesystem calls merely to expand a menu.
        assert!(ui.reason(Cmd::Append).is_none());
        ui.execute(Cmd::Refresh);
        settle(&mut ui);
        ui.execute(Cmd::All);
        assert_eq!(
            ui.browser.view.catalog.update_block,
            Some("update.permissions")
        );
        for cmd in [Cmd::Append, Cmd::Delete, Cmd::PasteFiles] {
            assert!(ui.reason(cmd).is_some(), "{cmd:?}");
            assert!(!ui.commands(Menu::Context).contains(&cmd));
        }
        assert!(!ui.can_receive_files(DropZone::Append));
        assert!(ui.commands(Menu::Context).contains(&Cmd::Extract));
        fs::remove_file(&alias).unwrap();
        ui.execute(Cmd::Refresh);
        settle(&mut ui);
        assert!(ui.can_receive_files(DropZone::Append));
        assert!(ui.commands(Menu::Context).contains(&Cmd::Append));
    }
}

#[test]
fn an_unmarked_context_menu_names_the_row_under_the_cursor() {
    let root = sandbox();
    for terminal in [false, true] {
        let mut ui = x64(root.path(), terminal);
        ui.browser.cursor(1, false);
        let name = ui.browser.row().unwrap().id.clone();
        ui.execute(Cmd::Actions);
        assert_eq!(ui.menu, Some(Menu::Context));
        assert_eq!(ui.context_scope().as_deref(), Some(name.as_str()));
        assert_eq!(ui.menu_label(Menu::Context, Cmd::Extract), "解压到（1 项）");
    }
}
#[test]
fn terminal_f10_never_leaves_an_open_menu_or_form() {
    let root = sandbox();
    let mut ui = run(root.path(), true);
    ui.browser.cursor(1, false);
    ui.execute(Cmd::Actions);
    assert!(ui.menu.is_some());
    keys(&mut ui, "f10");
    assert!(!ui.exit, "F10 closed the app with an open menu");
    assert!(ui.menu.is_some(), "F10 closed the menu instead of the app");
    keys(&mut ui, "escape");
    ui.execute(Cmd::Add);
    assert!(!ui.dialogs.is_empty());
    keys(&mut ui, "f10");
    assert!(!ui.exit, "F10 closed the app with an open form");
    ui.close_dialog();
    keys(&mut ui, "f10");
    assert!(ui.exit);
}
#[test]
fn a_chord_the_carrier_cannot_honor_stays_silent() {
    let root = sandbox();
    let mut ui = run(root.path(), false);
    keys(&mut ui, "ctrl-g");
    assert!(ui.menu.is_none());
    assert!(ui.message.is_empty(), "{}", ui.message);
    let mut ui = run(root.path(), true);
    keys(&mut ui, "ctrl-g");
    assert!(!ui.message.is_empty());
}
#[test]
fn the_context_menu_closes_with_the_window() {
    let root = sandbox();
    let mut ui = x64(root.path(), false);
    ui.execute(Cmd::Actions);
    assert!(ui.menu.is_some());
    ui.focus_lost();
    assert!(ui.menu.is_none());
}
#[test]
fn submitted_paths_are_bound_to_the_open_form() {
    let tmp = sandbox();
    for terminal in [false, true] {
        let mut ui = x64(tmp.path(), terminal);
        ui.execute(Cmd::Extract);
        ui.dialogs.last_mut().unwrap().set("path", "相对输出");
        let before = ui.review().unwrap();
        ui.navigate(
            Place::disk(tmp.path().join("素材")).into(),
            Travel::Visit,
            None,
        );
        settle(&mut ui);
        assert_eq!(before, ui.review().unwrap());
    }
}

fn wait_password(ui: &mut Ui, work: bool) -> Control {
    let start = Instant::now();
    loop {
        ui.poll();
        if matches!(ui.dialogs.last().map(|d|&d.sheet),Some(Sheet::Password{job}) if *job==work) {
            return if work {
                ui.job.as_ref().unwrap().control.clone()
            } else {
                ui.nav.as_ref().unwrap().control.clone()
            };
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "no password dialog, {}",
            ui.message
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn cancelling_protected_open_recovers_parent_and_preserves_the_prior_view() {
    use std::hash::{BuildHasher, RandomState};
    let dir = sandbox();
    let encrypted = dir.path().join("数据.7z");
    let secret = Secret::new(format!("{:016x}", RandomState::new().hash_one(1)));
    create(
        &encrypted,
        &[dir.path().join("说明.txt")],
        &CreateOptions {
            format: Format::Seven,
            password: Some(secret.clone()),
            encrypt_names: true,
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap();
    for terminal in [false, true] {
        let mut ui = Ui::new(&encrypted, terminal, Preferences::default());
        let open = wait_password(&mut ui, false);
        if terminal {
            keys(&mut ui, "ctrl-c")
        } else {
            click(&mut ui, Target::Button(Button::Close))
        }
        settle(&mut ui);
        assert_eq!(open.snapshot().phase, Phase::Cancelled);
        assert!(ui.browser.archive().is_none());
        assert_eq!(ui.browser.row().unwrap().id, "数据.7z");
        assert!(ui.dialogs.is_empty());
        keys(&mut ui, "space enter");
        let second = wait_password(&mut ui, false);
        keys(&mut ui, "escape");
        settle(&mut ui);
        assert_eq!(second.snapshot().phase, Phase::Cancelled);
        assert_eq!(ui.browser.row().unwrap().id, "数据.7z");
        assert_eq!(ui.browser.pos.marked.len(), 1);
        ui.execute(Cmd::Extract);
        let extract = wait_password(&mut ui, true);
        ui.dialogs.last_mut().unwrap().set("pass", secret.as_str());
        ui.press(Button::Ok);
        settle(&mut ui);
        assert_eq!(extract.snapshot().phase, Phase::Form);
        assert_eq!(
            ui.dialogs
                .last()
                .unwrap()
                .continuation
                .as_ref()
                .unwrap()
                .0
                .snapshot()
                .id,
            extract.snapshot().id
        );
        if terminal {
            keys(&mut ui, "ctrl-c");
            assert!(ui.clipboard.is_some());
            assert_eq!(extract.snapshot().phase, Phase::Form);
            keys(&mut ui, "end ctrl-c")
        } else {
            click(&mut ui, Target::Button(Button::Close))
        }
        assert_eq!(extract.snapshot().phase, Phase::Cancelled);
        assert!(!ui.exit);
        ui.execute(Cmd::Test);
        #[cfg(any(windows, target_os = "linux"))]
        ui.press(Button::Ok);
        let cancelled = wait_password(&mut ui, true);
        ui.request_exit();
        assert!(matches!(ui.dialogs.last().unwrap().sheet, Sheet::Exit));
        if terminal {
            keys(&mut ui, "ctrl-c");
            assert!(!ui.exit);
        } else {
            click(&mut ui, Target::Button(Button::Quit));
            settle(&mut ui);
            assert!(ui.exit);
        }
        ui.poll();
        assert_eq!(cancelled.snapshot().phase, Phase::Cancelled);
        assert!(ui.dialogs.is_empty() && !ui.busy());
        assert_eq!(ui.history.len(), 4);
        let history = ui
            .history
            .iter()
            .flatten()
            .map(|m| m.render(Language::Chinese))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!history.contains(secret.as_str()));
        for c in [open, second, extract, cancelled] {
            assert_eq!(
                history.matches(&format!("#{} ", c.snapshot().id)).count(),
                1
            );
        }
    }
}

#[test]
fn task_details_expose_complete_paths_while_commit_disables_unsafe_controls() {
    let dir = sandbox();
    let name = "层级".repeat(48);
    for terminal in [true, false] {
        let mut ui = run(dir.path(), terminal);
        let control = Control::default();
        control.commit().unwrap();
        let src = dir.path().join(&name).join("说明.txt");
        let dst = dir.path().join("交付.zip");
        // Give the view a commit snapshot without a concurrent UI poll.
        ui.start(
            Operation::Create(dst, vec![src], CreateOptions::default()),
            control.clone(),
            None,
        );
        // Capture deterministic counters after the deliberately invalid create
        // has finished, before polling its result and leaving the commit dialog.
        let sent = Instant::now();
        while !ui
            .job
            .as_ref()
            .unwrap()
            .thread
            .as_ref()
            .unwrap()
            .is_finished()
        {
            assert!(sent.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(1));
        }
        control
            .sample(|p| {
                p.item_bytes = Some(9216);
                p.item_total = None;
                p.compression_ratio = Some(37.5);
            })
            .unwrap();
        let current = frame(&mut ui);
        let status = ui.progress_lines().join("\n");
        assert!(status.contains("37.5%"), "{status}");
        assert!(status.contains("总量未知") && status.contains(&size(9216)));
        assert!(status.contains(ui.language().text("queue.pause_blocked")));
        assert!(
            !current
                .tiles
                .iter()
                .any(|t| matches!(&t.target, Target::Button(Button::Cancel | Button::Pause)))
        );
        click(&mut ui, Target::Button(Button::Details));
        let _ = frame(&mut ui);
        let d = ui.dialogs.last().unwrap();
        assert!(d.lines.join("").contains(&name));
        assert!(d.lines.join("").contains("说明.txt"));
        ui.press(Button::Ok);
        ui.request_exit();
        let window = frame(&mut ui);
        assert!(window.tiles.iter().any(|t| t.text.contains("完成后退出")));
        ui.press(Button::Quit);
        assert_eq!(control.snapshot().phase, Phase::Commit);
        settle(&mut ui);
        assert!(ui.exit);
        assert_eq!(control.snapshot().phase, Phase::Failed);
    }
}

#[test]
fn pointer_capture_and_revealed_password_do_not_survive_focus_loss() {
    let dir = sandbox();
    for terminal in [false, true] {
        let mut ui = run(dir.path(), terminal);
        let scene = frame(&mut ui);
        let (x, y) = point(&scene, &Target::Command(Cmd::Find));
        ui.pointer(&scene, x, y, Pointer::Left, Mods::default());
        ui.focus_lost();
        ui.pointer(&scene, x, y, Pointer::Up, Mods::default());
        assert!(ui.dialogs.is_empty());
        // Leaving the pressed target and moving back before release also cancels it.
        ui.pointer(&scene, x, y, Pointer::Left, Mods::default());
        ui.pointer(&scene, 0, 0, Pointer::Move, Mods::default());
        ui.pointer(&scene, x, y, Pointer::Move, Mods::default());
        ui.pointer(&scene, x, y, Pointer::Up, Mods::default());
        assert!(ui.dialogs.is_empty());
        let (x, y) = (scene.list.x + 3, scene.list.y + 1);
        ui.pointer(&scene, x, y, Pointer::Pan(4), Mods::default());
        assert_eq!(ui.horizontal, 4);
        ui.execute(Cmd::Settings);
        let scene = frame(&mut ui);
        let (x, y) = point(&scene, &Target::Field(0));
        let before = ui.dialogs.last().unwrap().index("format");
        ui.pointer(&scene, x, y, Pointer::Pan(4), Mods::default());
        assert_eq!(ui.dialogs.last().unwrap().index("format"), before);
        ui.close_dialog();
        ui.execute(Cmd::Add);
        click(&mut ui, Target::Field(6));
        let v = Secret::new(format!("{:?}", Instant::now()));
        ui.editor().unwrap().insert(&v);
        click(&mut ui, Target::Field(6));
        assert!(ui.dialogs.last().unwrap().show);
        ui.focus_lost();
        let d = ui.dialogs.last().unwrap();
        assert!(!d.show);
        assert_eq!(d.index("show"), 0);
        assert!(d.get("pass") == v.as_str());
        assert!(
            frame(&mut ui)
                .tiles
                .iter()
                .all(|t| !t.text.contains(v.as_str()))
        );
    }
}

#[test]
fn default_overwrite_requires_a_deliberate_second_action_on_all_routes() {
    for terminal in [false, true] {
        for mouse in [false, true] {
            let root = sandbox();
            let dest = root.path().join("输出");
            let file = dest.join("打印机.cat");
            fs::write(&file, "keep unless confirmed").unwrap();
            let mut ui = x64(root.path(), terminal);
            ui.prefs.conflict = Conflict::Overwrite;
            ui.browser.toggle(1);
            if mouse {
                click(&mut ui, Target::Command(Cmd::Extract))
            } else {
                keys(&mut ui, "f6")
            }
            ui.dialogs
                .last_mut()
                .unwrap()
                .set("path", dest.display().to_string());
            let original = ui.review().unwrap();
            if mouse {
                click(&mut ui, Target::Button(Button::Ok))
            } else {
                keys(&mut ui, "enter")
            }
            assert!(matches!(
                ui.dialogs.last().unwrap().sheet,
                Sheet::ConfirmOverwrite
            ));
            assert_eq!(ui.review().unwrap(), original);
            assert_eq!(ui.dialogs.last().unwrap().button(), Some(Button::Close));
            if mouse {
                click(&mut ui, Target::Button(Button::Close))
            } else {
                keys(&mut ui, "enter")
            }
            assert_eq!(ui.review().unwrap(), original);
            assert!(!ui.busy());
            assert_eq!(fs::read_to_string(&file).unwrap(), "keep unless confirmed");
            if mouse {
                click(&mut ui, Target::Button(Button::Ok));
                click(&mut ui, Target::Button(Button::Overwrite))
            } else {
                keys(&mut ui, "enter tab enter")
            }
            settle(&mut ui);
            assert!(ui.message.contains("完成"), "{}", ui.message);
            assert_ne!(fs::read(&file).unwrap(), b"keep unless confirmed");
            assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
        }
    }
}

#[test]
fn search_task_is_inspectable_and_cancellation_discards_queued_results() {
    for terminal in [true, false] {
        for mouse in [true, false] {
            let dir = sandbox();
            let mut ui = x64(dir.path(), terminal);
            ui.browser.toggle(1);
            let original = ui.browser.view.location.clone();
            let original_marks = ui.browser.pos.marked.clone();
            for cancel in [true, false] {
                ui.execute(Cmd::Find);
                ui.editor().unwrap().insert("说明");
                ui.press(Button::Ok);
                // Even when the worker finishes first, a cancelled request must
                // not install the queued View on the next event loop iteration.
                let control = ui.nav.as_ref().unwrap().control.clone();
                if mouse {
                    click(&mut ui, Target::Command(Cmd::Tasks))
                } else {
                    keys(&mut ui, "f8")
                }
                let _ = frame(&mut ui);
                assert!(ui.dialogs.last().unwrap().lines.join("").contains("说明"));
                if cancel {
                    if mouse {
                        click(&mut ui, Target::Button(Button::Cancel))
                    } else {
                        keys(&mut ui, "tab enter")
                    }
                }
                settle(&mut ui);
                let result = control.snapshot();
                assert_eq!(
                    result.phase,
                    if cancel {
                        Phase::Cancelled
                    } else {
                        Phase::Completed
                    }
                );
                if cancel {
                    assert_eq!(original, ui.browser.view.location);
                    assert_eq!(original_marks, ui.browser.pos.marked);
                    assert!(ui.dialogs.is_empty());
                } else {
                    assert!(ui.browser.view.location.filter.is_some());
                    assert_eq!(ui.browser.count(), 1);
                    assert!(ui.dialogs.last().unwrap().title.contains("查找 · 完成"));
                    ui.close_dialog();
                }
                let id = format!("#{} ", result.id);
                assert_eq!(
                    ui.history
                        .iter()
                        .filter(|v| v[0].render(Language::Chinese).starts_with(&id))
                        .count(),
                    1
                );
            }
        }
    }
}

#[test]
fn footer_keys_are_bound_clickable_and_explain_disabled_commands() {
    use unicode_width::UnicodeWidthStr as _;
    let root = sandbox();
    for &cmd in &FOOTER {
        let archive = matches!(cmd, Cmd::Preview | Cmd::Extract | Cmd::Test);
        let mut ui = if archive {
            x64(root.path(), true)
        } else {
            run(root.path(), true)
        };
        if cmd == Cmd::Preview {
            focus(&mut ui, "Drivers/x64/说明.txt");
        }
        if cmd == Cmd::Add {
            focus(&mut ui, "素材");
        }
        let scene = frame(&mut ui);
        let tile = scene
            .tiles
            .iter()
            .find(|t| t.target == Target::Command(cmd) && t.area.y == scene.h - 1)
            .unwrap();
        assert_eq!(tile.role, Role::Top);
        assert!(tile.text.width() <= tile.area.w as usize);
        let key = tile
            .text
            .split_whitespace()
            .next()
            .unwrap()
            .to_ascii_lowercase();
        if cmd == Cmd::Exit {
            assert_eq!(key, "f10");
        } else {
            assert!(cmd.keys().contains(&key.as_str()));
        }
        let (x, y) = (tile.area.x + tile.area.w / 2, tile.area.y);
        ui.pointer(&scene, x, y, Pointer::Left, Mods::default());
        ui.pointer(&scene, x, y, Pointer::Up, Mods::default());
        assert!(
            ui.busy() || ui.exit || !ui.dialogs.is_empty(),
            "unreachable {cmd:?}"
        );
    }
    let mut ui = run(root.path(), true);
    focus(&mut ui, "说明.txt");
    let scene = frame(&mut ui);
    let tile = scene
        .tiles
        .iter()
        .find(|t| t.area.y == scene.h - 1 && t.target == Target::Command(Cmd::Extract))
        .unwrap();
    assert!(
        tile.role == Role::Off
            && tile.text.starts_with('·')
            && tile.text.width() <= tile.area.w as usize
    );
    let (x, y) = (tile.area.x, tile.area.y);
    let reason = ui.reason(Cmd::Extract).unwrap();
    ui.pointer(&scene, x, y, Pointer::Left, Mods::default());
    ui.pointer(&scene, x, y, Pointer::Up, Mods::default());
    assert_eq!(ui.message, reason);
    assert!(!ui.busy() && ui.dialogs.is_empty());
    let mut desktop = run(root.path(), false);
    for (name, cmd, key) in [
        ("素材", Cmd::Add, "F2"),
        ("打印机驱动.zip", Cmd::Extract, "F6"),
    ] {
        focus(&mut desktop, name);
        let tiles = frame(&mut desktop).tiles;
        assert!(tiles.iter().any(|t| t.role == Role::Status
            && t.text.contains("文件夹")
            && !t.text.contains("已选 0")));
        assert!(
            tiles
                .iter()
                .all(|t| t.role != Role::Hint || !t.text.contains(key))
        );
        desktop.browser.toggle(desktop.browser.pos.cursor);
        assert!(
            frame(&mut desktop)
                .tiles
                .iter()
                .any(|t| t.role == Role::Status && t.text.contains("已选 1 项"))
        );
        desktop.browser.clear_marks();
        assert!(desktop.reason(cmd).is_none());
        assert!(cmd.hint().contains(key));
    }
    desktop.select_menu(Menu::Context, 0, 0);
    let items = desktop.commands(Menu::Context);
    desktop.menu_item = items.iter().position(|&cmd| cmd == Cmd::Extract).unwrap();
    focus(&mut desktop, "素材");
    desktop.key("enter", false);
    assert!(desktop.menu.is_none() && desktop.dialogs.is_empty() && !desktop.busy());
}

#[test]
fn two_windows_merge_preferences_and_protect_existing_data() {
    let root = sandbox();
    let file = root.path().join("taba.settings.json");
    let mut a = Preferences::default();
    let mut b = a.clone();
    a.format = Format::Seven;
    a.level = Level::Fast;
    a.conflict = Conflict::Rename;
    a.save_at(&file, SaveGroup::Settings(Box::default()))
        .unwrap();
    let (_, initial) = Preferences::read(&file).unwrap();
    b.last = Some(root.path().to_owned());
    b.save_at(&file, SaveGroup::Recent).unwrap();
    b.visible[2] = false;
    b.widths[1] = 22;
    b.column_order.swap(1, 2);
    b.tree_width = 24;
    b.save_at(&file, SaveGroup::Layout(0)).unwrap();
    let (v, _) = Preferences::read(&file).unwrap();
    assert_eq!(
        (v.format, v.level, v.conflict),
        (Format::Seven, Level::Fast, Conflict::Rename)
    );
    assert_eq!(v.last, b.last);
    assert_eq!(v.visible, b.visible);
    assert_eq!(v.widths, b.widths);
    assert_eq!(v.column_order, b.column_order);
    assert_eq!(v.tree_width, 24);
    let bytes = fs::read(&file).unwrap();
    assert_eq!(
        save_sidecar(&file, initial.as_ref(), b"bad")
            .unwrap_err()
            .code,
        Code::Conflict
    );
    assert_eq!(
        save_sidecar(&file, None, b"bad").unwrap_err().code,
        Code::Conflict
    );
    assert_eq!(fs::read(&file).unwrap(), bytes);
    fs::write(&file, b"not a preferences file").unwrap();
    assert_eq!(
        a.save_at(&file, SaveGroup::Settings(Box::default()))
            .unwrap_err()
            .code,
        Code::InvalidOption
    );
    assert_eq!(fs::read(&file).unwrap(), b"not a preferences file");
    fs::write(&file, &bytes).unwrap();
    let mut perms = fs::metadata(&file).unwrap().permissions();
    let original = perms.clone();
    perms.set_readonly(true);
    fs::set_permissions(&file, perms).unwrap();
    let result = a.save_at(&file, SaveGroup::Recent);
    fs::set_permissions(&file, original).unwrap();
    assert!(result.is_err());
    assert_eq!(fs::read(&file).unwrap(), bytes);
    assert!(
        !fs::read_dir(root.path())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".taba-"))
    );
}

#[test]
fn long_error_details_return_to_the_correct_form_on_every_input_route() {
    let root = sandbox();
    for terminal in [true, false] {
        for mouse in [true, false] {
            let mut ui = run(root.path(), terminal);
            focus(&mut ui, "说明.txt");
            ui.execute(Cmd::Add);
            let token = ui.dialogs[0].token;
            let name = ui.dialogs[0].get("name").to_owned();
            let bad = PathBuf::from("有空格的目录/".repeat(28)).join("不能写入.txt");
            ui.fail(Error::new(Code::Permission, "请检查权限后重试").at(&bad));
            if mouse {
                click(&mut ui, Target::Button(Button::Explain));
            } else {
                ui.key("shift-tab", false);
                assert_eq!(ui.dialogs[0].button(), Some(Button::Explain));
                ui.key("enter", false);
            }
            assert_eq!(ui.dialogs.len(), 2);
            let detail = ui.dialogs.last().unwrap();
            assert_eq!(detail.title, "错误详情");
            assert!(detail.lines.concat().contains(bad.to_str().unwrap()));
            if mouse {
                click(&mut ui, Target::Button(Button::Ok));
            } else {
                keys(&mut ui, "escape tab");
            }
            assert_eq!(ui.dialogs[0].token, token);
            assert_eq!(ui.dialogs[0].get("name"), name);
            assert_eq!(ui.dialogs[0].focus, 0);
            ui.key("f1", false);
            assert_eq!(ui.dialogs.last().unwrap().title, "错误详情");
            keys(&mut ui, "escape end backspace");
            let d = &ui.dialogs[0];
            assert_eq!(d.get("name"), "说明.zi");
            assert!(d.lines.concat().contains("说明.zi"));
            assert!(!d.lines.concat().contains("说明.zip"));
            assert!(!d.error.contains("权限"));
            assert!(d.error.contains("扩展名应为 .zip"));
            ui.editor().unwrap().insert("p");
            ui.changed();
            assert_eq!(ui.dialogs[0].get("name"), "说明.zip");
            assert!(ui.dialogs[0].error.is_empty());
        }
    }
}

#[test]
fn cancellation_of_an_already_sent_delete_plan_cannot_open_confirmation() {
    for terminal in [true, false] {
        let root = sandbox();
        let path = root.path().join("打印机驱动.zip");
        let before = fs::read(&path).unwrap();
        let mut ui = x64(root.path(), terminal);
        keys(&mut ui, "space delete");
        let j = ui.job.as_ref().unwrap();
        let c = j.control.clone();
        let sent = Instant::now();
        while !j.thread.as_ref().unwrap().is_finished() {
            assert!(sent.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(1));
        }
        ui.press(Button::Cancel);
        settle(&mut ui);
        assert_eq!(c.snapshot().phase, Phase::Cancelled);
        assert_eq!(ui.dialogs.last().unwrap().title, "删除 · 已取消");
        let id = format!("#{} ", c.snapshot().id);
        assert_eq!(
            ui.history
                .iter()
                .filter(|h| h[0].render(Language::Chinese).starts_with(&id))
                .count(),
            1
        );
        keys(&mut ui, "enter delete");
        let c = ui.job.as_ref().unwrap().control.clone();
        let id = format!("#{} ", c.snapshot().id);
        settle(&mut ui);
        assert_eq!(c.snapshot().phase, Phase::Form);
        assert_eq!(ui.dialogs[0].button(), Some(Button::Close));
        keys(&mut ui, "tab enter enter escape");
        assert_eq!(c.snapshot().phase, Phase::Cancelled);
        assert_eq!(
            ui.history
                .iter()
                .filter(|h| h[0].render(Language::Chinese).starts_with(&id))
                .count(),
            1
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        ui.key("delete", false);
        let c = ui.job.as_ref().unwrap().control.clone();
        let id = format!("#{} ", c.snapshot().id);
        settle(&mut ui);
        keys(&mut ui, "tab enter tab enter");
        assert_eq!(
            ui.job.as_ref().unwrap().control.snapshot().id,
            c.snapshot().id
        );
        settle(&mut ui);
        assert_eq!(c.snapshot().phase, Phase::Completed);
        assert_eq!(
            ui.history
                .iter()
                .filter(|h| h[0].render(Language::Chinese).starts_with(&id))
                .count(),
            1
        );
        assert_eq!(ui.browser.count(), 2);
    }
}

#[test]
fn task_history_scrolls_to_the_same_entry_and_retains_full_details() {
    let root = sandbox();
    for terminal in [true, false] {
        let mut ui = x64(root.path(), terminal);
        for _ in 0..22 {
            ui.key("f7", false);
            #[cfg(any(windows, target_os = "linux"))]
            ui.press(Button::Ok);
            settle(&mut ui);
            ui.key("enter", false);
        }
        assert_eq!(ui.history.len(), 20);
        let old = ui.history[0][0].render(Language::Chinese);
        for mouse in [true, false] {
            menu(&mut ui, Cmd::Tasks, mouse);
            let s = frame(&mut ui);
            if mouse {
                for _ in 0..7 {
                    ui.pointer(
                        &s,
                        s.modal_content.x + 6,
                        s.modal_content.y + 6,
                        Pointer::Wheel(3),
                        Mods::default(),
                    );
                }
                click(&mut ui, Target::Item(19));
            } else {
                keys(&mut ui, "end enter");
            }
            assert_eq!(ui.dialogs.last().unwrap().title, "任务记录");
            assert_eq!(ui.dialogs.last().unwrap().lines[0], old);
            if mouse {
                click(&mut ui, Target::Button(Button::Copy));
                click(&mut ui, Target::Button(Button::Ok));
            } else {
                keys(&mut ui, "tab enter escape")
            }
            let content = ui.clipboard.as_ref().unwrap();
            assert!(content.starts_with(&old) && content.contains("完整性测试通过"));
            assert_eq!(ui.dialogs.last().unwrap().chosen, 19);
            let s = frame(&mut ui);
            point(&s, &Target::Item(19));
            assert!(ui.dialogs[0].top > 0);
            if mouse {
                click(&mut ui, Target::Button(Button::Ok));
            } else {
                ui.key("escape", false);
            }
            assert!(ui.dialogs.is_empty());
        }
    }
}

#[test]
fn exit_after_interrupted_delivery_lists_every_published_file() {
    for terminal in [true, false] {
        for mouse in [true, false] {
            let root = sandbox();
            let input = root.path().join("源包.zip");
            let dest = root.path().join("输出");
            fs::copy("../taba-core/tests/data/搜索.zip", &input).unwrap();
            let before = fs::read(&input).unwrap();
            let mut ui = run(&input, terminal);
            let count = ui.browser.archive().unwrap().entries.len();
            ui.execute(Cmd::Extract);
            ui.dialogs[0].set("path", dest.display().to_string());
            ui.press(Button::Ok);
            let c = ui.job.as_ref().unwrap().control.clone();
            let first = Instant::now();
            loop {
                let p = c.snapshot();
                if p.stage == "提交文件" && p.items > 0 {
                    c.pause();
                }
                if p.phase == Phase::Paused {
                    break;
                }
                assert!(
                    !ui.job
                        .as_ref()
                        .unwrap()
                        .thread
                        .as_ref()
                        .unwrap()
                        .is_finished(),
                    "missed the publish checkpoint"
                );
                assert!(first.elapsed() < Duration::from_secs(8));
                std::thread::yield_now();
            }
            ui.request_exit();
            if mouse {
                click(&mut ui, Target::Button(Button::Quit));
            } else {
                keys(&mut ui, "tab enter");
            }
            settle(&mut ui);
            assert!(!ui.exit);
            assert_eq!(c.snapshot().phase, Phase::Cancelled);
            let d = ui.dialogs.last().unwrap();
            assert!(matches!(d.sheet, Sheet::ReviewExit));
            assert_eq!(d.button(), Some(Button::Close));
            let mut from_disk = Vec::new();
            let mut scan = vec![dest.clone()];
            while let Some(parent) = scan.pop() {
                for ent in fs::read_dir(parent).unwrap().flatten() {
                    let p = ent.path();
                    if p.is_dir() {
                        scan.push(p);
                    } else {
                        from_disk.push(
                            p.strip_prefix(&dest)
                                .unwrap()
                                .to_string_lossy()
                                .replace('\\', "/"),
                        );
                    }
                }
            }
            from_disk.sort();
            let mut shown = d
                .lines
                .iter()
                .filter_map(|s| s.strip_prefix("✓  ").map(str::to_owned))
                .collect::<Vec<_>>();
            shown.sort();
            assert!(!shown.is_empty() && shown.len() < count);
            assert_eq!(shown, from_disk);
            assert_eq!(fs::read(&input).unwrap(), before);
            eprintln!(
                "published {} of {} entries before cancellation; all output paths verified (terminal={terminal}, mouse={mouse})",
                shown.len(),
                count
            );
            if mouse {
                click(&mut ui, Target::Button(Button::Copy));
                click(&mut ui, Target::Button(Button::Quit));
            } else {
                keys(&mut ui, "tab enter tab enter");
            }
            assert!(ui.clipboard.as_deref().unwrap().contains(&shown[0]));
            assert!(ui.exit);
        }
    }
}

#[test]
fn exiting_while_waiting_for_password_or_review_finishes_only_once() {
    use std::hash::{BuildHasher, RandomState};
    let root = sandbox();
    let input = root.path().join("加密.7z");
    let secret = Secret::new(format!("{:016x}", RandomState::new().hash_one(3)));
    create(
        &input,
        &[root.path().join("说明.txt")],
        &CreateOptions {
            format: Format::Seven,
            password: Some(secret.clone()),
            encrypt_names: true,
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap();
    for terminal in [true, false] {
        for mouse in [true, false] {
            let mut ui = Ui::new(&input, terminal, Preferences::default());
            let c = wait_password(&mut ui, false);
            let id = format!("#{} ", c.snapshot().id);
            ui.request_exit();
            if mouse {
                click(&mut ui, Target::Button(Button::Close))
            } else {
                ui.key("enter", false)
            }
            assert_eq!(c.snapshot().phase, Phase::Password);
            assert!(matches!(ui.dialogs[0].sheet, Sheet::Password { .. }));
            ui.request_exit();
            if mouse {
                click(&mut ui, Target::Button(Button::Quit))
            } else {
                keys(&mut ui, "tab enter")
            }
            assert!(ui.exit);
            assert_eq!(c.snapshot().phase, Phase::Cancelled);
            assert_eq!(
                ui.history
                    .iter()
                    .filter(|v| v[0].render(Language::Chinese).starts_with(&id))
                    .count(),
                1
            );
            let mut ui = x64(root.path(), terminal);
            keys(&mut ui, "space delete");
            let c = ui.job.as_ref().unwrap().control.clone();
            settle(&mut ui);
            keys(&mut ui, "tab enter");
            assert!(matches!(ui.dialogs[1].sheet, Sheet::Confirm));
            ui.request_exit();
            if mouse {
                click(&mut ui, Target::Button(Button::Quit))
            } else {
                keys(&mut ui, "tab enter")
            }
            assert_eq!(c.snapshot().phase, Phase::Cancelled);
            assert!(ui.exit && ui.dialogs.is_empty());
        }
        let mut ui = Ui::new(&input, terminal, Preferences::default());
        let c = wait_password(&mut ui, false);
        drop(ui);
        assert_eq!(c.snapshot().phase, Phase::Cancelled);
    }
}

#[test]
fn history_keeps_full_paths_restores_marks_and_ignores_unsubmitted_text() {
    let temp = sandbox();
    let root = normal(temp.path()).unwrap();
    let long = root
        .join("名称 » 仍是目录")
        .join("前缀".repeat(26) + "日本語😀");
    fs::create_dir_all(&long).unwrap();
    fs::write(long.join("普通.txt"), "").unwrap();
    for terminal in [false, true] {
        for mouse in [false, true] {
            let mut v = run(&root, terminal);
            assert!(v.reason(Cmd::History).is_some());
            v.navigate(Place::disk(long.clone()).into(), Travel::Visit, None);
            settle(&mut v);
            v.browser.toggle(1);
            v.execute(Cmd::Back);
            settle(&mut v);
            v.execute(Cmd::Address);
            v.address.set("未提交");
            for cancel in [true, false] {
                if mouse {
                    click(&mut v, Target::Command(Cmd::History))
                } else {
                    v.key("down", false)
                }
                let list = v.dialogs.last().unwrap();
                assert!(matches!(list.sheet, Sheet::History));
                assert_eq!(list.lines, [long.display().to_string()]);
                let scene = frame(&mut v);
                let line = scene
                    .tiles
                    .iter()
                    .find(|t| t.target == Target::Item(0))
                    .unwrap();
                assert!(line.text.contains("…") && line.text.ends_with("日本語😀"));
                if cancel {
                    if mouse {
                        click(&mut v, Target::Button(Button::Close))
                    } else {
                        v.key("escape", false)
                    }
                    assert_eq!(v.address.text.as_str(), "未提交");
                } else {
                    if mouse {
                        click(&mut v, Target::Item(0))
                    } else {
                        v.key("enter", false)
                    }
                    assert_eq!(v.address.text.as_str(), long.to_string_lossy());
                    assert_eq!(v.browser.place().source, root);
                    if mouse {
                        click(&mut v, Target::Go)
                    } else {
                        v.key("enter", false)
                    }
                    settle(&mut v);
                    assert_eq!(v.browser.place().source, long);
                    assert_eq!(v.browser.pos.marked.len(), 1);
                }
            }
        }
    }
}

#[test]
fn extraction_preview_matches_committed_mapping_and_keeps_exact_ids() {
    let root = sandbox();
    for terminal in [false, true] {
        let mut ui = run(&root.path().join("打印机驱动.zip"), terminal);
        for round in 0..3 {
            if round == 1 {
                ui.key("enter", false);
                settle(&mut ui);
            }
            if round == 2 {
                ui.execute(Cmd::Find);
                ui.editor().unwrap().insert("打印机");
                ui.key("enter", false);
                settle(&mut ui);
            }
            ui.execute(Cmd::All);
            ui.execute(Cmd::Extract);
            let len = match &ui.dialogs[0].sheet {
                Sheet::Extract { scopes, .. } => scopes.len(),
                _ => panic!(),
            };
            for index in 0..len {
                if let Value::Option(_, choice) = &mut ui.dialogs[0].fields[2].value {
                    *choice = index;
                }
                ui.changed();
                let Review::Extract { request, .. } = ui.review().unwrap() else {
                    panic!()
                };
                let arc = ui.browser.archive().unwrap();
                let map = mapping(arc, &request.selection).unwrap();
                let Sheet::Extract { scopes, .. } = &ui.dialogs[0].sheet else {
                    panic!()
                };
                let plan = &scopes[index];
                let preview = plan.summary.as_ref().unwrap();
                assert_eq!(preview.count, map.len());
                assert!(
                    preview
                        .examples
                        .iter()
                        .all(|p| map.iter().any(|v| v.output == *p))
                );
                if plan.scope == Scope::Selected {
                    assert!(!request.selection.entries.is_empty());
                    assert_eq!(request.selection.entries.len(), ui.browser.count());
                }
                if round == 2 {
                    assert!(map.iter().all(|v| v.output.contains("打印机")));
                    assert_ne!(plan.scope, Scope::Archive);
                }
            }
            keys(&mut ui, "escape");
            ui.execute(Cmd::Clear);
        }
    }
}
#[test]
fn pending_mapping_cannot_submit_or_survive_another_scope() {
    let root = sandbox();
    for terminal in [false, true] {
        let mut ui = x64(root.path(), terminal);
        ui.key("f6", false);
        let d = &mut ui.dialogs[0];
        d.previewed = None;
        let Sheet::Extract { scopes, .. } = &mut d.sheet else {
            panic!()
        };
        scopes[0].summary = None;
        // Force the same worker even on the small sample. Hold back polling
        // until we've requested another scope, irrespective of worker speed.
        ui.refresh_mapping_with_limit(0);
        assert!(ui.mapping_pending());
        assert!(ui.review().is_err());
        ui.press(Button::Ok);
        assert!(!ui.busy() && ui.dialogs.len() == 1);
        click(&mut ui, Target::OnlyCurrent);
        settle(&mut ui);
        let Review::Extract { request, .. } = ui.review().unwrap() else {
            panic!()
        };
        assert_eq!(
            request.selection.entries,
            vec![ui.browser.view.partial(&ui.browser.row().unwrap().id)]
        );
        assert!(ui.dialogs[0].lines.join(" ").contains("仅当前项"));
        let d = &mut ui.dialogs[0];
        if let Value::Option(_, index) = &mut d.fields[2].value {
            *index = 0
        }
        ui.refresh_mapping_with_limit(0);
        assert!(ui.mapping_pending());
        let editor_generation = ui.serial;
        ui.dialogs[0].set("path", "保留输入");
        ui.changed();
        assert!(ui.mapping_pending());
        settle(&mut ui);
        assert_eq!(ui.serial, editor_generation);
        assert!(ui.dialogs[0].range_ready());
        assert_eq!(ui.dialogs[0].get("path"), "保留输入");
        assert!(ui.dialogs[0].lines.join(" ").contains("3 项"));
        assert!(ui.review().is_ok());
        let d = &mut ui.dialogs[0];
        d.previewed = None;
        let Sheet::Extract { scopes, .. } = &mut d.sheet else {
            panic!()
        };
        scopes[0].summary = None;
        ui.refresh_mapping_with_limit(0);
        assert!(ui.mapping_pending());
        ui.key("escape", false);
        ui.execute(Cmd::Help);
        for reader in ui.readers.drain() {
            reader.join().unwrap()
        }
        ui.poll();
        assert_eq!(ui.dialogs.len(), 1);
        assert!(ui.dialogs[0].title.contains("快捷键"));
        assert!(!ui.mapping_pending());
        assert!(!root.path().join("保留输入").exists());
    }
}

#[test]
fn add_review_matches_extension_and_exact_custom_volume() {
    let dir = sandbox();
    for terminal in [false, true] {
        let mut ui = run(dir.path(), terminal);
        focus(&mut ui, "说明.txt");
        ui.execute(Cmd::Add);
        let d = ui.dialogs.last_mut().unwrap();
        d.set("name", "交付包");
        ui.changed();
        let Review::Add { output, .. } = ui.review().unwrap() else {
            panic!()
        };
        assert!(output.ends_with("交付包.zip"));
        assert!(
            ui.dialogs[0]
                .lines
                .join("")
                .contains(output.to_str().unwrap())
        );
        let d = ui.dialogs.last_mut().unwrap();
        d.set("name", "交付.7z");
        ui.changed();
        assert!(ui.review().is_err());
        assert!(ui.dialogs[0].error.contains("扩展名应为 .zip"));
        let d = ui.dialogs.last_mut().unwrap();
        if let Value::Option(_, v) = &mut d.fields[3].value {
            *v = 1
        }
        for f in &mut d.advanced {
            match (f.id, &mut f.value) {
                ("split", Value::Option(_, index)) => *index = 4,
                ("volume", Value::Edit(value)) => value.set("1025"),
                ("unit", Value::Option(_, index)) => *index = 0,
                _ => (),
            }
        }
        ui.changed();
        let Review::Add { output, volume, .. } = ui.review().unwrap() else {
            panic!()
        };
        assert_eq!(volume, Some(1025 * 1024));
        let lines = ui.dialogs[0].lines.join("");
        assert!(lines.contains(&format!("{}.001", output.display())));
        assert!(lines.contains("分卷 1025 KiB"));
        assert!(ui.dialogs[0].error.is_empty());
    }
}

#[test]
fn wheel_is_scoped_to_the_uppermost_content_or_dropdown() {
    let root = sandbox();
    for terminal in [true, false] {
        let mut ui = x64(root.path(), terminal);
        menu(&mut ui, Cmd::Help, true);
        let s = frame(&mut ui);
        let (x, y) = point(&s, &Target::Button(Button::Ok));
        let scroll = |u: &mut Ui, x, y| u.pointer(&s, x, y, Pointer::Wheel(3), Mods::default());
        for (x, y) in [(x, y), (s.modal.x, s.modal.y), (s.list.x, s.list.y)] {
            scroll(&mut ui, x, y);
            assert_eq!(ui.dialogs[0].top, 0);
            assert_eq!(ui.browser.pos.top, 0);
        }
        scroll(&mut ui, s.modal_content.x, s.modal_content.y);
        assert_eq!(ui.dialogs[0].top, 3);
        keys(&mut ui, "escape f6");
        let field = ui.dialogs[0]
            .fields
            .iter()
            .position(|f| f.id == "scope")
            .unwrap();
        click(&mut ui, Target::Field(field));
        let s = frame(&mut ui);
        let (x, y) = point(&s, &Target::Option(1));
        let start = ui.dialogs[0].option_cursor;
        let n = if start == 0 { 1 } else { -1 };
        ui.pointer(
            &s,
            s.modal_content.x,
            s.modal_content.y,
            Pointer::Wheel(n),
            Mods::default(),
        );
        assert_eq!(ui.dialogs[0].option_cursor, start);
        ui.pointer(&s, x, y, Pointer::Wheel(n), Mods::default());
        assert_eq!(
            ui.dialogs[0].option_cursor,
            start.saturating_add_signed(n as isize)
        );
        keys(&mut ui, "escape");
        assert!(ui.dialogs[0].options.is_none());
        assert_eq!(ui.dialogs[0].top, 0);
    }
}

#[test]
fn layout_change_cancels_old_capture_and_double_click_without_resetting_input() {
    let root = sandbox();
    for terminal in [true, false] {
        let mut ui = x64(root.path(), terminal);
        click(&mut ui, Target::Row(1));
        let s = frame(&mut ui);
        let (x, y) = point(&s, &Target::Row(1));
        ui.pointer(&s, x, y, Pointer::Left, Mods::default());
        assert!(ui.last_click.is_some());
        let s = Scene::build(&mut ui, s.w + 10, s.h + 5);
        assert!(ui.last_click.is_none() && ui.capture.is_none());
        ui.pointer(&s, x, y, Pointer::Up, Mods::default());
        assert!(!ui.busy() && ui.dialogs.is_empty());
        assert_eq!(ui.browser.pos.marked.len(), 1);
        keys(&mut ui, "ctrl-l");
        ui.address.set("路径 abc");
        let serial = ui.serial;
        frame(&mut ui);
        assert_eq!(ui.serial, serial);
        assert_eq!(ui.events.resizes, 2);
        assert_eq!(ui.events.doubles, 0);
        assert_eq!(ui.address.text.as_str(), "路径 abc");
    }
}

#[test]
fn scrollbar_endpoints_agree_for_large_indexes_and_tall_windows() {
    let root = sandbox();
    for terminal in [true, false] {
        let mut ui = x64(root.path(), terminal);
        let s = Scene::build(&mut ui, 3840, 2160);
        let count = 2_000_001;
        let page = ui.page;
        let last = count - page;
        let (track, thumb, offset) = s.scroll_bar(count, page, last);
        assert_eq!(offset, track - thumb);
        assert!(offset > 0);
        let (_, _, middle) = s.scroll_bar(count, page, last / 2);
        assert!((middle * 2 - offset).abs() <= 2);
        assert_eq!(
            s.scroll_to(s.list.y + s.row + offset + thumb / 2, count, page),
            last
        );
        assert_eq!(s.scroll_to(s.list.y, count, page), 0);
        assert_eq!(s.scroll_bar(1, page, 0), (track, track, 0));
    }
}

#[test]
fn modified_clicks_never_activate_a_row_or_reuse_a_stale_click() {
    let root = sandbox();
    for terminal in [true, false] {
        let mut ui = x64(root.path(), terminal);
        let press = |ui: &mut Ui, pos: usize, ctrl: bool, shift: bool| {
            let scene = frame(ui);
            let (x, y) = point(&scene, &Target::Row(pos));
            ui.pointer(&scene, x, y, Pointer::Left, Mods { ctrl, shift });
            // The user may release Ctrl/Shift a moment before the mouse.
            ui.pointer(&scene, x, y, Pointer::Up, Mods::default());
        };
        keys(&mut ui, "home down");
        assert_eq!(ui.browser.pos.cursor, 1);
        press(&mut ui, 3, false, true);
        assert_eq!(
            ui.browser.pos.marked.len(),
            3,
            "start Shift selection at the cursor"
        );
        press(&mut ui, 0, false, true);
        assert_eq!(ui.browser.pos.marked.len(), 3);
        ui.execute(Cmd::Clear);
        press(&mut ui, 3, false, false);
        assert_eq!(ui.browser.pos.marked.len(), 1);
        press(&mut ui, 3, true, false);
        assert!(!ui.busy() && ui.dialogs.is_empty());
        assert!(ui.browser.pos.marked.is_empty());
        press(&mut ui, 3, false, false);
        keys(&mut ui, "up");
        press(&mut ui, 3, false, false);
        assert!(!ui.busy() && ui.dialogs.is_empty());
        assert_eq!(ui.browser.pos.marked.len(), 1);
        press(&mut ui, 3, false, false);
        settle(&mut ui);
        assert!(matches!(ui.dialogs.last().unwrap().sheet, Sheet::Preview));
        ui.key("escape", false);
        keys(&mut ui, "escape home shift-down");
        assert_eq!(ui.browser.pos.marked.len(), 1);
        assert!(!ui.browser.pos.marked.contains(".."));
    }
}

#[test]
fn native_paths_expand_home_and_offer_navigation_roots() {
    let base = std::env::temp_dir();
    if let Some(home) = home_dir() {
        assert!(home.is_absolute());
        assert_eq!(PathBuf::from(expand_path_text("~")), home);
        assert_eq!(PathBuf::from(expand_path_text("~/x")), home.join("x"));
        assert_eq!(resolve_input(&base, "~/a"), home.join("a"));
    } else {
        assert_eq!(resolve_input(&base, "~/a"), base.join("~/a"));
    }
    assert_eq!(expand_path_text("relative/path"), "relative/path");
    let roots = navigation_roots();
    #[cfg(target_os = "linux")]
    {
        assert!(roots.iter().any(|(label, _)| label == "主目录"));
        assert!(roots.iter().any(|(label, _)| label == "根目录"));
        assert!(roots.iter().any(|(_, path)| path.is_absolute()));
    }
    #[cfg(not(target_os = "linux"))]
    assert!(!roots.is_empty());
}

#[test]
fn no_preloaded_presets_and_levels_have_a_default() {
    assert!(Preferences::default().presets.is_empty());
    let migrated: Preferences = serde_json::from_str("{}").unwrap();
    assert!(migrated.presets.is_empty());
    let list = crate::actions::levels(Format::Zip);
    assert!(list.contains(&Level::Normal));
    assert_eq!(list.first(), Some(&Level::Store));
    let normal = list.iter().position(|l| *l == Level::Normal).unwrap();
    assert!(normal > 0);
}

#[test]
fn batch_layouts_match_the_core_queue_names() {
    assert_eq!(
        crate::batch::LAYOUTS,
        ["per-archive", "preserve", "merge", "beside", "smart"]
    );
    assert_eq!(
        crate::batch::layout_names().len(),
        crate::batch::LAYOUTS.len()
    );
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn preset_round_trip_and_temporary_edits() {
    let temp = sandbox();
    let file = temp.path().join("settings.json");
    let mut p = Preferences::default();
    for (name, background) in [("甲", true), ("乙", false)] {
        p.add_preset(Preset {
            name: name.into(),
            background,
            encrypted: true,
            ..Default::default()
        })
        .unwrap();
    }
    p.save_at(&file, SaveGroup::Presets(vec![])).unwrap();
    let (mut saved, _) = Preferences::read(&file).unwrap();
    let mut ui = run(temp.path(), true);
    ui.execute(Cmd::Add);
    let d = ui.dialogs.last_mut().unwrap();
    for i in [0, 1, 0] {
        actions::apply_preset(d, &saved.presets[i]);
        assert_eq!(d.index("background"), usize::from(i == 0));
        d.fields
            .iter_mut()
            .find(|f| f.id == "background")
            .unwrap()
            .value = Value::Check(false);
    }
    assert!(saved.presets[0].background);
    saved.manage_preset(1, Some("改名")).unwrap();
    saved.manage_preset(2, None).unwrap();
    saved.save_at(&file, SaveGroup::Presets(p.presets)).unwrap();
    let (mut loaded, _) = Preferences::read(&file).unwrap();
    assert_eq!(loaded.presets.len(), 1);
    assert_eq!(loaded.presets[0].name, "改名");
    loaded.manage_preset(1, None).unwrap();
    loaded
        .save_at(&file, SaveGroup::Presets(saved.presets))
        .unwrap();
    assert!(Preferences::read(&file).unwrap().0.presets.is_empty());
}
fn wait_for_batch_review(ui: &mut Ui) {
    let start = Instant::now();
    while !ui.batch_ready() {
        ui.poll();
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn scan_and_edit_logical_archive_plans() {
    let temp = sandbox();
    let root = temp.path().canonicalize().unwrap();
    fs::copy(root.join("打印机驱动.zip"), root.join("另一份.zip")).unwrap();
    for test in [true, false] {
        let mut ui = run(&root, test);
        ui.batch_form(vec![root.clone()], test, true);
        let start = Instant::now();
        while !ui.batch_ready() {
            ui.poll();
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(10));
        }
        // Re-render the same plan without resubmitting the scan or changing
        // any of its source names.
        let dialog = ui.dialogs.last().unwrap();
        let translated = (0..dialog.lines.len())
            .map(|row| dialog.translated(row, Language::English).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(translated.contains("Archives selected") && translated.contains("打印机驱动.zip"));
        assert!(translated.contains(if test {
            "Test only."
        } else {
            "Possible conflicts"
        }));
        assert!(dialog.lines.iter().any(|s| s.contains("个逻辑包")));
        let initial = ui.batch_plans().unwrap();
        let text = initial
            .plans
            .iter()
            .position(|p| p.source == root.join("说明.txt"))
            .unwrap();
        assert!(initial.infos[text].diagnostic.is_some());
        ui.batch_edit().unwrap();
        if let Value::Option(_, index) = &mut ui.dialogs.last_mut().unwrap().fields[0].value {
            *index = text;
        }
        ui.populate_batch_edit();
        ui.dialogs.last_mut().unwrap().fields[1].value = Value::Check(false);
        ui.apply_batch_edit().unwrap();
        wait_for_batch_review(&mut ui);
        let initial = ui.batch_plans().unwrap();
        assert_eq!(initial.plans.len(), 2);
        assert!(
            initial
                .plans
                .iter()
                .all(|p| p.source.extension().unwrap() == "zip")
        );
        ui.batch_edit().unwrap();
        let d = ui.dialogs.last_mut().unwrap();
        let target = root.join("自选输出");
        if test {
            assert!(!d.fields.iter().any(|f| f.id == "path"));
            d.fields[1].value = Value::Check(false);
        } else {
            d.set("path", target.display().to_string());
        }
        ui.apply_batch_edit().unwrap();
        wait_for_batch_review(&mut ui);
        let edited = ui.batch_plans().unwrap();
        if test {
            assert_eq!(edited.plans.len(), 1);
            assert_eq!(edited.plans[0].source, initial.plans[1].source);
            assert!(edited.plans[0].dest.is_none());
        } else {
            assert_eq!(edited.plans[0].dest.as_ref(), Some(&target));
            let preview = &edited.infos[0].summary;
            assert!(preview.iter().any(|m| {
                m.render(Language::English)
                    .contains(&*target.to_string_lossy())
            }));
        }
        assert!(!target.exists());
    }
}

#[test]
fn batch_budget_reports_each_specific_limit() {
    use crate::batch::{
        Budget, MAX_ARCHIVES, MAX_ENTRIES, MAX_EXPANDED_BYTES, MAX_MEMBERS, MAX_SOURCE_BYTES,
        MAX_TARGETS,
    };
    let mut archives = Budget::default();
    for _ in 0..MAX_ARCHIVES {
        archives.add_archive().unwrap();
    }
    let e = archives.add_archive().unwrap_err();
    assert_eq!(e.code, Code::Limit);
    assert!(e.message.contains("压缩包数量"), "{}", e.message);

    let mut members = Budget::default();
    members.add_members(MAX_MEMBERS, None).unwrap();
    let e = members.add_members(1, None).unwrap_err();
    assert_eq!(e.code, Code::Limit);
    assert!(e.message.contains("分卷总数"), "{}", e.message);

    let mut bytes = Budget::default();
    bytes.add_members(0, Some(MAX_SOURCE_BYTES)).unwrap();
    let e = bytes.add_members(0, Some(1)).unwrap_err();
    assert_eq!(e.code, Code::Limit);
    assert!(e.message.contains("来源总大小"), "{}", e.message);

    let mut entries = Budget::default();
    entries.add_entries(MAX_ENTRIES, None).unwrap();
    let e = entries.add_entries(1, None).unwrap_err();
    assert_eq!(e.code, Code::Limit);
    assert!(e.message.contains("总条目"), "{}", e.message);

    let mut expanded = Budget::default();
    expanded.add_entries(0, Some(MAX_EXPANDED_BYTES)).unwrap();
    let e = expanded.add_entries(0, Some(1)).unwrap_err();
    assert_eq!(e.code, Code::Limit);
    assert!(e.message.contains("展开总量"), "{}", e.message);

    let mut targets = Budget::default();
    for _ in 0..MAX_TARGETS {
        targets.add_target().unwrap();
    }
    let e = targets.add_target().unwrap_err();
    assert_eq!(e.code, Code::Limit);
    assert!(e.message.contains("输出映射"), "{}", e.message);
}

#[test]
fn batch_safe_order_keeps_ancestor_before_descendant_and_unknown_mapping() {
    use crate::batch::safe_order;
    let p = |s: &str| Some(PathBuf::from(s));
    // 输入顺序故意把后代放在祖先之前，并混入无关项、未知映射与重复目标。
    let dests = vec![
        p("/x/out/sub"),
        p("/x/other"),
        p("/x/out"),
        None,
        p("/x/out/sub"),
    ];
    let order = safe_order(&dests);
    assert_eq!(order.len(), dests.len());
    let mut sorted = order.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, vec![0, 1, 2, 3, 4]);
    let pos = |i: usize| order.iter().position(|&n| n == i).unwrap();
    assert!(pos(2) < pos(0), "祖先必须先于后代执行: {order:?}");
    assert!(pos(2) < pos(4), "祖先必须先于后代执行: {order:?}");
    assert!(pos(0) < pos(4), "相同目标保持相对顺序: {order:?}");
    assert_eq!(safe_order(&[p("/a/out/sub"), p("/a/out")]), vec![1, 0]);
}

#[test]
fn batch_dedup_collapses_volumes_of_the_same_group() {
    let info = |source: &str, members: &[&str]| crate::batch::PlanInfo {
        source: PathBuf::from(source),
        members: members.iter().map(PathBuf::from).collect(),
        selected: true,
        summary: Vec::new(),
        dest: None,
        bytes: None,
        diagnostic: None,
    };
    let mut infos = vec![
        info(
            "/a/vol.part1.rar",
            &["/a/vol.part1.rar", "/a/vol.part2.rar"],
        ),
        info(
            "/a/vol.part2.rar",
            &["/a/vol.part1.rar", "/a/vol.part2.rar"],
        ),
        info("/a/other.rar", &["/a/other.rar"]),
    ];
    crate::batch::dedup_members(&mut infos);
    assert!(infos[0].selected);
    assert!(!infos[1].selected);
    assert!(
        infos[1]
            .diagnostic
            .as_deref()
            .is_some_and(|d| d.contains("去重")),
        "{:?}",
        infos[1].diagnostic
    );
    assert!(infos[2].selected);
    assert!(infos[2].diagnostic.is_none());
}

#[test]
fn batch_preview_collapses_multi_selected_volumes_of_one_group() {
    let temp = sandbox();
    let dir = temp.path().canonicalize().unwrap();
    // 用真实 7z 后端生成数字分卷，再同时选中同组多个卷验证预览只产生一个逻辑包。
    let source = dir.join("分卷数据.bin");
    let mut state = 0x1234_5678u32;
    let mut data = vec![0u8; 4096];
    for b in &mut data {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        *b = (state >> 24) as u8;
    }
    fs::write(&source, &data).unwrap();
    let output = dir.join("分卷组.7z");
    create(
        &output,
        &[source],
        &CreateOptions {
            format: Format::Seven,
            volume: Some(1024),
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap();
    let mut volumes: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("分卷组.7z."))
        })
        .collect();
    volumes.sort();
    assert!(volumes.len() >= 2, "应生成多卷: {volumes:?}");
    let mut ui = run(&dir, true);
    ui.batch_form(volumes.clone(), false, false);
    let start = Instant::now();
    while !ui.batch_ready() {
        ui.poll();
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(1));
    }
    let plans = ui.batch_plans().unwrap();
    assert_eq!(plans.infos.len(), 1, "同组多卷应合并为一个逻辑包");
    assert_eq!(plans.plans.len(), 1);
    assert_eq!(plans.infos[0].members, volumes);
    assert_eq!(plans.infos[0].source, volumes[0]);
}

#[test]
fn deleting_paused_large_archive_cancels_without_changing_source() {
    for terminal in [true, false] {
        let temp = sandbox();
        let root = temp.path().canonicalize().unwrap();
        let big = root.join("大文件.bin");
        let small = root.join("小文件.txt");
        let mut data = vec![0u8; 8 * 1024 * 1024];
        let mut state = 0x9e37_79b9u32;
        for b in &mut data {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            *b = (state >> 24) as u8;
        }
        fs::write(&big, &data).unwrap();
        fs::write(&small, b"keep").unwrap();
        let archive = root.join("删除测试.zip");
        create(
            &archive,
            &[big, small],
            &CreateOptions {
                level: Level::Store,
                ..Default::default()
            },
            &Control::default(),
        )
        .unwrap();
        let before = fs::read(&archive).unwrap();
        let mut ui = run(&archive, terminal);
        focus(&mut ui, "小文件.txt");
        keys(&mut ui, "space delete");
        settle(&mut ui);
        assert!(matches!(ui.dialogs[0].sheet, Sheet::Delete { .. }));
        keys(&mut ui, "tab enter tab enter");
        let c = ui.job.as_ref().unwrap().control.clone();
        let first = Instant::now();
        loop {
            let p = c.snapshot();
            if p.stage == "制作同卷临时副本" && p.bytes > 0 {
                c.pause();
            }
            if p.phase == Phase::Paused {
                break;
            }
            assert!(
                !ui.job
                    .as_ref()
                    .unwrap()
                    .thread
                    .as_ref()
                    .unwrap()
                    .is_finished(),
                "missed pause checkpoint: {p:?}"
            );
            assert!(first.elapsed() < Duration::from_secs(10));
            thread::yield_now();
        }
        ui.press(Button::Cancel);
        settle(&mut ui);
        assert_eq!(c.snapshot().phase, Phase::Cancelled);
        assert_eq!(fs::read(&archive).unwrap(), before);
        assert!(!fs::read_dir(&root).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".taba-")
        }));
        eprintln!("paused delete cancelled cleanly (terminal={terminal})");
    }
}

#[test]
fn deleting_entries_updates_disk_and_view() {
    for terminal in [true, false] {
        let temp = sandbox();
        let root = temp.path().canonicalize().unwrap();
        let keep = root.join("保留.bin");
        let drop = root.join("移除.txt");
        fs::write(&keep, b"keep").unwrap();
        fs::write(&drop, b"drop").unwrap();
        let archive = root.join("删除成功.zip");
        create(
            &archive,
            &[keep, drop],
            &CreateOptions::default(),
            &Control::default(),
        )
        .unwrap();
        let mut ui = run(&archive, terminal);
        focus(&mut ui, "移除.txt");
        keys(&mut ui, "space delete");
        settle(&mut ui);
        assert!(matches!(ui.dialogs[0].sheet, Sheet::Delete { .. }));
        keys(&mut ui, "tab enter tab enter");
        settle(&mut ui);
        let listed = list(&archive, None, &Control::default()).unwrap();
        assert!(
            !listed.entries.iter().any(|e| e.path == "移除.txt"),
            "removed entry still present on disk"
        );
        assert!(listed.entries.iter().any(|e| e.path == "保留.bin"));
        assert!(
            !ui.browser
                .view
                .catalog
                .rows
                .iter()
                .any(|r| r.id == "移除.txt"),
            "view still lists the removed entry"
        );
        assert!(!fs::read_dir(&root).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".taba-")
        }));
        eprintln!("delete applied to disk and view (terminal={terminal})");
    }
}

#[test]
fn dropping_the_window_while_a_job_is_paused_cancels_and_joins() {
    for terminal in [true, false] {
        let temp = sandbox();
        let root = temp.path().canonicalize().unwrap();
        let big = root.join("大文件.bin");
        let small = root.join("小文件.txt");
        let mut data = vec![0u8; 8 * 1024 * 1024];
        let mut state = 0x1234_5678u32;
        for b in &mut data {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            *b = (state >> 24) as u8;
        }
        fs::write(&big, &data).unwrap();
        fs::write(&small, b"keep").unwrap();
        let archive = root.join("退出删除.zip");
        create(
            &archive,
            &[big, small],
            &CreateOptions {
                level: Level::Store,
                ..Default::default()
            },
            &Control::default(),
        )
        .unwrap();
        let before = fs::read(&archive).unwrap();
        let mut ui = run(&archive, terminal);
        focus(&mut ui, "小文件.txt");
        keys(&mut ui, "space delete");
        settle(&mut ui);
        keys(&mut ui, "tab enter tab enter");
        let c = ui.job.as_ref().unwrap().control.clone();
        let first = Instant::now();
        loop {
            let p = c.snapshot();
            if p.stage == "制作同卷临时副本" && p.bytes > 0 {
                c.pause();
            }
            if p.phase == Phase::Paused {
                break;
            }
            assert!(
                first.elapsed() < Duration::from_secs(10),
                "never paused: {p:?}"
            );
            thread::yield_now();
        }
        drop(ui);
        assert_eq!(c.snapshot().phase, Phase::Cancelled);
        assert_eq!(fs::read(&archive).unwrap(), before);
        assert!(!fs::read_dir(&root).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".taba-")
        }));
        eprintln!("drop while paused cancelled and cleaned up (terminal={terminal})");
    }
}

#[test]
fn stress_randomized_delete_cancel_keeps_the_archive_consistent() {
    for round in 0..40u64 {
        let temp = sandbox();
        let root = temp.path().canonicalize().unwrap();
        let keep = root.join("保留.bin");
        let drop = root.join("移除.txt");
        fs::write(&keep, b"keep").unwrap();
        fs::write(&drop, b"drop").unwrap();
        let archive = root.join("压力.zip");
        create(
            &archive,
            &[keep, drop],
            &CreateOptions::default(),
            &Control::default(),
        )
        .unwrap();
        let before = fs::read(&archive).unwrap();
        let mut ui = run(&archive, true);
        focus(&mut ui, "移除.txt");
        keys(&mut ui, "space delete");
        settle(&mut ui);
        keys(&mut ui, "tab enter tab enter");
        let c = ui.job.as_ref().unwrap().control.clone();
        // Cancel at a randomized point inside the delete.
        let mut state = round.wrapping_mul(0x9E3779B97F4A7C15) | 1;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let spins = next() % 400;
        for _ in 0..spins {
            if next() % 3 == 0 {
                std::thread::yield_now();
            }
        }
        c.cancel();
        settle(&mut ui);
        let phase = c.snapshot().phase;
        let after = fs::read(&archive).unwrap();
        let listed = list(&archive, None, &Control::default()).unwrap();
        let has_drop = listed.entries.iter().any(|e| e.path == "移除.txt");
        // Either the delete was cancelled before the swap (source unchanged) or
        // it completed (entry gone). Never a broken or half-written package.
        if phase == Phase::Cancelled {
            assert_eq!(after, before, "round {round}: cancelled but source changed");
            assert!(has_drop, "round {round}: cancelled but entry vanished");
        } else {
            assert_eq!(
                phase,
                Phase::Completed,
                "round {round}: unexpected phase {phase:?}"
            );
            assert!(!has_drop, "round {round}: completed but entry survived");
        }
        assert!(
            !fs::read_dir(&root).unwrap().any(|e| {
                e.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".taba-")
            }),
            "round {round}: staging left behind"
        );
    }
}

#[test]
fn task_answers_distinguish_the_job_from_a_stale_or_live_child_request() {
    let temp = sandbox();
    for terminal in [true, false] {
        for (state, key, stale) in [
            ("password", "p", "queue.password_stale"),
            ("conflict", "v", "queue.conflict_stale"),
        ] {
            let mut ui = run(temp.path(), terminal);
            ui.queue_manager_open = true;
            ui.push(Dialog::named(
                Sheet::Tasks,
                "queue.manager",
                &[Button::Details, Button::Ok],
            ));
            ui.queue_jobs.push(queue_ui::QueueJob {
                job_id: "a".repeat(32),
                status: state.into(),
                request_id: Some("job-token".into()),
                children: vec![queue_ui::QueueChild {
                    id: "1".into(),
                    source: "driver.zip".into(),
                    status: state.into(),
                    request_id: Some("child-token".into()),
                    ..Default::default()
                }],
                ..Default::default()
            });
            ui.queue_sync_dialog();
            keys(&mut ui, key);
            assert_eq!(ui.dialogs.len(), 1);
            assert_eq!(ui.message, "请先选择等待答复的子项");
            assert!(ui.queue_selected().unwrap().child_id.is_none());
            keys(&mut ui, "down");
            ui.queue_jobs[0].children[0].request_id = None;
            ui.queue_sync_dialog();
            keys(&mut ui, key);
            assert_eq!(ui.dialogs.len(), 1);
            assert_eq!(ui.message, ui.language().text(stale));
            ui.queue_jobs[0].children[0].request_id = Some("renewed".into());
            ui.queue_sync_dialog();
            keys(&mut ui, key);
            assert_eq!(ui.dialogs.len(), 2);
            match &ui.dialogs[1].sheet {
                Sheet::QueuePassword { request, .. } if key == "p" => {
                    assert_eq!(request, "renewed")
                }
                Sheet::QueueResolve { request, .. } if key == "v" => assert_eq!(request, "renewed"),
                _ => panic!("wrong prompt for {state}"),
            }
        }
    }
}

#[test]
fn queue_pause_applies_to_active_rows_and_survives_translating_details() {
    let temp = sandbox();
    for terminal in [true, false] {
        let mut ui = run(temp.path(), terminal);
        ui.queue_manager_open = true;
        ui.push(Dialog::named(
            Sheet::Tasks,
            "queue.manager",
            &[Button::Details, Button::Ok],
        ));
        let mut job = queue_ui::QueueJob {
            job_id: "a".repeat(32),
            status: "pausing".into(),
            ..Default::default()
        };
        for (n, state) in ["running", "queued", "password", "conflict", "completed"]
            .iter()
            .enumerate()
        {
            job.children.push(queue_ui::QueueChild {
                id: (n + 1).to_string(),
                status: state.to_string(),
                source: "路径/运行中.7z".into(),
                ..Default::default()
            });
        }
        ui.queue_jobs.push(job);
        ui.queue_sync_dialog();
        assert_eq!(ui.queue_rows[1].status, "pausing");
        ui.queue_jobs[0].status = "paused".into();
        ui.queue_sync_dialog();
        assert_eq!(
            ui.queue_rows
                .iter()
                .map(|r| r.status.as_str())
                .collect::<Vec<_>>(),
            [
                "paused",
                "paused",
                "paused",
                "password",
                "conflict",
                "completed"
            ]
        );
        assert!(ui.dialogs[0].lines[0].starts_with("已暂停"));
        ui.press(Button::Details);
        ui.prefs.language = Language::English;
        ui.queue_sync_dialog();
        assert!(ui.dialogs[0].lines[0].starts_with("Paused"));
        for dialog in &ui.dialogs {
            assert!(
                dialog
                    .lines
                    .iter()
                    .any(|s| s.contains("[1] Paused") && s.contains("路径/运行中.7z"))
            );
        }
        assert_eq!(ui.queue_jobs[0].children[0].status, "running");
    }
}

#[test]
fn task_commands_keep_the_selected_identity_when_countdown_and_sort_order_change() {
    let temp = sandbox();
    for terminal in [true, false] {
        let mut ui = run(temp.path(), terminal);
        ui.queue_manager_open = true;
        ui.push(Dialog::named(
            Sheet::Tasks,
            "queue.manager",
            &[Button::Refresh, Button::Details, Button::Ok],
        ));
        for (index, status) in ["completed", "failed"].into_iter().enumerate() {
            ui.queue_jobs.push(queue_ui::QueueJob {
                job_id: format!("job-{index}"),
                created: index as u64,
                status: status.into(),
                children: vec![queue_ui::QueueChild {
                    id: "1".into(),
                    source: PathBuf::from(format!("sample-{index}.zip")),
                    status: status.into(),
                    ..Default::default()
                }],
                ..Default::default()
            });
        }
        ui.queue_sync_dialog();
        keys(&mut ui, "down");
        let chosen = ui.queue_selected().unwrap();
        assert_eq!(chosen.job_id, "job-1");
        assert_eq!(chosen.child_id.as_deref(), Some("1"));
        ui.queue_completion = Some(queue_ui::QueueCompletion {
            job_id: "job-0".into(),
            action: "notify".into(),
            state: "countdown".into(),
            seconds: 60,
            remaining: Some(42),
        });
        ui.queue_sync_dialog();
        keys(&mut ui, "s");
        let after_sort = ui.queue_selected().unwrap();
        assert_eq!(after_sort.job_id, chosen.job_id);
        assert_eq!(after_sort.child_id, chosen.child_id);
        keys(&mut ui, "a");
        let buttons = &ui.dialogs.last().unwrap().buttons;
        assert!(buttons.contains(&Button::Later));
        assert!(!buttons.contains(&Button::Retry));
        assert!(ui.dialogs.last().unwrap().lines.join(" ").contains("42"));
        ui.queue_completion.as_mut().unwrap().remaining = Some(31);
        ui.queue_sync_dialog();
        let view = ui.dialogs.last().unwrap();
        assert!(view.lines.join(" ").contains("31"));
        assert_eq!(view.button(), Some(Button::Details));
        ui.queue_completion.as_mut().unwrap().state = "cancelled".into();
        ui.queue_sync_dialog();
        assert!(!ui.dialogs.last().unwrap().buttons.contains(&Button::Later));
        ui.press(Button::Details);
        let dialog = ui.dialogs.last().unwrap();
        assert!(dialog.lines.join(" ").contains("sample-1.zip"));
        assert!(!dialog.lines.join(" ").contains("sample-0.zip"));
        ui.press(Button::Ok);
        keys(&mut ui, "home up");
        assert_eq!(ui.queue_selected().unwrap().job_id, "job-0");
        keys(&mut ui, "end down");
        assert_eq!(ui.queue_selected().unwrap().job_id, "job-1");
        ui.queue_completion = None;
        ui.queue_sync_dialog();
        assert_eq!(ui.queue_selected().unwrap().child_id.as_deref(), Some("1"));
        keys(&mut ui, "a escape");
        assert!(ui.queue_manager_open);
        assert!(matches!(ui.dialogs.last().unwrap().sheet, Sheet::Tasks));
        keys(&mut ui, "escape");
        assert!(ui.dialogs.is_empty());
        assert!(!ui.queue_manager_open);
        keys(&mut ui, "m");
        assert_eq!(ui.menu, Some(Menu::Main(0)));
    }
}

#[test]
fn task_recovery_keeps_manual_review_paths_in_the_child_details() {
    let temp = sandbox();
    for terminal in [true, false] {
        let mut ui = run(temp.path(), terminal);
        let mut reply = serde_json::json!({
            "parallelism": 2,
            "jobs": [{
                "job_id": "restored",
                "status": "partial",
                "restored": true,
                "children": [{
                    "id": 1, "status": "partial", "source": "sample.zip",
                    "result": {"completed": 1, "skipped": 1},
                    "verification": {"confirmed": 7, "unresolved": 13, "incomplete": true},
                    "review": ["manual/one.txt", "manual/two.txt"]
                }]
            }]
        });
        ui.queue_jobs = queue_ui::QueueDashboard::from_json(&reply).unwrap().jobs;
        ui.queue_manager_open = true;
        ui.push(Dialog::new(
            Sheet::Tasks,
            "后台任务",
            &[Button::Refresh, Button::Details, Button::Ok],
        ));
        ui.queue_sync_dialog();
        ui.dialogs.last_mut().unwrap().focus_button(Button::Details);
        keys(&mut ui, "down enter");
        let view = ui.dialogs.last().unwrap();
        assert!(
            view.lines
                .iter()
                .any(|line| line.contains("manual/one.txt"))
        );
        assert!(
            view.lines
                .iter()
                .any(|line| line.contains("manual/two.txt"))
        );
        assert!(!view.buttons.contains(&Button::Retry));
        assert!(
            view.lines
                .iter()
                .any(|line| line.contains("7") && line.contains("13"))
        );
        assert!(
            view.messages
                .iter()
                .any(|(_, m)| m.key() == "queue.damaged_log")
        );
        reply["jobs"][0]["children"][0]["review"][1] = serde_json::json!(1);
        assert!(queue_ui::QueueDashboard::from_json(&reply).is_err());
    }
}

#[test]
fn queue_clear_binds_finished_parent_and_defaults_to_cancel() {
    let temp = sandbox();
    for terminal in [true, false] {
        let mut ui = run(temp.path(), terminal);
        ui.queue_manager_open = true;
        ui.push(Dialog::new(
            Sheet::Tasks,
            "后台任务",
            &[Button::Details, Button::Ok],
        ));
        for status in ["running", "password", "conflict", "completed"] {
            ui.queue_jobs = vec![queue_ui::QueueJob {
                job_id: "original".into(),
                status: status.into(),
                children: vec![queue_ui::QueueChild {
                    id: "1".into(),
                    status: status.into(),
                    ..Default::default()
                }],
                ..Default::default()
            }];
            ui.queue_sync_dialog();
            ui.dialogs.last_mut().unwrap().chosen = 1;
            ui.press(Button::Details);
            assert!(
                !ui.dialogs
                    .last()
                    .unwrap()
                    .buttons
                    .contains(&Button::ClearRecord)
            );
            ui.press(Button::Ok);
            ui.dialogs.last_mut().unwrap().chosen = 0;
            ui.press(Button::Details);
            assert_eq!(
                ui.dialogs
                    .last()
                    .unwrap()
                    .buttons
                    .contains(&Button::ClearRecord),
                status == "completed"
            );
            if status == "completed" {
                ui.queue_jobs[0].job_id = "another".into();
                ui.press(Button::ClearRecord);
                let d = ui.dialogs.last().unwrap();
                assert!(matches!(&d.sheet,Sheet::QueueClear{job} if job=="original"));
                assert_eq!(d.button(), Some(Button::Close));
                ui.press(Button::Close);
                assert!(matches!(
                    ui.dialogs.last().unwrap().sheet,
                    Sheet::QueueDetails { .. }
                ));
            }
            ui.press(Button::Ok);
        }
        ui.close_dialog();
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn help_identifies_linux_on_both_surfaces() {
    for terminal in [true, false] {
        let header = InputCounts::default().header(terminal, true, Language::Chinese);
        assert!(header[0].ends_with("Linux x64"));
    }
}

#[test]
fn rar_menu_remains_interactive_before_reply() {
    let dir = sandbox();
    fs::write(dir.path().join("慢.rar"), b"Rar!\x1a\x07\x01\0").unwrap();
    for terminal in [false, true] {
        let mut ui = run(dir.path(), terminal);
        focus(&mut ui, "慢.rar");
        ui.reset_rar();
        let (release, wait) = mpsc::channel();
        let (started, ready) = mpsc::channel();
        ui.spawn_rar(move |_| {
            started.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            (serde_json::json!({"available":true,"repair":true}), None)
        });
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut times = Vec::new();
        for _ in 0..30 {
            let start = Instant::now();
            ui.select_menu(Menu::Context, 1, 1);
            let _scene = frame(&mut ui);
            times.push(start.elapsed().as_micros());
            assert!(ui.menu.is_some());
            assert!(ui.reason(Cmd::Repair).is_some());
            ui.key("down", false);
            assert_ne!(ui.menu_item, 0);
            ui.key("escape", false);
            assert!(ui.menu.is_none());
            assert!(ui.rar_pending.is_some());
        }
        let cold = times[0];
        times.sort();
        println!(
            "terminal={terminal} menu_us cold={cold} p50={} p95={} max={}",
            times[14], times[28], times[29]
        );
        ui.select_menu(Menu::Context, 1, 1);
        ui.key("down", false);
        let frozen = (ui.menu_snapshot.clone(), ui.menu_at, ui.menu_item);
        release.send(()).unwrap();
        let start = Instant::now();
        while ui.rar_pending.is_some() {
            ui.poll();
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::yield_now();
        }
        assert!(ui.reason(Cmd::Repair).is_none());
        let _ = frame(&mut ui);
        assert_eq!(ui.menu, Some(Menu::Context));
        assert_eq!(frozen, (ui.menu_snapshot.clone(), ui.menu_at, ui.menu_item));
        assert!(!ui.menu_snapshot.contains(&Cmd::Repair));
        ui.key("escape", false);
        ui.select_menu(Menu::Context, 1, 1);
        assert!(ui.menu_snapshot.contains(&Cmd::Repair));
        let index = ui
            .menu_snapshot
            .iter()
            .position(|v| *v == Cmd::Repair)
            .unwrap();
        ui.menu_item = index;
        fs::write(dir.path().join("慢.rar"), b"changed").unwrap();
        ui.key("enter", false);
        wait_for_preflight(&mut ui);
        assert!(ui.dialogs.is_empty());
        assert!(ui.message.contains("已变化"));
        fs::write(dir.path().join("慢.rar"), b"Rar!\x1a\x07\x01\0").unwrap();
        assert!(ui.menu.is_none());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn delayed_rev_suggestion_respects_user_edits_and_dismissal() {
    let root = sandbox();
    let path = root.path().join("Archive.part1.rev");
    fs::write(&path, b"Rar!\x1aRev").unwrap();
    for terminal in [true, false] {
        let mut ui = run(root.path(), terminal);
        focus(&mut ui, "Archive.part1.rev");
        ui.reset_rar();
        ui.rar_probe = Some(serde_json::json!({"reconstruct_one":true}));
        ui.execute(Cmd::Repair);
        assert_eq!(ui.dialogs[0].get("output"), "");
        let (tx, rx) = mpsc::channel();
        ui.dialogs[0].suggestion = Some(Suggestion(Control::default(), rx));
        ui.editor().unwrap().insert("manual.rar");
        tx.send(Ok(RecoveryHint {
            target: Some(path.with_file_name("Archive.part2.rar")),
            plan: None,
        }))
        .unwrap();
        ui.poll();
        assert_eq!(ui.dialogs[0].get("output"), "manual.rar");
        ui.close_dialog();
        ui.execute(Cmd::Repair);
        ui.close_dialog();
        ui.poll();
        assert!(ui.dialogs.is_empty());
    }
}

#[test]
fn appearance_compatibility_and_independent_writers() {
    let path = sandbox();
    let config = path.path().join("settings.json");
    fs::write(
        &config,
        r#"{"theme":"future","language":"unknown","widths":[42,14,16,21,14,11]}"#,
    )
    .unwrap();
    let mut a = Preferences::read(&config).unwrap().0;
    assert_eq!(a.theme, ThemeChoice::System);
    assert_eq!(a.language, Language::System);
    let mut b = a.clone();
    a.language = Language::English;
    a.theme = ThemeChoice::Dark;
    b.terminal_theme = ThemeChoice::Light;
    for (prefs, terminal) in [(&a, false), (&b, true)] {
        prefs
            .save_at(
                &config,
                SaveGroup::Appearance {
                    terminal,
                    theme: true,
                    language: !terminal,
                },
            )
            .unwrap();
    }
    let prefs = Preferences::read(&config).unwrap().0;
    assert_eq!(prefs.widths[0], 42);
    assert_eq!(prefs.language, Language::English);
    assert_eq!(prefs.theme, ThemeChoice::Dark);
    assert_eq!(prefs.terminal_theme, ThemeChoice::Light);
    assert!(prefs.theme.dark(false));
    assert!(!prefs.terminal_theme.dark(true));
}
#[test]
fn english_view_keeps_selected_archive_names_and_form_input() {
    let root = sandbox();
    for terminal in [true, false] {
        let mut ui = x64(root.path(), terminal);
        keys(&mut ui, "space down space f6");
        let marked = ui.browser.pos.marked.clone();
        ui.dialogs[0].set("path", "文件/设置/输出".to_owned());
        ui.prefs.language = Language::English;
        let screen = frame(&mut ui);
        assert!(screen.tiles.iter().any(|t| t.text.contains("Destination")));
        assert!(
            screen
                .tiles
                .iter()
                .any(|t| t.text.contains("Selected items"))
        );
        assert_eq!(ui.dialogs[0].get("path"), "文件/设置/输出");
        assert_eq!(ui.browser.pos.marked, marked);
        ui.close_dialog();
        ui.select_menu(Menu::Context, 10, 8);
        let screen = frame(&mut ui);
        assert!(screen.tiles.iter().any(|t| t.text.contains("Extract (2)")));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn integrity_dialog_switches_title_without_changing_source_or_selection() {
    let root = sandbox();
    for terminal in [false, true] {
        let mut ui = x64(root.path(), terminal);
        keys(&mut ui, "space down space f7");
        let id = ui.dialogs[0].token;
        for (lang, label) in [
            (Language::English, "Test archive"),
            (Language::Chinese, "完整性测试"),
        ] {
            ui.prefs.language = lang;
            let scene = frame(&mut ui);
            assert!(
                scene
                    .tiles
                    .iter()
                    .any(|t| t.role == Role::Title && t.text.trim() == label)
            );
            assert_eq!(ui.dialogs[0].token, id);
            assert!(
                matches!(&ui.dialogs[0].sheet, Sheet::Test { source } if *source == root.path().join("打印机驱动.zip"))
            );
            assert_eq!(ui.browser.pos.marked.len(), 2);
        }
    }
}

#[test]
fn menu_rejects_replaced_sources_and_changed_selection_before_release() {
    for terminal in [false, true] {
        for change_selection in [false, true] {
            let dir = sandbox();
            let mut ui = run(dir.path(), terminal);
            focus(&mut ui, "打印机驱动.zip");
            ui.browser.toggle(ui.browser.pos.cursor);
            focus(&mut ui, "说明.txt");
            ui.browser.toggle(ui.browser.pos.cursor);
            ui.select_menu(Menu::Context, 9, 4);
            let index = ui
                .menu_snapshot
                .iter()
                .position(|v| *v == Cmd::Add)
                .unwrap();
            let scene = frame(&mut ui);
            let (x, y) = point(&scene, &Target::MenuItem(index));
            ui.pointer(&scene, x, y, Pointer::Left, Mods::default());
            if change_selection {
                ui.browser.clear_marks();
            } else {
                fs::write(dir.path().join("打印机驱动.zip"), b"replaced").unwrap();
            }
            ui.pointer(&scene, x, y, Pointer::Up, Mods::default());
            wait_for_preflight(&mut ui);
            assert!(ui.dialogs.is_empty() && !ui.busy() && ui.menu.is_none());
            assert!(ui.message.contains("已变化"), "{}", ui.message);
        }
    }
}

#[test]
fn settings_search_preserves_draft_and_reports_no_match() {
    for terminal in [false, true] {
        let root = sandbox();
        let mut ui = run(root.path(), terminal);
        ui.execute(Cmd::Settings);
        let d = ui.dialogs.last_mut().unwrap();
        d.set("rar", "unsaved");
        d.set("settings_query", "no-such-field");
        ui.press(Button::Ok);
        let d = ui.dialogs.last_mut().unwrap();
        assert!(!d.error.is_empty());
        d.set("settings_query", "语言");
        ui.press(Button::Ok);
        let d = ui.dialogs.last().unwrap();
        assert_eq!(d.fields[d.focus].id, "language");
        assert_eq!(d.get("rar"), "unsaved");
        assert!(ui.prefs.rar_engine.is_none());
    }
}

#[test]
fn appearance_preview_does_not_commit_settings_or_discard_draft_fields() {
    for terminal in [true, false] {
        let dir = sandbox();
        let mut ui = run(dir.path(), terminal);
        *ui.prefs.theme_mut(terminal) = ThemeChoice::Light;
        ui.execute(Cmd::Settings);
        let d = ui.dialogs.last_mut().unwrap();
        d.set("rar", "/opt/测试/rar");
        let focus = d.focus;
        keys(&mut ui, "f11 f12");
        assert_eq!(ui.theme(), ThemeChoice::Dark);
        assert_eq!(ui.language(), Language::English);
        assert_eq!(ui.prefs.language, Language::Chinese);
        let scene = frame(&mut ui);
        assert!(scene.tiles.iter().any(|t| t.text.contains("Theme")));
        let d = ui.dialogs.last().unwrap();
        assert_eq!(d.get("rar"), "/opt/测试/rar");
        assert_eq!(d.focus, focus);
        ui.key("escape", false);
        assert_eq!(ui.theme(), ThemeChoice::Light);
        assert_eq!(ui.language(), Language::Chinese);
    }
}

#[test]
fn long_source_is_reflowed_without_changing_the_extraction_scope() {
    let dir = sandbox();
    for terminal in [true, false] {
        let mut ui = x64(dir.path(), terminal);
        keys(&mut ui, "space down space f6");
        let long = format!("/{}驱动.zip", "中文e\u{301} printer driver/".repeat(6));
        ui.dialogs[0].lines[0].clone_from(&long);
        ui.prefs.language = Language::English;
        let scene = if terminal {
            frame(&mut ui)
        } else {
            Scene::build(&mut ui, 540, 480)
        };
        assert_eq!(ui.dialogs[0].lines[0], long);
        assert!(scene.tiles.iter().all(|t| !t.text.contains("起点 /")));
        let text = scene
            .tiles
            .iter()
            .filter(|t| t.role == Role::Text)
            .map(|t| t.text.as_str())
            .collect::<String>();
        assert!(text.contains(&long));
        assert_eq!(text.matches("Base /Drivers/x64").count(), 1);
        assert!(text.contains("2 entries"));
        assert!(scene.tiles.iter().all(|t| !t.text.starts_with('\u{301}')));
    }
}

#[test]
fn translating_live_dialogs_keeps_data_and_requested_archive_actions() {
    let dir = sandbox();
    for terminal in [true, false] {
        let mut ui = x64(dir.path(), terminal);
        ui.execute(Cmd::Info);
        let visible = |ui: &mut Ui| {
            frame(ui)
                .tiles
                .iter()
                .filter(|t| t.role == Role::Text)
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert!(visible(&mut ui).contains("原始大小"));
        let id = ui.dialogs[0].token;
        ui.prefs.language = Language::English;
        let info = visible(&mut ui);
        assert!(
            info.contains("Uncompressed")
                && info.contains("Names encrypted")
                && info.contains("1 volume"),
            "{info}"
        );
        assert_eq!(ui.dialogs[0].token, id);
        keys(&mut ui, "escape space");
        ui.execute(Cmd::Delete);
        settle(&mut ui);
        assert!(visible(&mut ui).contains("Disk files stay intact"));
        assert_eq!(ui.dialogs[0].button(), Some(Button::Close));
        click(&mut ui, Target::Button(Button::Confirm));
        assert!(visible(&mut ui).contains("Remove 1 entry?"));
        assert_eq!(ui.dialogs[1].button(), Some(Button::Close));
        ui.prefs.language = Language::Chinese;
        assert!(visible(&mut ui).contains("确认移除 1 个条目"));
        keys(&mut ui, "escape escape");
        assert_eq!(ui.browser.pos.marked.len(), 1);
        let mut d = Dialog::new(Sheet::Conflict, "文件冲突", &[Button::Close]);
        d.message(Message::new(
            "task.file_info",
            [(
                "description",
                Argument::Collision(CollisionInfo::Folder("–".into())),
            )],
        ));
        for path in ["删除", "资料  ·  添加/{count}"] {
            d.message(Message::new(
                "task.existing",
                [("path", Argument::Raw(path.into()))],
            ));
        }
        ui.push(d);
        ui.prefs.language = Language::English;
        let conflict = visible(&mut ui);
        assert!(conflict.contains("Folder  –"));
        assert_eq!(
            CollisionInfo::Text("文件夹  –".into()).render(Language::English),
            "文件夹  –"
        );
        assert!(
            conflict.contains("Existing  删除") && conflict.contains("资料  ·  添加/{count}"),
            "{conflict}"
        );
    }
}

#[test]
fn inline_validation_marks_only_the_invalid_field_in_both_languages() {
    let dir = sandbox();
    for terminal in [false, true] {
        let mut ui = run(dir.path(), terminal);
        focus(&mut ui, "打印机驱动.zip");
        ui.execute(Cmd::Add);
        assert_eq!(ui.dialogs[0].get("name"), "打印机驱动.zip.zip");
        assert!(!frame(&mut ui).tiles.iter().any(|t| t.role == Role::Error));
        // The safe suggestion no longer collides. Enter the source name to
        // exercise the same overwrite guard as a user editing the field.
        ui.dialogs[0].set("name", "打印机驱动.zip");
        ui.changed();
        for (language, name) in [
            (Language::Chinese, "文件名"),
            (Language::English, "File name"),
        ] {
            ui.prefs.language = language;
            let scene = frame(&mut ui);
            assert!(scene.tiles.iter().any(|t| t.target == Target::Field(0)
                && t.role == Role::Error
                && t.text.contains(name)));
            assert!(
                scene
                    .tiles
                    .iter()
                    .all(|t| t.target != Target::Field(1) || t.role != Role::Error)
            );
        }
        ui.dialogs[0].set("name", "Print-{items}.zip");
        ui.changed();
        assert!(!frame(&mut ui).tiles.iter().any(|t| t.role == Role::Error));
        keys(&mut ui, "escape");
        ui.execute(Cmd::Settings);
        ui.dialogs[0].set("rar", "relative/location");
        ui.press(Button::Ok);
        assert_eq!(ui.dialogs[0].get("rar"), "relative/location");
        assert!(
            frame(&mut ui)
                .tiles
                .iter()
                .any(|t| t.role == Role::Error && t.text.contains("RAR path"))
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn repair_rechecks_source_and_does_not_discard_an_occupied_destination() {
    let root = sandbox();
    let source = root.path().join("Archive.part1.rev");
    let occupied = root.path().join("Archive.part2.rar");
    fs::write(&occupied, b"old").unwrap();
    for terminal in [true, false] {
        fs::write(&source, b"Rar!\x1aRev").unwrap();
        let mut ui = run(root.path(), terminal);
        focus(&mut ui, "Archive.part1.rev");
        ui.reset_rar();
        ui.rar_probe = Some(serde_json::json!({"reconstruct_one":true}));
        ui.execute(Cmd::Repair);
        let start = Instant::now();
        while ui.dialogs[0].suggestion.is_some() {
            ui.poll();
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::yield_now();
        }
        assert!(
            frame(&mut ui)
                .tiles
                .iter()
                .any(|v| v.text.contains("未确认唯一"))
        );
        ui.dialogs[0].set("output", occupied.display().to_string());
        ui.changed();
        ui.press(Button::Ok);
        settle(&mut ui);
        assert!(!ui.busy());
        let d = &ui.dialogs[0];
        assert!(d.error.contains("目标已存在"));
        assert_eq!(d.get("output"), occupied.display().to_string());
        assert_eq!(fs::read(&occupied).unwrap(), b"old");
        let other = root.path().join("Archive.part3.rar");
        ui.dialogs[0].set("output", other.display().to_string());
        ui.changed();
        fs::write(&source, b"externally changed").unwrap();
        ui.press(Button::Ok);
        settle(&mut ui);
        assert!(ui.dialogs[0].error.contains("已变化"));
        assert_eq!(ui.dialogs[0].get("output"), other.display().to_string());
        assert!(!other.exists() && !ui.busy());
        ui.close_dialog();
    }
}

#[test]
fn translated_main_menus_own_their_full_hit_range() {
    let dir = sandbox();
    for terminal in [false, true] {
        let mut ui = run(dir.path(), terminal);
        for lang in [Language::English, Language::Chinese] {
            ui.prefs.language = lang;
            let bar = frame(&mut ui);
            let mut right = 0;
            for i in 0..MENUS.len() {
                let title = bar
                    .tiles
                    .iter()
                    .find(|t| t.target == Target::Menu(i))
                    .unwrap();
                let a = title.area;
                assert!(a.x >= right);
                right = a.x + a.w;
                assert_eq!(bar.hit(right - 1, a.y), Target::Menu(i));
                if lang == Language::English && i == 1 {
                    assert_eq!(title.text, "Commands");
                }
                click(&mut ui, Target::Menu(i));
                let popup = frame(&mut ui);
                let first = popup
                    .tiles
                    .iter()
                    .find(|t| t.target == Target::MenuItem(0))
                    .unwrap()
                    .area;
                assert_eq!(first.x, a.x.min(popup.w - first.w));
                assert_eq!(first.y, a.y + a.h);
                assert_eq!(popup.hit(first.x, first.y), Target::MenuItem(0));
                ui.key("escape", false);
            }
        }
    }
}

#[test]
fn menu_preflight_is_cancellable_and_never_follows_a_late_cursor() {
    let dir = sandbox();
    for terminal in [false, true] {
        let mut ui = run(dir.path(), terminal);
        ui.browser.mark_all(false);
        ui.select_menu(Menu::Context, 0, 0);
        ui.menu_item = ui
            .menu_snapshot
            .iter()
            .position(|&v| v == Cmd::Add)
            .unwrap();
        ui.key("enter", false);
        assert!(ui.is_loading() && ui.menu.is_none() && ui.dialogs.is_empty());
        assert!(!ui.message.is_empty());
        ui.key("escape", false);
        assert!(!ui.is_loading());
        ui.browser.clear_marks();
        focus(&mut ui, "说明.txt");
        settle(&mut ui);
        assert!(ui.dialogs.is_empty());
        ui.browser.mark_all(false);
        ui.select_menu(Menu::Context, 0, 0);
        ui.menu_item = ui
            .menu_snapshot
            .iter()
            .position(|&v| v == Cmd::Add)
            .unwrap();
        ui.key("enter", false);
        ui.browser.clear_marks();
        settle(&mut ui);
        assert!(ui.dialogs.is_empty() && ui.message.contains("已变化"));
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "creates 100k synthetic files, run separately in release mode"]
fn measure_listing_and_menu() {
    fs::create_dir_all("../../qa").unwrap();
    let tid = fs::read_link("/proc/thread-self").unwrap();
    println!(
        "MENU_CONTROLLER {}",
        tid.file_name().unwrap().to_str().unwrap()
    );
    let dir = tempfile::tempdir_in("../../qa").unwrap();
    let mut generated = 0;
    let iterations = std::env::var("TABA_BENCH_ROUNDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    for n in [1, 1000, 10000, 100000] {
        for index in generated..n {
            fs::File::create_new(dir.path().join(format!("synthetic-{index:06}"))).unwrap();
        }
        generated = n;
        for round in 0..iterations {
            let start = Instant::now();
            let mut ui = Ui::new(
                dir.path(),
                true,
                Preferences {
                    language: Language::Chinese,
                    ..Preferences::default()
                },
            );
            let mut longest_tick = start.elapsed().as_micros();
            loop {
                let tick = Instant::now();
                ui.poll();
                if !ui.is_loading() && !ui.busy() && !ui.mapping_pending() {
                    ui.prefs.last = ui.last_open.clone();
                    assert_eq!(ui.browser.count(), n);
                    let _ = frame(&mut ui);
                    longest_tick = longest_tick.max(tick.elapsed().as_micros());
                    break;
                }
                longest_tick = longest_tick.max(tick.elapsed().as_micros());
                assert!(start.elapsed() < Duration::from_secs(60));
                thread::sleep(Duration::from_millis(1));
            }
            let opened = start.elapsed().as_micros();
            let mark = Instant::now();
            ui.key("ctrl-a", false);
            let _ = frame(&mut ui);
            assert_eq!(ui.browser.pos.marked.len(), n);
            let marked = mark.elapsed().as_micros();
            let menu = Instant::now();
            ui.select_menu(Menu::Context, 0, 0);
            let _ = frame(&mut ui);
            let right = menu.elapsed().as_micros();
            let index = ui
                .menu_snapshot
                .iter()
                .position(|&v| v == Cmd::Add)
                .unwrap();
            ui.menu_item = index;
            let command = Instant::now();
            ui.key("enter", false);
            let _ = frame(&mut ui);
            let first = command.elapsed().as_micros();
            let mut longest = first;
            while ui.is_loading() {
                thread::sleep(Duration::from_millis(1));
                let tick = Instant::now();
                if ui.poll() {
                    let _ = frame(&mut ui);
                }
                longest = longest.max(tick.elapsed().as_micros());
                assert!(command.elapsed() < Duration::from_secs(60));
            }
            let verified = command.elapsed().as_micros();
            assert!(matches!(&ui.dialogs[0].sheet, Sheet::Add{sources} if sources.len()==n));
            ui.close_dialog();
            ui.select_menu(Menu::Context, 0, 0);
            ui.menu_item = index;
            let cancel = Instant::now();
            ui.key("enter", false);
            ui.key("escape", false);
            let _ = frame(&mut ui);
            let cancelled = cancel.elapsed().as_micros();
            assert!(ui.dialogs.is_empty() && !ui.is_loading());
            let status = fs::read_to_string("/proc/self/status").unwrap();
            let kib = |label: &str| {
                status
                    .lines()
                    .find(|s| s.starts_with(label))
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
            };
            let rss = kib("VmRSS:");
            let peak = kib("VmHWM:");
            longest_tick = longest_tick
                .max(marked)
                .max(right)
                .max(longest)
                .max(cancelled);
            println!(
                "METRIC {n} {round} {opened} {marked} {right} {first} {verified} {cancelled} {longest} {rss} {longest_tick} {peak}"
            );
        }
    }
}

#[test]
fn pending_stat_does_not_block_frame_cancel_or_other_navigation() {
    let dir = sandbox();
    for terminal in [false, true] {
        let mut ui = run(dir.path(), terminal);
        let (start, started) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        ui.source_gate = Some((start, gate));
        ui.browser.mark_all(false);
        ui.select_menu(Menu::Context, 0, 0);
        ui.menu_item = ui
            .menu_snapshot
            .iter()
            .position(|cmd| *cmd == Cmd::Add)
            .unwrap();
        ui.key("enter", false);
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            frame(&mut ui)
                .tiles
                .iter()
                .any(|t| t.text.contains("核对来源"))
        );
        ui.key("escape", false);
        assert!(ui.preflight.is_none() && ui.dialogs.is_empty());
        ui.navigate(
            Place::disk(dir.path().join("素材")).into(),
            Travel::Visit,
            None,
        );
        settle(&mut ui);
        assert!(ui.browser.place().source.ends_with("素材"));
        assert!(!ui.source_readers[0].is_finished());
        release.send(()).unwrap();
        ui.source_readers.pop().unwrap().join().unwrap();
        assert!(!frame(&mut ui).tiles.is_empty());
        assert!(ui.dialogs.is_empty() && !ui.busy());
    }
}

#[test]
fn keyboard_add_rejects_replaced_member_after_form_opens() {
    for terminal in [false, true] {
        let root = sandbox();
        let mut ui = run(root.path(), terminal);
        focus(&mut ui, "说明.txt");
        ui.key("f2", false);
        ui.dialogs[0].set("name", "bound.zip");
        fs::write(root.path().join("说明.txt"), b"replacement").unwrap();
        ui.press(Button::Ok);
        settle(&mut ui);
        assert!(!root.path().join("bound.zip").exists());
        assert!(ui.dialogs[0].lines.iter().any(|s| s.contains("说明.txt")));
    }
}

#[test]
fn settings_failure_keeps_initial_preferences_and_retryable_preview() {
    let root = sandbox();
    let file = Preferences::write_path();
    fs::write(&file, b"broken").unwrap();
    for terminal in [false, true] {
        let mut ui = run(root.path(), terminal);
        ui.execute(Cmd::Settings);
        let d = ui.dialogs.last_mut().unwrap();
        d.set(
            "rar",
            std::path::absolute(root.path().join("new-engine"))
                .unwrap()
                .display()
                .to_string(),
        );
        keys(&mut ui, "f11 f12");
        ui.press(Button::Ok);
        settle(&mut ui);
        assert_eq!(ui.prefs.language, Language::Chinese);
        assert_eq!(ui.prefs.theme_for(terminal), ThemeChoice::System);
        assert!(ui.prefs.rar_engine.is_none());
        assert_eq!(ui.language(), Language::English);
        assert_eq!(ui.theme(), ThemeChoice::Light);
        assert!(!ui.dialogs[0].error.is_empty());
        assert!(ui.dialogs[0].get("rar").ends_with("new-engine"));
        ui.key("escape", false);
        assert_eq!(ui.language(), Language::Chinese);
        assert_eq!(ui.theme(), ThemeChoice::System);
        assert_eq!(fs::read(&file).unwrap(), b"broken");
    }
}

#[test]
fn changing_a_preset_and_appearance_is_one_settings_edit() {
    let root = sandbox();
    let mut ui = run(root.path(), false);
    ui.prefs
        .add_preset(Preset {
            name: "before".into(),
            ..Default::default()
        })
        .unwrap();
    let file = Preferences::write_path();
    fs::write(&file, serde_json::to_vec(&ui.prefs).unwrap()).unwrap();
    ui.execute(Cmd::Settings);
    let d = ui.dialogs.last_mut().unwrap();
    if let Value::Option(_, n) = &mut d.fields[3].value {
        *n = 1;
    }
    d.set("preset_name", "after");
    keys(&mut ui, "f11 f12");
    ui.press(Button::Ok);
    settle(&mut ui);
    let p = Preferences::read(&file).unwrap().0;
    assert_eq!(p.presets[0].name, "after");
    assert_eq!(p.theme, ThemeChoice::Light);
    assert_eq!(p.language, Language::English);
    assert!(ui.dialogs.is_empty());
}

#[test]
fn opaque_names_diagnostics_and_live_fields_are_never_translated() {
    let dir = sandbox();
    let names = [
        "刷新",
        "取消",
        "{name} · 目标空间不足 (条目 #41)",
        "cmd.Add",
        "未知的压缩格式：{path}",
    ];
    for name in &names[..4] {
        fs::write(dir.path().join(name), b"raw").unwrap();
    }
    for terminal in [true, false] {
        let mut ui = run(dir.path(), terminal);
        ui.prefs.language = Language::English;
        let snapshot = frame(&mut ui);
        for name in &names[..4] {
            assert!(
                snapshot.tiles.iter().any(|t| t.text.contains(name)),
                "{name}"
            );
        }
        let mut d = Dialog::named(Sheet::Message, "form.info", &[Button::Ok]);
        for name in names {
            d.lines.push(name.into());
            d.message(Message::error(Error::new(Code::Io, name)));
            d.message(Message::pair("task.created", name));
        }
        for lang in [Language::English, Language::Chinese, Language::English] {
            for (i, line) in d.lines.iter().enumerate() {
                let shown = localized_line(lang, &d, i, line);
                if i % 3 == 2 {
                    assert!(shown.ends_with(names[i / 3]));
                } else {
                    assert_eq!(shown, names[i / 3]);
                }
            }
        }
        let raw_preset = Field::choice(
            "preset",
            "settings.preset_title",
            ["form.custom", "cmd.Add"],
            1,
        );
        assert_eq!(
            raw_preset.choice_label(Language::English, 1, "cmd.Add"),
            "cmd.Add"
        );
        let raw_member = Field::choice("member", "kind.archive", ["cmd.Refresh"], 0);
        assert_eq!(
            raw_member.choice_label(Language::English, 0, "cmd.Refresh"),
            "cmd.Refresh"
        );
        ui.execute(Cmd::Settings);
        ui.dialogs.last_mut().unwrap().set("rar", names[2]);
        for _ in 0..3 {
            ui.key("f12", false);
            frame(&mut ui);
            assert_eq!(ui.dialogs.last().unwrap().get("rar"), names[2]);
        }
        ui.close_dialog();
    }
}

#[test]
fn nested_navigation_tracks_full_names_and_restores_every_parent() {
    use Cmd::*;
    let root = sandbox();
    let path = root.path().join("outer.zip");
    let pack = root.path().join("素材/inner.bin");
    let inner = root.path().join("素材/inner.zip");
    fs::copy(root.path().join("打印机驱动.zip"), &pack).unwrap();
    fs::copy(&pack, &inner).unwrap();
    fs::write(root.path().join("素材/damaged.zip"), b"PK").unwrap();
    for n in 0..32 {
        fs::write(root.path().join(format!("素材/{n}.txt")), b"example").unwrap();
    }
    create(
        &path,
        &[root.path().join("素材")],
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    for terminal in [true, false] {
        let mut ui = run(&path, terminal);
        focus(&mut ui, "素材");
        ui.execute(Enter);
        settle(&mut ui);
        focus(&mut ui, "素材/inner.zip");
        ui.execute(Select);
        ui.page = 5;
        ui.browser.ensure_visible(ui.page);
        let top = ui.browser.pos.top;
        let sort = ui.browser.view.sort;
        ui.execute(Enter);
        settle(&mut ui);
        let nested = ui.browser.archive().unwrap().clone();
        assert_eq!(nested.chain[0].path, "素材/inner.zip");
        assert_eq!(nested.path, normal(&path).unwrap());
        assert!(ui.browser.address().ends_with(" » \\素材\\inner.zip » \\"));
        assert_eq!(
            &Place::parse(&ui.browser.address(), root.path()).unwrap(),
            ui.browser.place()
        );
        assert!(ui.reason(Delete).is_some());
        ui.execute(Extract);
        assert_eq!(ui.dialogs.last().unwrap().lines[0], nested.logical_name());
        assert!(
            !ui.dialogs
                .last()
                .unwrap()
                .fields
                .iter()
                .any(|f| f.id == "background")
        );
        ui.press(Button::Close);
        ui.prefs.sort.reverse = !sort.reverse;
        ui.navigate(ui.browser.view.location.clone(), Travel::Refresh, None);
        settle(&mut ui);
        ui.execute(Up);
        settle(&mut ui);
        assert_eq!(ui.browser.view.sort, sort);
        assert_eq!(ui.browser.row().unwrap().id, "素材/inner.zip");
        assert_eq!(ui.browser.pos.top, top);
        assert!(ui.browser.pos.marked.contains("素材/inner.zip"));
        ui.execute(Back);
        settle(&mut ui);
        assert_eq!(ui.browser.archive().unwrap().chain, nested.chain);
        assert_ne!(ui.browser.view.sort, sort);
        ui.execute(Refresh);
        settle(&mut ui);
        assert_eq!(ui.browser.archive().unwrap().chain, nested.chain);
        ui.execute(Next);
        settle(&mut ui);
        focus(&mut ui, "素材/inner.bin");
        ui.execute(OpenArchive);
        settle(&mut ui);
        assert_eq!(
            ui.browser.archive().unwrap().chain[0].path,
            "素材/inner.bin"
        );
        ui.execute(Up);
        settle(&mut ui);
        focus(&mut ui, "素材/damaged.zip");
        ui.execute(Enter);
        settle(&mut ui);
        assert!(ui.browser.place().chain.is_empty());
        assert_eq!(ui.browser.row().unwrap().id, "素材/damaged.zip");
        // An outstanding reader still owns its stage after navigating out.
        test(&nested, None, &Control::default()).unwrap();
    }
}

#[test]
fn clipboard_send_failure_keeps_the_offer_and_ignores_late_results() {
    let sandbox = sandbox();
    let mut ui = x64(sandbox.path(), false);
    let archive = ui.browser.archive().unwrap().clone();
    let offer = |serial| transfers::Event::Ready {
        archive: archive.clone(),
        scope: Arc::new(Selection {
            base: "Drivers/x64".into(),
            entries: vec!["说明.txt".into()],
        }),
        host: None,
        kind: SendKind::Clipboard,
        serial,
        data: None,
    };
    let (first, second) = (41, 42);
    ui.transfer_event(offer(first));
    assert!(ui.has_session_files());
    ui.transfer_event(offer(second));
    let status = ui.message.clone();
    ui.offer_send_failed(first, Error::option("transfer.pipe"));
    assert_eq!(ui.message, status);
    ui.offer_send_failed(second, Error::option("transfer.pipe"));
    assert_eq!(ui.message, Language::Chinese.text("transfer.pipe"));
    assert!(ui.has_session_files());
    ui.offer_ended(second, false);
    let released = ui.message.clone();
    ui.offer_send_failed(second, Error::option("transfer.pipe"));
    assert_eq!(ui.message, released);
    assert!(!ui.has_session_files());
}

#[test]
fn file_commands_preserve_text_input_and_reject_late_or_replaced_sources() {
    for terminal in [true, false] {
        let sandbox = sandbox();
        let mut ui = x64(sandbox.path(), terminal);
        focus(&mut ui, "Drivers/x64/说明.txt");
        keys(&mut ui, "ctrl-l ctrl-a ctrl-c ctrl-v");
        assert_eq!(ui.focus, Focus::Address);
        assert!(!ui.has_session_files() && !ui.busy());
        keys(&mut ui, "end ctrl-c");
        assert!(!ui.exit && ui.dialogs.is_empty() && !ui.has_session_files());
        keys(&mut ui, "escape ctrl-c");
        settle(&mut ui);
        assert!(ui.has_session_files());
        assert!(!ui.exit);
        ui.navigate(
            Place::disk(sandbox.path().join("输出")).into(),
            Travel::Visit,
            None,
        );
        settle(&mut ui);
        keys(&mut ui, "ctrl-v");
        settle(&mut ui);
        assert!(matches!(ui.review().unwrap(),Review::Extract{request,..}
            if request.selection.base=="Drivers/x64" && request.selection.entries==["说明.txt"]));
        keys(&mut ui, "escape");
        if terminal {
            continue;
        }
        ui.enable_file_transfers();
        keys(&mut ui, "ctrl-v");
        let Some(FileRequest::Read(id)) = ui.take_file_request() else {
            panic!("missing read")
        };
        keys(&mut ui, "escape");
        ui.files_read(id, Ok(vec![sandbox.path().join("说明.txt")]));
        assert!(ui.dialogs.is_empty() && !ui.busy());
        let path = sandbox.path().join("说明.txt").canonicalize().unwrap();
        ui.receive_files(
            DropZone::Create,
            ui.browser.generation,
            Ok(vec![path.clone()]),
        );
        settle(&mut ui);
        let Review::Add {
            sources, output, ..
        } = ui.review().unwrap()
        else {
            panic!()
        };
        assert_eq!(sources.as_slice(), std::slice::from_ref(&path));
        assert_eq!(output.parent().unwrap(), ui.current_dir());
        fs::write(path, b"different version").unwrap();
        keys(&mut ui, "enter");
        settle(&mut ui);
        assert!(!output.exists());
        assert!(!ui.dialogs.is_empty());
    }
}

#[test]
fn inline_and_full_diagnostics_retranslate_without_touching_the_draft_or_path() {
    for terminal in [true, false] {
        let root = sandbox();
        let mut ui = run(root.path(), terminal);
        ui.execute(Cmd::Settings);
        let path = "刷新/取消/{error} 目标空间不足.txt";
        let d = ui.dialogs.last_mut().unwrap();
        d.set("rar", path);
        let problem = Error::msg(Code::Conflict, "settings.changed").at(path);
        ui.fail(problem);
        assert!(
            ui.dialogs
                .last()
                .unwrap()
                .error
                .starts_with("其他窗口已修改")
        );
        ui.key("f12", false);
        let _ = frame(&mut ui);
        let d = ui.dialogs.last().unwrap();
        assert!(d.error.starts_with("Another window changed"));
        assert!(d.error.ends_with(path));
        assert_eq!(d.get("rar"), path);
        ui.key("f1", false);
        assert_eq!(ui.dialogs.len(), 2);
        for (lang, label) in [
            (Language::Chinese, "其他窗口已修改"),
            (Language::English, "Another window changed"),
        ] {
            let detail = ui.dialogs.last().unwrap().translated(0, lang).unwrap();
            assert!(detail.starts_with(label) && detail.ends_with(path));
        }
        keys(&mut ui, "escape escape");
        assert_eq!(ui.language(), Language::Chinese);
    }
}

#[test]
fn large_dialog_keeps_every_path_and_only_wraps_the_viewport() {
    let dir = sandbox();
    for terminal in [true, false] {
        let mut ui = run(dir.path(), terminal);
        let mut d = Dialog::named(Sheet::Message, "cmd.Append", &[Button::Close]);
        d.message(Message::text("edit.retain"));
        d.lines
            .extend((1..100_000).map(|i| format!("{i} · {{刷新}}/取消.txt")));
        ui.push(d);
        let start = Instant::now();
        let first = frame(&mut ui);
        assert_eq!(ui.dialogs[0].display_lines, 100_000);
        assert!(
            first
                .tiles
                .iter()
                .any(|t| t.text.contains("1 · {刷新}/取消.txt"))
        );
        keys(&mut ui, "end");
        let last = frame(&mut ui);
        assert!(
            last.tiles
                .iter()
                .any(|t| t.text.contains("99999 · {刷新}/取消.txt"))
        );
        let anchor = ui.dialogs[0].top;
        keys(&mut ui, "pageup");
        frame(&mut ui);
        assert!(ui.dialogs[0].top < anchor);
        keys(&mut ui, "home");
        ui.prefs.language = Language::English;
        let first = frame(&mut ui);
        assert!(first.tiles.iter().any(|t| t.text.contains("Plaintext")));
        assert!(
            first
                .tiles
                .iter()
                .any(|t| t.text.contains("1 · {刷新}/取消.txt"))
        );
        println!(
            "100000 rows terminal={terminal} four frames {:?}",
            start.elapsed()
        );
    }
}

#[test]
fn append_preview_uses_the_immutable_plan_and_can_reach_its_final_target() {
    let root = sandbox();
    let dir = root.path().join("素材");
    for i in 0..35 {
        fs::write(dir.join(format!("{i:03} {{刷新}}.txt")), b"entry").unwrap();
    }
    for terminal in [true, false] {
        let mut ui = x64(root.path(), terminal);
        let a = ui.browser.archive().unwrap().clone();
        let base = ui.browser.place().base.clone();
        ui.plan_append(a, base, vec![dir.canonicalize().unwrap()]);
        settle(&mut ui);
        let d = ui.dialogs.last().unwrap();
        let Sheet::Document(DocumentDialog::Confirm(_, plan)) = &d.sheet else {
            panic!("expected plan")
        };
        let last = plan.targets().last().unwrap().path.clone();
        let count = plan.targets().len();
        assert!(count >= 36 && d.lines.len() == 3 && d.windowed());
        let first = frame(&mut ui);
        assert_eq!(ui.dialogs.last().unwrap().display_lines, count + 3);
        assert!(first.tiles.iter().any(|t| t.text.contains("写入")));
        keys(&mut ui, "end");
        ui.prefs.language = Language::English;
        let s = frame(&mut ui);
        let text = s
            .tiles
            .iter()
            .filter(|t| t.role == Role::Text)
            .map(|t| t.text.as_str())
            .collect::<String>();
        assert!(text.contains(&last), "{last} in {text}");
        keys(&mut ui, "escape");
        assert!(ui.dialogs.is_empty());
    }
}

#[test]
fn task_records_keep_ids_and_do_not_interpret_literals_after_language_switch() {
    let dir = sandbox();
    for terminal in [false, true] {
        let mut ui = x64(dir.path(), terminal);
        let query = "刷新 · 取消 {count} 目标空间不足 (条目 #41)";
        ui.execute(Cmd::Find);
        ui.editor().unwrap().insert(query);
        ui.press(Button::Ok);
        settle(&mut ui);
        ui.execute(Cmd::Tasks);
        ui.press(Button::Details);
        let record = ui.dialogs.last().unwrap();
        let render = |lang| {
            record
                .lines
                .iter()
                .enumerate()
                .map(|(i, text)| localized_line(lang, record, i, text))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let en = render(Language::English);
        assert!(
            en.contains("Find · Completed") && en.contains("0 folders") && en.contains("0 files"),
            "{en}"
        );
        assert!(en.contains(query) && en.contains("Find “") && !en.contains("文件夹"));
        let zh = render(Language::Chinese);
        assert!(zh.contains("查找 · 完成") && zh.contains(query));
        ui.prefs.language = Language::English;
        ui.press(Button::Copy);
        assert_eq!(ui.clipboard.as_deref(), Some(en.as_str()));
    }
}

#[test]
fn desktop_resume_is_cancellable_and_never_opens_a_replaced_last_directory_as_an_archive() {
    let dir = sandbox();
    let root = std::path::absolute(dir.path()).unwrap();
    let home = root.join("输出");
    let last = root.join("素材");
    let make = |path: &Path| {
        Ui::initial_view(
            path,
            false,
            Preferences {
                last: Some(path.to_path_buf()),
                ..Preferences::default()
            },
            OpenFrom::Recent { home: home.clone() },
        )
    };
    for target in [root.join("打印机驱动.zip"), root.join("not-here")] {
        let mut ui = make(&target);
        settle(&mut ui);
        assert_eq!(ui.browser.place().source, home);
        assert!(ui.browser.archive().is_none() && ui.dialogs.is_empty());
    }
    let mut ui = make(&last);
    ui.key("escape", false);
    settle(&mut ui);
    assert_eq!(ui.browser.place().source, home);
    let prefs = Preferences {
        last: Some(last.clone()),
        ..Preferences::default()
    };
    let mut explicit = Ui::desktop(Some(home.clone()), prefs.clone());
    settle(&mut explicit);
    assert_eq!(explicit.browser.place().source, home);
    let mut restored = Ui::desktop(None, prefs);
    settle(&mut restored);
    assert_eq!(restored.browser.place().source, last);
}

#[test]
fn batch_cancel_after_first_delivery_keeps_the_completed_inventory() {
    let root = sandbox();
    let first = root.path().join("打印机驱动.zip");
    let next = root.path().join("取消{path}.zip");
    fs::copy(&first, &next).unwrap();
    let dest = root.path().join("输出");
    let req = ExtractRequest {
        selection: Selection::all(),
        dest: dest.clone(),
        conflict: Conflict::Ask,
    };
    let plan = batch::BatchPlans {
        plans: vec![
            queue::Plan::read(first, Some(&req)).unwrap(),
            queue::Plan::read(next, Some(&req)).unwrap(),
        ],
        infos: Vec::new(),
    };
    let control = Control::default();
    let task = control.clone();
    let run = thread::spawn(move || batch::run_plans(&plan, None, &task));
    let start = Instant::now();
    while control.snapshot().collision.is_none() && !run.is_finished() {
        if start.elapsed() > Duration::from_secs(5) {
            control.cancel();
            panic!("did not reach the second conflict");
        }
        thread::sleep(Duration::from_millis(1));
    }
    let waiting = control.snapshot().collision.is_some();
    control.cancel();
    let result = run.join().unwrap();
    assert!(waiting);
    assert!(dest.join("Drivers/x64/打印机.inf").is_file());
    let result = result.expect("the already published file disappeared from the report");
    assert_eq!(result.phase(), Phase::Cancelled);
    assert!(
        result
            .report
            .completed
            .iter()
            .any(|path| path.ends_with("打印机.inf"))
    );
    assert!(result.issues.is_empty());
}

#[test]
fn batch_issue_can_be_relocalized_without_translating_user_or_backend_text() {
    let source = Path::new("取消/刷新{reason}.zip");
    let entry = batch::issue(
        source,
        Error::msg(Code::WrongPassword, "engine.wrong").at(source),
    );
    let zh = entry.render(Language::Chinese);
    let en = entry.render(Language::English);
    assert!(zh.contains(Language::Chinese.text("batch.next")));
    assert!(en.contains(Language::English.text("batch.next")));
    assert!(en.contains(Language::English.text("engine.wrong")));
    assert!(!en.contains(Language::Chinese.text("engine.wrong")));
    for text in [en, zh] {
        assert_eq!(text.matches(source.to_str().unwrap()).count(), 1);
    }
    let raw = "刷新 · 需要密码，已让出继续处理其他项 · {source} · 取消";
    let diagnostic = batch::issue(source, Error::new(Code::Io, raw));
    assert!(diagnostic.render(Language::English).contains(raw));
    let conflict = batch::issue(source, Error::conflict("刷新"));
    let english = conflict.render(Language::English);
    assert!(english.contains(Language::English.text("batch.waiting")));
    assert!(english.contains("刷新"));
}

#[test]
fn preview_encoding_warning_switches_language_without_changing_the_document() {
    let root = sandbox();
    let name = "刷新{encoding}.txt";
    let path = root.path().join(name);
    let literal = "取消 {limit} · 存在替换字符";
    let mut bytes = literal.as_bytes().to_vec();
    bytes.push(0xff);
    fs::write(&path, bytes).unwrap();
    for terminal in [true, false] {
        let mut ui = run(root.path(), terminal);
        focus(&mut ui, name);
        ui.execute(Cmd::Preview);
        settle(&mut ui);
        let dialog = ui.dialogs.last().unwrap();
        assert!(matches!(dialog.sheet, Sheet::Preview));
        let title = dialog.title_message.as_ref().unwrap();
        for lang in [Language::English, Language::Chinese] {
            let label = title.render(lang);
            assert!(label.contains(name) && label.contains(lang.text("preview.replacement")));
        }
        assert!(!title.render(Language::English).contains("存在替换字符"));
        assert_eq!(
            dialog.copy_text.as_ref().unwrap(),
            &format!("{literal}\u{fffd}")
        );
    }
}

#[test]
fn encrypted_document_defaults_to_cancel_before_checkout() {
    let dir = sandbox();
    let encrypted = dir.path().join("protected.zip");
    create(
        &encrypted,
        &[dir.path().join("说明.txt")],
        &CreateOptions {
            password: Some(Secret::new("synthetic".into())),
            ..Default::default()
        },
        &Control::default(),
    )
    .unwrap();
    for terminal in [false, true] {
        let mut ui = run(&encrypted, terminal);
        keys(&mut ui, "end");
        assert!(ui.browser.row().unwrap().encrypted);
        ui.open_document(false);
        let d = ui.dialogs.last().unwrap();
        assert_eq!(d.button(), Some(Button::Close));
        assert!(
            d.lines
                .iter()
                .any(|l| l.contains("Ctrl+E") && l.contains("明文"))
        );
        assert!(d.lines.iter().any(|l| l.contains("edits")));
        keys(&mut ui, "enter");
        assert!(ui.dialogs.is_empty() && !ui.busy());
    }
}

#[test]
fn special_member_choices_preview_and_cancel_in_both_shells() {
    let dir = sandbox();
    let mut a = list(
        &dir.path().join("打印机驱动.zip"),
        None,
        &Control::default(),
    )
    .unwrap();
    let file = a.entries.iter().find(|e| !e.dir()).unwrap().clone();
    a.format = Format::Nsis;
    a.entries = (0..3)
        .map(|index| Entry {
            index,
            path: if index == 2 {
                "file (2).txt".into()
            } else {
                "file.txt".into()
            },
            ..file.clone()
        })
        .collect();
    let a = Arc::new(a);
    for terminal in [true, false] {
        let mut ui = run(dir.path(), terminal);
        ui.archive_form(a.clone(), Cmd::Extract, true);
        assert!(!ui.dialogs.last().unwrap().range_ready());
        assert!(ui.review().is_err());
        let field = ui
            .dialogs
            .last()
            .unwrap()
            .fields
            .iter()
            .position(|f| f.id == "scope")
            .unwrap();
        click(&mut ui, Target::Field(field));
        click(&mut ui, Target::Option(1));
        settle(&mut ui);
        assert!(
            ui.dialogs
                .last()
                .unwrap()
                .lines
                .iter()
                .any(|l| l.contains("file (3).txt"))
        );
        assert!(matches!(
            ui.review().unwrap(),
            Review::Extract {
                policy: Some(MemberPolicy::KeepBoth),
                ..
            }
        ));
        click(&mut ui, Target::Field(field));
        keys(&mut ui, "down enter");
        settle(&mut ui);
        assert!(matches!(
            ui.review().unwrap(),
            Review::Extract {
                policy: Some(MemberPolicy::SkipDuplicates),
                ..
            }
        ));
        keys(&mut ui, "escape");
        assert!(ui.dialogs.is_empty() && !ui.busy());
        assert!(!a.suggested.exists());
    }
}

#[test]
fn zip_name_preview_has_safe_focus_and_clears_previous_marks() {
    let dir = sandbox();
    let source = dir.path().join("simple.zip");
    create(
        &source,
        &[dir.path().join("说明.txt")],
        &CreateOptions::default(),
        &Control::default(),
    )
    .unwrap();
    for terminal in [true, false] {
        let mut ui = run(&source, terminal);
        ui.browser.mark_all(false);
        let current = ui.browser.archive().unwrap().clone();
        ui.archive_action(current.clone(), Cmd::Info);
        click(&mut ui, Target::Field(0));
        click(&mut ui, Target::Option(5));
        // Selecting an encoding must preview without another button press.
        settle(&mut ui);
        assert_eq!(ui.dialogs.last().unwrap().button(), Some(Button::Close));
        assert!(Arc::ptr_eq(ui.browser.archive().unwrap(), &current));
        assert_eq!(ui.dialogs.last().unwrap().index("encoding"), 5);
        click(&mut ui, Target::Field(0));
        click(&mut ui, Target::Option(1));
        settle(&mut ui);
        assert_eq!(ui.dialogs.last().unwrap().index("encoding"), 1);
        assert!(Arc::ptr_eq(ui.browser.archive().unwrap(), &current));
        click(&mut ui, Target::Field(0));
        click(&mut ui, Target::Option(5));
        settle(&mut ui);
        ui.press(Button::Apply);
        settle(&mut ui);
        assert_eq!(ui.browser.archive().unwrap().zip_encoding(), "cp437");
        assert!(ui.browser.pos.marked.is_empty());
    }
}

#[test]
fn explicit_clipboard_range_is_bound_to_the_marked_view() {
    let dir = sandbox();
    let mut ui = x64(dir.path(), false);
    ui.browser.mark_all(false);
    let total = ui.browser.pos.marked.len();
    assert!(total > 1);
    let wanted = ui.browser.view.at(2).unwrap().id.clone();
    ui.key("alt-c", false);
    let d = ui.dialogs.last_mut().unwrap();
    d.set("first", "2");
    d.set("last", "2");
    ui.transfer_button(Button::Ok).unwrap();
    let confirm = ui.dialogs.last().unwrap();
    assert_eq!(confirm.button(), Some(Button::Close));
    let Sheet::CopyConfirm(_, _, names) = &confirm.sheet else {
        panic!()
    };
    assert_eq!(names.as_ref(), &HashSet::from([wanted]));
    ui.browser.clear_marks();
    assert!(ui.transfer_button(Button::Apply).is_err());
    assert!(!ui.busy());
    assert!(ui.take_file_request().is_none());
}

#[test]
fn context_levels_restore_focus_and_keep_disabled_commands_bound() {
    let root = sandbox();
    for terminal in [true, false] {
        let mut ui = x64(root.path(), terminal);
        ui.select_menu(Menu::Context, 0, 0);
        let i = ui
            .menu_snapshot
            .iter()
            .position(|c| *c == Cmd::Actions)
            .unwrap();
        ui.menu_item = i;
        ui.key("right", false);
        assert!(ui.menu_snapshot.contains(&Cmd::Select));
        assert!(ui.menu_snapshot.contains(&Cmd::Locate));
        ui.key("escape", false);
        assert_eq!(ui.menu, Some(Menu::Context));
        assert_eq!(ui.menu_item, i);
        click(&mut ui, Target::MenuItem(i));
        let disabled = ui.menu_reasons.iter().position(Option::is_some).unwrap();
        ui.menu_item = disabled;
        let reason = ui.menu_reasons[disabled].clone().unwrap();
        ui.key("enter", false);
        assert_eq!(ui.message, reason);
        assert!(ui.dialogs.is_empty() && !ui.busy());
    }
}

#[test]
fn manager_rechecks_each_confirmed_copy_and_keeps_later_saves() {
    for terminal in [true, false] {
        let dir = sandbox();
        let c = Control::default();
        let source = dir.path().join("documents.zip");
        let inputs = ["a.txt", "b.txt", "c.txt"].map(|name| dir.path().join(name));
        for input in &inputs {
            fs::write(input, b"original").unwrap();
        }
        create(&source, &inputs, &CreateOptions::default(), &c).unwrap();
        let original = fs::read(&source).unwrap();
        let archive = list(&source, None, &c).unwrap();
        let store = edit::Store::open(&dir.path().join("copies")).unwrap();
        let copies = ["a.txt", "b.txt", "c.txt"]
            .map(|name| Arc::new(store.checkout(&archive, name, None, &c).unwrap()));
        fs::write(copies[2].path(), b"pending").unwrap();
        let mut ui = run(&source, terminal);
        ui.document_action(
            edits::Action::Inspect(copies.to_vec(), ".TXT".to_owned()),
            Binding::default(),
        );
        settle(&mut ui);
        let d = ui.dialogs.last_mut().unwrap();
        let table = d.edit_table().unwrap();
        assert_eq!(table.visible_len(), 3);
        assert_eq!(
            (0..3)
                .filter(|i| table.cleanable_snapshot(*i).is_some())
                .count(),
            2
        );
        assert_eq!(d.button(), Some(Button::Close));
        d.set("numbers", "1，2");
        ui.press(Button::Clean);
        assert!(ui.document_button(Button::Clean).is_err());
        fs::write(copies[0].path(), b"later").unwrap();
        ui.dialogs.last_mut().unwrap().fields[0].value = Value::Check(true);
        ui.press(Button::Clean);
        settle(&mut ui);
        assert_eq!(fs::read(copies[0].path()).unwrap(), b"later");
        assert!(!copies[1].path().exists());
        assert_eq!(fs::read(copies[2].path()).unwrap(), b"pending");
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}

#[test]
fn tabs_keep_file_managers_independent_across_close_reopen_and_refresh() {
    let root = sandbox();
    for terminal in [true, false] {
        let mut ui = x64(root.path(), terminal);
        focus(&mut ui, "Drivers/x64/说明.txt");
        ui.browser.toggle(ui.browser.pos.cursor);
        ui.prefs.widths[0] = 42;
        let first = ui.browser.address();
        keys(&mut ui, "ctrl-t");
        settle(&mut ui);
        assert!(
            ui.browser.archive().is_none(),
            "new tab opens the enclosing disk directory"
        );
        assert!(ui.browser.pos.marked.is_empty());
        let second = ui.browser.address();
        ui.prefs.widths[0] = 21;
        keys(&mut ui, "ctrl-tab");
        assert_eq!(ui.browser.address(), first);
        assert_eq!(ui.prefs.widths[0], 42);
        assert_eq!(ui.browser.row().unwrap().name(), "说明.txt");
        assert_eq!(ui.browser.pos.marked.len(), 1);
        keys(&mut ui, "ctrl-w");
        assert_eq!(ui.browser.address(), second);
        assert_eq!(ui.prefs.widths[0], 21);
        keys(&mut ui, "ctrl-shift-t f5");
        settle(&mut ui);
        assert_eq!(ui.browser.address(), first);
        assert_eq!(ui.browser.row().unwrap().name(), "说明.txt");
        assert_eq!(ui.browser.pos.marked.len(), 1);
        keys(&mut ui, "ctrl-shift-tab");
        assert_eq!(ui.browser.address(), second);
    }
}

#[test]
fn switching_cancels_only_the_in_flight_page_and_restores_its_location() {
    let temp = sandbox();
    let dir = temp.path();
    let mut ui = run(dir, false);
    let initial = ui.browser.address();
    let id = ui.tab_id();
    ui.execute(Cmd::DuplicateTab);
    let next = ui.tab_id();
    let dest = dir.join("素材");
    let gate = Control::default();
    let (tx, rx) = mpsc::channel();
    let (started, wait) = mpsc::channel();
    let worker = gate.clone();
    ui.readers.latest(ReadKind::List(dest.clone()), move || {
        started.send(()).unwrap();
        rx.recv_timeout(Duration::from_secs(6)).unwrap();
        worker.check().unwrap();
    });
    wait.recv_timeout(Duration::from_secs(2)).unwrap();
    ui.navigate(Place::disk(&dest).into(), Travel::Visit, None);
    let pending = ui.nav.as_ref().unwrap().control.clone();
    ui.activate_tab(id);
    assert!(pending.check().is_err());
    assert!(ui.nav.is_none());
    for _ in 0..16 {
        ui.activate_tab(next);
        ui.activate_tab(id);
        assert_eq!(ui.browser.address(), initial);
    }
    tx.send(()).unwrap();
    ui.activate_tab(next);
    settle(&mut ui);
    assert_eq!(ui.current_dir(), std::path::absolute(&dest).unwrap());
    ui.activate_tab(id);
    assert_eq!(ui.browser.address(), initial);
    assert!(ui.dialogs.is_empty());
}

#[test]
fn tab_drag_and_failed_detach_keep_the_selected_view() {
    let root = sandbox();
    for terminal in [false, true] {
        let mut ui = x64(root.path(), terminal);
        let start = ui.tab_id();
        let src = ui.browser.address();
        keys(&mut ui, "ctrl-t");
        settle(&mut ui);
        let second = ui.tab_id();
        let frame = frame(&mut ui);
        let from = point(&frame, &Target::Tab(start));
        let to = point(&frame, &Target::Tab(second));
        for (event, (x, y)) in [
            (Pointer::Left, from),
            (Pointer::Move, to),
            (Pointer::Up, to),
        ] {
            ui.pointer(&frame, x, y, event, Mods::default());
        }
        assert_eq!(ui.tabs.order, [second, start]);
        click(&mut ui, Target::Tab(start));
        assert_eq!(ui.browser.address(), src);
        if terminal {
            assert!(ui.reason(Cmd::DetachTab).is_some());
            assert!(ui.take_detached().is_none());
        } else {
            ui.execute(Cmd::DetachTab);
            let detached = ui.take_detached().unwrap();
            assert_eq!(detached.browser.address(), src);
            assert!(ui.take_detached().is_none());
            ui.finish_detach(false);
            assert_eq!(ui.tab_count(), 2);
            assert_eq!(ui.browser.address(), src);
            assert!(!ui.dialogs.is_empty());
        }
    }
}

#[test]
fn tabs_restore_location_scroll_and_columns_without_serializing_input_or_marks() {
    let temp = sandbox();
    let root = temp.path();
    for i in 0..100 {
        fs::write(root.join(format!("item{i}.txt")), b"row").unwrap();
    }
    let mut ui = run(root, true);
    frame(&mut ui);
    focus(&mut ui, "item70.txt");
    ui.browser.toggle(ui.browser.pos.cursor);
    ui.prefs.widths[0] = 47;
    ui.horizontal = 7;
    let top = ui.browser.pos.top;
    assert!(top > 0);
    ui.execute(Cmd::Favorite);
    settle(&mut ui);
    ui.execute(Cmd::DuplicateTab);
    ui.navigate(Place::disk(root.join("输出")).into(), Travel::Visit, None);
    settle(&mut ui);
    keys(&mut ui, "ctrl-l");
    ui.address.set("private-unsent-draft");
    ui.execute(Cmd::SaveSession);
    settle(&mut ui);
    assert!(ui.dialogs.is_empty(), "{}", ui.message);
    let path = Preferences::write_path();
    let json = fs::read_to_string(&path).unwrap();
    assert!(!json.contains("private-unsent-draft"));
    assert!(!json.contains("password"));
    let saved = Preferences::read(&path).unwrap().0;
    drop(ui);
    let mut restored = Ui::new(root, true, saved);
    settle(&mut restored);
    frame(&mut restored);
    keys(&mut restored, "alt-u");
    settle(&mut restored);
    assert_eq!(restored.tab_count(), 3);
    assert_eq!(
        restored.current_dir(),
        std::path::absolute(root.join("输出")).unwrap()
    );
    keys(&mut restored, "alt-p");
    settle(&mut restored);
    assert_eq!(restored.browser.row().unwrap().id, "item70.txt");
    assert_eq!(restored.browser.pos.top, top);
    assert_eq!(restored.horizontal, 7);
    assert_eq!(restored.prefs.widths[0], 47);
    assert!(restored.browser.pos.marked.is_empty());
    keys(&mut restored, "alt-b");
    assert!(matches!(
        restored.dialogs.last().map(|d| &d.sheet),
        Some(Sheet::History)
    ));
}

#[test]
fn location_bar_tree_breadcrumb_and_prefix_search_work_on_each_surface() {
    let root = sandbox();
    let root_path = root.path();
    for terminal in [false, true] {
        let mut ui = run(root_path, terminal);
        frame(&mut ui);
        ui.type_to_locate("说", Instant::now());
        assert_eq!(ui.browser.row().unwrap().name(), "说明.txt");
        keys(&mut ui, "ctrl-l");
        ui.address.set(root_path.join("素").display().to_string());
        ui.address_changed(true);
        let deadline = Instant::now() + Duration::from_secs(5);
        while ui.sidebar.matches.is_empty() {
            ui.poll();
            assert!(Instant::now() < deadline, "missing completion");
            thread::yield_now();
        }
        click(&mut ui, Target::Completion(0));
        assert!(ui.address.text.contains("素材"));
        keys(&mut ui, "enter");
        settle(&mut ui);
        assert_eq!(
            ui.current_dir(),
            std::path::absolute(root_path.join("素材")).unwrap()
        );
        keys(&mut ui, "alt-d");
        let deadline = Instant::now() + Duration::from_secs(5);
        while ui.sidebar.descendants.is_empty() {
            ui.poll();
            assert!(Instant::now() < deadline, "missing children {}", ui.message);
            thread::yield_now();
        }
        let child = ui.sidebar.branch.len();
        click(&mut ui, Target::TreeNode(child));
        settle(&mut ui);
        assert!(ui.current_dir().ends_with("空目录"));
        frame(&mut ui);
        let up = ui.sidebar.branch.len() - 2;
        click(&mut ui, Target::Branch(up));
        settle(&mut ui);
        assert!(ui.current_dir().ends_with("素材"));
        assert!(ui.sidebar.visible);
        keys(&mut ui, "alt-d");
        assert!(!ui.sidebar.visible);
    }
}

#[test]
fn refresh_lost_disk_directory_returns_to_nearest_surviving_parent() {
    let root = sandbox();
    let dir = root.path().join("素材/空目录");
    let mut ui = run(&dir, false);
    fs::remove_dir(&dir).unwrap();
    fs::remove_dir(dir.parent().unwrap()).unwrap();
    ui.execute(Cmd::Refresh);
    settle(&mut ui);
    assert_eq!(ui.current_dir(), std::path::absolute(root.path()).unwrap());
    assert_eq!(ui.message, ui.language().text("nav.missing"));
    assert!(ui.browser.pos.marked.is_empty());
}

#[test]
fn closing_a_tab_preserves_a_real_write_and_discards_old_previews() {
    for terminal in [true, false] {
        let root = sandbox();
        let output = root.path().join("输出");
        let mut ui = run(&output, terminal);
        let dest = ui.browser.address();
        ui.execute(Cmd::DuplicateTab);
        ui.navigate(Place::disk(root.path()).into(), Travel::Visit, None);
        settle(&mut ui);
        focus(&mut ui, "说明.txt");
        ui.execute(Cmd::Preview);
        ui.press(Button::Hide);
        ui.execute(Cmd::CloseTab);
        assert_eq!(ui.browser.address(), dest);
        settle(&mut ui);
        assert!(ui.dialogs.is_empty(), "an old preview must not take focus");
        assert!(!ui.history.is_empty());
        ui.execute(Cmd::ReopenTab);
        let zip = root.path().join("result.zip");
        ui.run(Operation::Create(
            zip.clone(),
            vec![root.path().join("说明.txt")],
            CreateOptions::default(),
        ));
        let write = ui.job.as_ref().unwrap().control.clone();
        ui.press(Button::Hide);
        ui.execute(Cmd::CloseTab);
        assert_eq!(ui.browser.address(), dest);
        settle(&mut ui);
        assert_eq!(write.snapshot().phase, Phase::Completed);
        assert_eq!(ui.browser.address(), dest);
        let result = list(&zip, None, &Control::default()).unwrap();
        assert_eq!(result.entries[0].path, "说明.txt");
        test(&result, None, &Control::default()).unwrap();
    }
}

#[test]
fn ctrl_c_in_terminal_interrupts_without_disk_marks_and_copies_only_explicit_disk_marks() {
    let root = sandbox();
    let mut ui = run(root.path(), true);
    focus(&mut ui, "说明.txt");
    keys(&mut ui, "ctrl-c");
    settle(&mut ui);
    assert!(ui.exit);
    assert!(!ui.manages_command(Cmd::PasteFiles));
    let mut ui = run(root.path(), true);
    focus(&mut ui, "说明.txt");
    keys(&mut ui, "space ctrl-c");
    settle(&mut ui);
    assert!(!ui.exit);
    assert!(ui.manages_command(Cmd::PasteFiles));
    assert_eq!(fs::read(root.path().join("说明.txt")).unwrap(), b"file");
}

#[test]
fn cannot_save_incomplete_tabs_while_their_navigation_is_parked() {
    let temp = sandbox();
    let mut ui = run(temp.path(), true);
    let original = ui.tab_id();
    ui.execute(Cmd::NewTab);
    assert_eq!(
        ui.reason(Cmd::SaveSession),
        Some(ui.language().text("nav.read").into())
    );
    ui.activate_tab(original);
    assert!(ui.reason(Cmd::SaveSession).is_some());
    ui.execute(Cmd::SaveSession);
    assert!(ui.dialogs.is_empty());
    assert!(!ui.saves.blocked());
    ui.execute(Cmd::NextTab);
    settle(&mut ui);
    assert!(ui.reason(Cmd::SaveSession).is_none());
}

#[test]
fn compression_dialog_preserves_non_round_volumes_and_manual_options() {
    let workspace = sandbox();
    for terminal in [false, true] {
        let mut ui = run(workspace.path(), terminal);
        ui.execute(Cmd::Add);
        let d = ui.dialogs.last_mut().unwrap();
        let preset = Preset {
            name: "驱动".into(),
            format: Format::Seven,
            level: Level::Fast,
            algorithm: Algorithm::Lzma,
            threads: Some(2),
            volume: Some(2000123),
            dictionary: Some(8192),
            include: vec!["*.inf".into(), "*.cat".into()],
            exclude: vec!["old".into()],
            solid: true,
            test_after: true,
            ..Default::default()
        };
        actions::apply_preset(d, &preset);
        let options =
            actions::advanced_options(&d.advanced, preset.format, preset.level, &d.directory)
                .unwrap();
        assert_eq!(options.volume, preset.volume);
        assert_eq!(options.dictionary, preset.dictionary);
        assert_eq!(options.algorithm, preset.algorithm);
        assert_eq!(options.threads, preset.threads);
        assert!(options.solid && options.test_after);
        let filter = NameFilter::new(&options.include, &options.exclude).unwrap();
        assert!(
            filter.matches("folder/x.cat")
                && filter.matches("folder/y.inf")
                && !filter.matches("folder/old/y.inf")
        );
        actions::apply_preset(
            d,
            &Preset {
                format: Format::Gzip,
                ..Default::default()
            },
        );
        d.focus = 3;
        ui.changed();
        assert!(ui.dialogs.last().unwrap().get("name").ends_with(".tar.gz"));
        ui.changed();
        assert!(
            !ui.dialogs
                .last()
                .unwrap()
                .get("name")
                .ends_with(".tar.tar.gz")
        );
    }
}

#[test]
fn portable_preset_io_and_default_use_the_settings_writer() {
    for terminal in [true, false] {
        let tmp = sandbox();
        let mut ui = run(tmp.path(), terminal);
        let file = Preferences::write_path();
        fs::write(&file, serde_json::to_vec(&ui.prefs).unwrap()).unwrap();
        let path = tmp.path().join("print.json");
        let preset = Preset {
            name: "driver".to_owned(),
            format: Format::Xz,
            threads: Some(2),
            include: vec!["*.inf".into()],
            test_after: true,
            directory: Some(tmp.path().join("private")),
            background: true,
            ..Preset::default()
        };
        preset.export(&path).unwrap();
        ui.execute(Cmd::Add);
        ui.press(Button::ImportPreset);
        ui.dialogs
            .last_mut()
            .unwrap()
            .set("path", path.to_string_lossy().to_string());
        ui.press(Button::Ok);
        settle(&mut ui);
        assert_eq!(ui.prefs.presets.len(), 1);
        assert_eq!(ui.prefs.presets[0].directory, None);
        let d = ui.dialogs.last_mut().unwrap();
        if let Value::Option(_, n) = &mut d
            .fields
            .iter_mut()
            .find(|v| v.id == "preset")
            .unwrap()
            .value
        {
            *n = 1;
        }
        ui.press(Button::ExportPreset);
        let out = tmp.path().join("copy.json");
        ui.dialogs
            .last_mut()
            .unwrap()
            .set("path", out.display().to_string());
        ui.press(Button::Ok);
        settle(&mut ui);
        assert_eq!(Preset::import(&out).unwrap(), ui.prefs.presets[0]);
        ui.press(Button::Close);
        ui.execute(Cmd::Settings);
        let d = ui.dialogs.last_mut().unwrap();
        if let Value::Option(_, n) = &mut d
            .fields
            .iter_mut()
            .find(|v| v.id == "default_preset")
            .unwrap()
            .value
        {
            *n = 1;
        }
        ui.press(Button::Ok);
        settle(&mut ui);
        ui.prefs = Preferences::read(&file).unwrap().0;
        ui.execute(Cmd::Add);
        let d = ui.dialogs.last().unwrap();
        assert_eq!(d.index("preset"), 1);
        assert!(d.get("name").ends_with(".tar.xz"));
        assert_eq!(d.index("delete_sources"), 0);
        assert_eq!(d.index("background"), 0);
        let opts = actions::advanced_options(&d.advanced, Format::Xz, Level::Normal, &d.directory)
            .unwrap();
        assert_eq!(opts.threads, Some(2));
        assert_eq!(opts.include, ["*.inf"]);
        assert!(opts.test_after);
        ui.prefs.manage_preset(1, Some("renamed")).unwrap();
        assert_eq!(ui.prefs.default_preset.as_deref(), Some("renamed"));
        ui.prefs.manage_preset(1, None).unwrap();
        assert_eq!(ui.prefs.default_preset, None);
    }
}

#[test]
fn importing_a_duplicate_or_exporting_over_a_file_cannot_replace_data() {
    let tmp = sandbox();
    let preset = Preset {
        name: "same".into(),
        ..Default::default()
    };
    let config = tmp.path().join("settings.json");
    let path = tmp.path().join("profile.json");
    preset.export(&path).unwrap();
    let p = Preferences::default();
    p.save_at(&config, SaveGroup::ImportPreset(path.clone()))
        .unwrap();
    let before = fs::read(&config).unwrap();
    assert!(
        p.save_at(&config, SaveGroup::ImportPreset(path.clone()))
            .is_err()
    );
    let old = fs::read(&path).unwrap();
    assert!(
        p.save_at(
            &config,
            SaveGroup::ExportPreset(path.clone(), Box::new(preset))
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), old);
    assert_eq!(fs::read(&config).unwrap(), before);
}

#[test]
fn long_compression_forms_keep_confirm_and_all_editors_on_screen() {
    let tmp = sandbox();
    for (terminal, w, h) in [
        (true, 80, 18),
        (true, 90, 24),
        (false, 800, 520),
        (false, 720, 416),
    ] {
        let mut ui = run(tmp.path(), terminal);
        ui.execute(Cmd::Add);
        ui.press(Button::Advanced);
        let mut seen = HashSet::new();
        let count = ui.dialogs.last().unwrap().n();
        for _ in 0..count + 1 {
            let scene = Scene::build(&mut ui, w, h);
            point(&scene, &Target::Button(Button::Ok));
            point(&scene, &Target::Button(Button::Close));
            assert!(scene.modal.y + scene.modal.h <= h);
            let d = ui.dialogs.last().unwrap();
            if let Some(f) = d.fields.get(d.focus) {
                point(&scene, &Target::Field(d.focus));
                seen.insert(f.id);
            }
            ui.key("tab", false);
        }
        assert!(seen.contains("pass") && seen.contains("include") && seen.contains("test_after"));
    }
}

#[test]
fn long_form_arrows_and_wheel_change_rows_without_submitting_or_losing_input() {
    let tmp = sandbox();
    for terminal in [true, false] {
        let mut ui = run(tmp.path(), terminal);
        ui.execute(Cmd::Add);
        ui.press(Button::Advanced);
        let d = ui.dialogs.last_mut().unwrap();
        d.set("threads", "3");
        let test = d.fields.iter().position(|f| f.id == "test_after").unwrap();
        let scene = frame(&mut ui);
        let (x, y) = point(&scene, &Target::Field(5));
        ui.pointer(&scene, x, y, Pointer::Wheel(5), Mods::default());
        assert!(ui.dialogs.last().unwrap().first_field_row > 0);
        click(&mut ui, Target::FieldPage(-1));
        assert_eq!(ui.dialogs.last().unwrap().first_field_row, 0);
        click(&mut ui, Target::FieldPage(1));
        click(&mut ui, Target::Field(test));
        let d = ui.dialogs.last().unwrap();
        assert_eq!(d.index("test_after"), 1);
        assert_eq!(d.get("threads"), "3");
        assert!(matches!(d.sheet, Sheet::Advanced));
        click(&mut ui, Target::Button(Button::Ok));
        assert!(matches!(
            ui.dialogs.last().unwrap().sheet,
            Sheet::Add { .. }
        ));
    }
}

#[test]
fn changing_writers_never_silently_drops_an_active_compression_option() {
    let temp = sandbox();
    for terminal in [false, true] {
        let mut ui = run(temp.path(), terminal);
        ui.execute(Cmd::Add);
        let d = ui.dialogs.last_mut().unwrap();
        for preset in [
            Preset {
                format: Format::Rar,
                recovery_percent: Some(4),
                ..Default::default()
            },
            Preset {
                format: Format::Seven,
                solid: true,
                ..Default::default()
            },
            Preset {
                format: Format::Seven,
                volume: Some(65536),
                ..Default::default()
            },
            Preset {
                format: Format::Seven,
                dictionary: Some(65536),
                ..Default::default()
            },
        ] {
            actions::apply_preset(d, &preset);
            assert!(
                actions::advanced_options(&d.advanced, Format::Zip, Level::Normal, &d.directory)
                    .is_err()
            );
        }
        actions::apply_preset(
            d,
            &Preset {
                format: Format::Zip,
                algorithm: Algorithm::Deflate64,
                ..Default::default()
            },
        );
        d.focus_button(Button::Ok);
        ui.changed();
        let d = ui.dialogs.last().unwrap();
        assert!(d.fields.iter().any(|field| {
            field.id == "method"
                && matches!(&field.value, Value::Line(s) if s.eq_ignore_ascii_case("deflate64"))
        }));
    }
}

#[test]
fn destination_space_follows_the_open_form_and_discards_old_results() {
    let temp = sandbox();
    for terminal in [false, true] {
        let mut ui = run(temp.path(), terminal);
        ui.execute(Cmd::Add);
        for (path, expected) in [("说明.txt", false), ("新位置", true), ("说明.txt", false)]
        {
            let dest = temp.path().join(path);
            ui.dialogs
                .last_mut()
                .unwrap()
                .set("path", dest.display().to_string());
            ui.changed();
            let start = Instant::now();
            loop {
                ui.poll();
                let d = ui.dialogs.last().unwrap();
                let rendered = d.lines.join("\n");
                if rendered.contains("目标盘可用") || rendered.contains("无法读取可用空间")
                {
                    assert_eq!(rendered.contains("目标盘可用"), expected, "{rendered}");
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(3), "{rendered}");
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(dest.exists(), !expected);
        }
        ui.pop();
        ui.poll();
        assert!(ui.dialogs.is_empty());
    }
}

#[test]
fn viewer_pages_search_hash_and_reject_external_changes() {
    let root = sandbox();
    let path = root.path().join("search.inf");
    fs::write(
        &path,
        format!("{}[Driver]\r\nDevice=CAT.inf", "entry\n".repeat(50_000)),
    )
    .unwrap();
    for terminal in [true, false] {
        let mut ui = run(root.path(), terminal);
        focus(&mut ui, "search.inf");
        ui.execute(Cmd::Preview);
        settle(&mut ui);
        assert!(matches!(ui.dialogs.last().unwrap().sheet, Sheet::Preview));
        ui.press(Button::ViewNext);
        settle(&mut ui);
        let page = ui.dialogs.last().unwrap();
        assert!(page.viewer.as_ref().unwrap().offset > 0);
        ui.key("ctrl-f", false);
        ui.dialogs.last_mut().unwrap().set("query", "CAT.inf");
        ui.press(Button::Ok);
        settle(&mut ui);
        assert!(
            ui.dialogs
                .last()
                .unwrap()
                .lines
                .iter()
                .any(|s| s.contains("CAT.inf"))
        );
        ui.press(Button::ViewHash);
        settle(&mut ui);
        assert!(matches!(ui.dialogs.last().unwrap().sheet, Sheet::Hashes));
        let values = ui.dialogs.last().unwrap().lines.join("\n");
        assert!(values.contains(&sha256_hex(&fs::read(&path).unwrap())));
        ui.key("escape", false);
        ui.press(Button::ViewHex);
        settle(&mut ui);
        assert!(ui.dialogs.last().unwrap().viewer.as_ref().unwrap().hex());
        let old = fs::read(&path).unwrap();
        fs::write(&path, b"new document").unwrap();
        ui.press(Button::ViewHash);
        settle(&mut ui);
        assert!(!matches!(ui.dialogs.last().unwrap().sheet, Sheet::Hashes));
        assert_eq!(fs::read(&path).unwrap(), b"new document");
        fs::write(&path, old).unwrap();
    }
}

#[test]
fn edit_table_uses_visible_checked_ids_and_revalidates_before_discarding() {
    #[cfg(target_os = "linux")]
    if lease_test::lease_test_in_child() {
        return;
    }
    for terminal in [true, false] {
        let dir = sandbox();
        let c = Control::default();
        let source = dir.path().join("bundle.zip");
        let files = ["one.txt", "two.txt", "three.txt"].map(|name| dir.path().join(name));
        for (i, path) in files.iter().enumerate() {
            fs::write(path, vec![b'z'; i + 1]).unwrap();
        }
        create(&source, &files, &CreateOptions::default(), &c).unwrap();
        let original = fs::read(&source).unwrap();
        let archive = list(&source, None, &c).unwrap();
        let store = edit::Store::open(&dir.path().join("copies")).unwrap();
        let copies = ["one.txt", "two.txt", "three.txt"]
            .map(|name| Arc::new(store.checkout(&archive, name, None, &c).unwrap()));
        fs::write(copies[2].path(), b"modified").unwrap();
        let mut ui = run(&source, terminal);
        ui.document_action(
            edits::Action::Inspect(copies.to_vec(), String::new()),
            Binding::default(),
        );
        settle(&mut ui);
        click(&mut ui, Target::EditColumn(2));
        let table = ui.dialogs.last().unwrap().edit_table().unwrap();
        let first = table.line_start().unwrap() + 1;
        assert_eq!(table.row(0).unwrap().id, copies[0].id());
        click(&mut ui, Target::EditMark(first));
        keys(&mut ui, "down space down space");
        let table = ui.dialogs.last().unwrap().edit_table().unwrap();
        assert_eq!(
            table.selected_ids(),
            vec![copies[0].id().to_owned(), copies[1].id().to_owned()]
        );
        keys(&mut ui, "3 ctrl-f");
        ui.dialogs
            .last_mut()
            .unwrap()
            .set("table_filter", "two.txt");
        ui.changed();
        ui.press(Button::Clean);
        let Sheet::Document(DocumentDialog::Cleanup(items)) = &ui.dialogs.last().unwrap().sheet
        else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].copy.id(), copies[1].id());
        assert!(ui.document_button(Button::Clean).is_err());
        ui.key("escape", false);
        ui.dialogs.last_mut().unwrap().set("table_filter", "");
        ui.changed();
        ui.press(Button::Clean);
        fs::write(copies[0].path(), b"editor saved again").unwrap();
        ui.dialogs.last_mut().unwrap().fields[0].value = Value::Check(true);
        ui.press(Button::Clean);
        settle(&mut ui);
        assert_eq!(fs::read(copies[0].path()).unwrap(), b"editor saved again");
        assert!(!copies[1].path().exists());
        assert_eq!(fs::read(copies[2].path()).unwrap(), b"modified");
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}

#[test]
fn viewer_prompts_before_plaintext_and_never_reopens_a_dismissed_result() {
    let dir = sandbox();
    let source = dir.path().join("protected.zip");
    let text = dir.path().join("private.ini");
    fs::write(&text, b"driver=example\n").unwrap();
    let c = Control::default();
    create(
        &source,
        std::slice::from_ref(&text),
        &CreateOptions {
            password: Some(Secret::new("synthetic".into())),
            ..Default::default()
        },
        &c,
    )
    .unwrap();
    let original = fs::read(&source).unwrap();
    for terminal in [false, true] {
        let mut ui = run(&source, terminal);
        focus(&mut ui, "private.ini");
        ui.execute(Cmd::Preview);
        settle(&mut ui);
        let d = ui.dialogs.last().unwrap();
        assert!(matches!(d.sheet, Sheet::ViewStage(_)) && d.button() == Some(Button::Close));
        ui.key("enter", false);
        assert!(ui.dialogs.is_empty() && !ui.busy());
        ui.execute(Cmd::Preview);
        settle(&mut ui);
        ui.press(Button::Confirm);
        let start = Instant::now();
        while !ui
            .dialogs
            .last()
            .is_some_and(|d| d.fields.iter().any(|f| f.id == "pass"))
        {
            ui.poll();
            assert!(start.elapsed() < Duration::from_secs(6));
            thread::yield_now();
        }
        ui.dialogs.last_mut().unwrap().set("pass", "synthetic");
        ui.press(Button::Ok);
        settle(&mut ui);
        assert_eq!(
            ui.dialogs.last().unwrap().copy_text.as_deref(),
            Some("driver=example\n")
        );
        ui.press(Button::ViewHash);
        if ui
            .dialogs
            .last()
            .is_some_and(|d| matches!(d.sheet, Sheet::Progress))
        {
            ui.press(Button::Hide);
        }
        assert!(ui.dialogs.last().is_some_and(|d| d.viewer.is_some()));
        ui.key("escape", false);
        settle(&mut ui);
        assert!(
            ui.dialogs.is_empty(),
            "late completion reopened a closed viewer"
        );
        assert_eq!(fs::read(&source).unwrap(), original);
    }
}

#[test]
fn custom_theme_preview_is_scoped_to_the_draft_and_carrier() {
    for terminal in [true, false] {
        let root = sandbox();
        let path = root.path().join("colors.json");
        let mut ui = run(root.path(), terminal);
        ui.prefs = Preferences::read(&Preferences::write_path()).unwrap().0;
        let old = ui.theme();
        let other = ui.prefs.theme_for(!terminal);
        let preview = |ui: &mut Ui| {
            let d = ui.dialogs.last_mut().unwrap();
            d.set("settings_file", path.display().to_string());
            let field = d
                .fields
                .iter_mut()
                .find(|f| f.id == "settings_action")
                .unwrap();
            let Value::Option(choices, choice) = &mut field.value else {
                panic!()
            };
            *choice = choices
                .iter()
                .position(|k| k == "theme.preview_file")
                .unwrap();
            ui.press(Button::Ok);
            settle(ui);
        };
        ui.execute(Cmd::Settings);
        fs::write(&path, "{}").unwrap();
        preview(&mut ui);
        assert_eq!(ui.theme(), old);
        assert!(ui.dialogs.last().unwrap().preview_theme.is_none());
        fs::write(&path, include_str!("../resources/themes/dark.json")).unwrap();
        preview(&mut ui);
        assert!(matches!(ui.theme(), ThemeChoice::Custom(_)));
        assert_eq!(ui.prefs.theme_for(terminal), old);
        ui.key("escape", false);
        assert_eq!(ui.theme(), old);
        ui.execute(Cmd::Settings);
        preview(&mut ui);
        ui.press(Button::Ok);
        settle(&mut ui);
        assert!(ui.dialogs.is_empty());
        assert!(matches!(
            ui.prefs.theme_for(terminal),
            ThemeChoice::Custom(_)
        ));
        assert_eq!(ui.prefs.theme_for(!terminal), other);
    }
}

#[test]
fn remapped_keys_follow_command_context_and_clear_without_rebinding_text() {
    for terminal in [false, true] {
        let root = sandbox();
        let mut ui = run(root.path(), terminal);
        assert!(ui.prefs.bindings.change(Cmd::Settings, "F6").is_err());
        assert!(ui.prefs.bindings.change(Cmd::Settings, "Ctrl+C").is_err());
        ui.prefs.bindings.change(Cmd::Extract, "").unwrap();
        ui.prefs.bindings.change(Cmd::Settings, "F6").unwrap();
        assert_eq!(ui.shortcut(Cmd::Settings), "F6");
        assert_eq!(ui.shortcut(Cmd::Extract), "");
        ui.key("f6", false);
        assert!(matches!(ui.dialogs.last().unwrap().sheet, Sheet::Settings));
        ui.key("escape", false);
        assert!(ui.prefs.bindings.restore(Cmd::Extract).is_err());
        ui.prefs.bindings.restore(Cmd::Settings).unwrap();
        ui.prefs.bindings.restore(Cmd::Extract).unwrap();
        assert_eq!(ui.shortcut(Cmd::Extract), "F6");
    }
}

#[test]
fn privacy_opt_out_stops_late_recent_writes_and_keeps_editor_local() {
    let root = sandbox();
    let path = root.path().join("private.json");
    let base = Preferences::default();
    let mut private = base.clone();
    private.remember_directory = false;
    private.editor = "local-editor".into();
    private
        .save_at(&path, SaveGroup::Settings(Box::new(base.clone())))
        .unwrap();
    let mut stale = base;
    stale.last = Some(root.path().to_owned());
    stale.save_at(&path, SaveGroup::Recent).unwrap();
    let current = Preferences::read(&path).unwrap().0;
    assert!(current.last.is_none());
    let export = root.path().join("safe.json");
    current
        .save_at(&path, SaveGroup::ExportSettings(export.clone()))
        .unwrap();
    assert!(!fs::read_to_string(export).unwrap().contains("local-editor"));
}

#[test]
fn help_does_not_advertise_a_reassigned_extract_key() {
    let root = sandbox();
    let mut ui = run(root.path(), true);
    ui.prefs.bindings.change(Cmd::Extract, "Alt+J").unwrap();
    ui.execute(Cmd::Help);
    let d = ui.dialogs.last().unwrap();
    for &lang in Language::ALL {
        let rows = d
            .messages
            .iter()
            .map(|(_, m)| m.render(lang))
            .collect::<Vec<_>>();
        assert!(!rows.iter().any(|s| s.contains("F6")));
        assert!(
            rows.iter()
                .any(|s| s.contains("Alt+J") && s.contains(Cmd::Extract.localized(lang)))
        );
    }
}

#[test]
fn compact_terminal_keeps_menus_and_dialog_actions_reachable() {
    let root = sandbox();
    let mut ui = run(root.path(), true);
    for &lang in &Language::ALL[1..] {
        ui.prefs.language = lang;
        for (w, h) in [(57, 15), (63, 19), (80, 24)] {
            let scene = Scene::build(&mut ui, w, h);
            assert!(!scene.small);
            assert!(scene.list.h >= 2);
            for i in 0..MENUS.len() {
                point(&scene, &Target::Menu(i));
                ui.select_menu(Menu::Main(i), 0, 0);
                for j in 0..ui.menu_snapshot.len() {
                    ui.menu_item = j;
                    point(&Scene::build(&mut ui, w, h), &Target::MenuItem(j));
                }
                ui.close_menu();
            }
            ui.execute(Cmd::Settings);
            let scene = Scene::build(&mut ui, w, h);
            point(&scene, &Target::Button(Button::Ok));
            point(&scene, &Target::Button(Button::Close));
            ui.close_dialog();
        }
    }
    assert!(Scene::build(&mut ui, 45, 12).small);
}

#[test]
fn desktop_drag_reorders_without_running_or_changing_terminal() {
    let root = sandbox();
    let mut ui = run(root.path(), false);
    let scene = frame(&mut ui);
    let (x, y) = point(&scene, &Target::Command(Cmd::Add));
    let (x2, y2) = point(&scene, &Target::Command(Cmd::Test));
    ui.pointer(&scene, x, y, Pointer::Left, Mods::default());
    ui.pointer(&scene, x2, y2, Pointer::Move, Mods::default());
    ui.pointer(&scene, x2, y2, Pointer::Up, Mods::default());
    settle(&mut ui);
    assert!(ui.dialogs.is_empty());
    let after = frame(&mut ui);
    assert_eq!(after.hit(x2, y2), Target::Command(Cmd::Add));
    let saved = Preferences::read(&Preferences::write_path()).unwrap().0;
    let mut tty = Ui::new(root.path(), true, saved);
    settle(&mut tty);
    assert_eq!(frame(&mut tty).hit(4, 2), Target::Command(Cmd::Add));
}

#[test]
fn file_pane_dividers_and_header_order_follow_the_displayed_scene() {
    let root = sandbox();
    for terminal in [false, true] {
        let mut ui = run(root.path(), terminal);
        let scene = frame(&mut ui);
        let (x, y) = point(&scene, &Target::Header(1));
        let (end, _) = point(&scene, &Target::Header(2));
        ui.pointer(&scene, x, y, Pointer::Left, Mods::default());
        ui.pointer(&scene, end, y, Pointer::Move, Mods::default());
        ui.pointer(&scene, end, y, Pointer::Up, Mods::default());
        let after = frame(&mut ui);
        assert!(point(&after, &Target::Header(2)).0 < point(&after, &Target::Header(1)).0);
        ui.focus = Focus::Header;
        ui.active = 0;
        keys(&mut ui, "right");
        assert_eq!(ui.active, 2);
        click(&mut ui, Target::Divider(2));
        click(&mut ui, Target::Divider(2));
        assert!(ui.prefs.resized[2]);
        keys(&mut ui, "alt-d");
        let scene = frame(&mut ui);
        let (x, y) = point(&scene, &Target::TreeDivider);
        let end = x - 3 * scene.unit;
        ui.pointer(&scene, x, y, Pointer::Left, Mods::default());
        ui.pointer(&scene, end, y, Pointer::Move, Mods::default());
        ui.pointer(&scene, end, y, Pointer::Up, Mods::default());
        assert!(frame(&mut ui).list.x < scene.list.x);
    }
}

#[test]
fn dialog_grip_resizes_within_window_without_losing_text() {
    let root = sandbox();
    let mut ui = run(root.path(), false);
    ui.execute(Cmd::Settings);
    ui.dialogs
        .last_mut()
        .unwrap()
        .set("settings_query", "preserve");
    let scene = Scene::build(&mut ui, 1100, 800);
    let (x, y) = point(&scene, &Target::ResizeDialog);
    ui.pointer(&scene, x, y, Pointer::Left, Mods::default());
    ui.pointer(&scene, x + 82, y - 112, Pointer::Move, Mods::default());
    ui.pointer(&scene, x + 82, y - 112, Pointer::Up, Mods::default());
    let after = Scene::build(&mut ui, 1100, 800);
    assert!(after.modal.w > scene.modal.w && after.modal.h < scene.modal.h);
    let small = Scene::build(&mut ui, 540, 480);
    assert!(small.modal.w <= 540 && small.modal.h <= 480);
    point(&small, &Target::Button(Button::Close));
    assert_eq!(ui.dialogs.last().unwrap().get("settings_query"), "preserve");
}

#[test]
#[cfg(any(windows, target_os = "linux"))]
fn writer_drafts_preserve_custom_names_and_writer_options() {
    let dir = sandbox();
    for terminal in [false, true] {
        let mut ui = run(dir.path(), terminal);
        focus(&mut ui, "说明.txt");
        ui.execute(Cmd::Add);
        let d = ui.dialogs.last_mut().unwrap();
        d.set("name", "manual.zip");
        for (format, expected, new) in [
            (Format::Zip, "", "2"),
            (Format::Seven, "", "3"),
            (Format::Rar, "", "4"),
            (Format::Zip, "2", "2"),
            (Format::Seven, "3", "3"),
        ] {
            let d = ui.dialogs.last_mut().unwrap();
            d.focus = d.fields.iter().position(|f| f.id == "format").unwrap();
            let Value::Option(_, idx) = &mut d.fields[d.focus].value else {
                panic!()
            };
            *idx = actions::FORMATS.iter().position(|v| *v == format).unwrap();
            ui.changed();
            let d = ui.dialogs.last_mut().unwrap();
            assert_eq!(d.get("name"), "manual.zip");
            let field = d.advanced.iter_mut().find(|f| f.id == "threads").unwrap();
            let Value::Edit(edit) = &mut field.value else {
                panic!()
            };
            assert_eq!(edit.text.as_str(), expected);
            edit.set(new);
        }
    }
}

#[test]
fn pack_pages_keep_focus_and_cancel_password_edits() {
    let dir = sandbox();
    for terminal in [false, true] {
        let mut ui = run(dir.path(), terminal);
        focus(&mut ui, "说明.txt");
        ui.execute(Cmd::Add);
        click(&mut ui, Target::PackPage(2));
        let index = ui.dialogs[0]
            .fields
            .iter()
            .position(|f| f.id == "include")
            .unwrap();
        click(&mut ui, Target::Field(index));
        ui.dialogs[0].set("include", "*.absent");
        ui.changed();
        ui.dialogs[0].set("include", "*.txt");
        ui.changed();
        ui.key("ctrl-pagedown", false);
        assert_eq!(ui.dialogs[0].pack_page, 3);
        ui.key("ctrl-pageup", false);
        assert_eq!(ui.dialogs[0].focus, index);
        assert_eq!(ui.dialogs[0].get("include"), "*.txt");
        let start = Instant::now();
        loop {
            ui.poll();
            if let Some(result) = ui.dialogs[0]
                .pack_preview
                .as_ref()
                .and_then(|state| state.result.as_ref())
            {
                let (count, paths) = result.as_ref().unwrap();
                assert_eq!(*count, 1);
                assert_eq!(paths, &["说明.txt"]);
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        click(&mut ui, Target::PackPage(0));
        ui.press(Button::SetPassword);
        ui.dialogs
            .last_mut()
            .unwrap()
            .set("pass", std::process::id().to_string());
        ui.key("escape", false);
        let Review::Add { encrypted, .. } = ui.review().unwrap() else {
            panic!()
        };
        assert!(!encrypted);
        assert_eq!(ui.dialogs.len(), 1);
    }
}

#[test]
fn smart_rename_rejects_stale_apply_and_never_writes_during_preview() {
    let root = sandbox();
    for terminal in [false, true] {
        let mut ui = run(&root.path().join("打印机驱动.zip"), terminal);
        ui.execute(Cmd::Extract);
        let d = ui.dialogs.last_mut().unwrap();
        d.fields.iter_mut().find(|f| f.id == "smart").unwrap().value = Value::Check(true);
        ui.changed();
        ui.press(Button::Ok);
        settle(&mut ui);
        let d = ui.dialogs.last_mut().unwrap();
        assert!(matches!(d.sheet, Sheet::Packing(_)), "{}", d.title);
        let target = PathBuf::from(d.get("path")).with_file_name("latest");
        for name in ["first", "second", "latest"] {
            ui.dialogs
                .last_mut()
                .unwrap()
                .set("path", target.with_file_name(name).display().to_string());
            ui.changed();
            ui.poll();
            assert!(ui.packing_button(Button::Apply).is_err());
        }
        let start = Instant::now();
        while !ui.dialogs.last().unwrap().lines.join("").contains("写入") {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(10));
            ui.poll();
        }
        assert!(!target.exists());
        ui.press(Button::Details);
        assert!(ui.dialogs.last().unwrap().windowed());
        ui.key("end", false);
        frame(&mut ui);
        ui.key("escape", false);
        if terminal {
            ui.key("enter", false);
            ui.key("enter", false);
            settle(&mut ui);
            assert!(target.is_dir());
        } else {
            ui.key("escape", false);
            assert!(!target.exists());
        }
    }
}

#[test]
fn destination_choices_preserve_an_explicit_smart_parent_and_selection() {
    let root = sandbox();
    for terminal in [true, false] {
        let mut ui = run(&root.path().join("打印机驱动.zip"), terminal);
        ui.execute(Cmd::Extract);
        let initial = ui.dialogs[0].get("path").to_owned();
        let parent = ui.dialogs[0].directory.clone();
        ui.press(Button::Roots);
        assert!(matches!(
            ui.dialogs.last().unwrap().sheet,
            Sheet::Destinations(_)
        ));
        ui.press(Button::Go);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while ui.picker_job.is_some() {
            ui.poll_picker();
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let d = ui.dialogs.last().unwrap();
        assert_eq!(d.get("path"), parent.to_string_lossy());
        if !terminal {
            assert!(d.lines[d.chosen].starts_with("[-]"));
        }
        ui.key("escape", false);
        assert_eq!(ui.dialogs[0].get("path"), initial);
        let toggle = |ui: &mut Ui| {
            let d = &mut ui.dialogs[0];
            d.focus = d.fields.iter().position(|f| f.id == "smart").unwrap();
            ui.key("space", false);
        };
        toggle(&mut ui);
        assert_eq!(Path::new(ui.dialogs[0].get("path")), parent);
        toggle(&mut ui);
        assert_eq!(ui.dialogs[0].get("path"), initial);
        toggle(&mut ui);
        ui.dialogs[0].set("path", initial.clone());
        ui.changed();
        let Review::Extract { request, .. } = ui.review().unwrap() else {
            panic!()
        };
        assert_eq!(request.dest, Path::new(&initial));
        assert_eq!(request.conflict, Conflict::Fail);
        ui.dialogs[0].set("path", "素");
        ui.dialogs[0].focus = 0;
        ui.key("alt-/", false);
        let start = Instant::now();
        while ui.dialogs.last().unwrap().destination_read.is_some() {
            ui.poll();
            assert!(start.elapsed().as_secs() < 5);
            std::thread::yield_now();
        }
        ui.key("end", false);
        ui.key("enter", false);
        assert!(Path::new(ui.dialogs[0].get("path")).ends_with("素材"));
    }
}

#[test]
fn shrinking_a_list_preserves_visible_cursor_and_independent_scroll() {
    let root = tempfile::tempdir().unwrap();
    for n in 0..64 {
        fs::write(root.path().join(format!("item-{n}")), b"x").unwrap();
    }
    for terminal in [true, false] {
        let mut ui = run(root.path(), terminal);
        let (w, h) = if terminal { (120, 32) } else { (1000, 800) };
        Scene::build(&mut ui, w, h);
        ui.key("end", false);
        assert_eq!(ui.browser.pos.cursor, 64);
        let previous = ui.page;
        frame(&mut ui);
        assert!(ui.page < previous);
        assert_eq!(ui.browser.pos.top + ui.page, 65);
        ui.browser.scroll(-40, ui.page);
        let top = ui.browser.pos.top;
        Scene::build(&mut ui, w, h);
        assert_eq!(ui.browser.pos.top, top);
        assert_eq!(ui.browser.pos.cursor, 64);
    }
}
