//! Direct3D scene regression. No screen capture, desktop input or shown windows.
//! Build controllers from files, render their actual GPUI tree and read back
//! only the test render target. No password is entered in this test.
use super::{Desktop, Duration, PathBuf, Preferences, Ui};
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use std::{fs, path::Path, time::Instant};
use taba_classic::{Button, Cmd, Format, Phase, Place, Sheet, Travel};

fn settle(ui: &mut Ui) {
    let start = Instant::now();
    while ui.is_loading() || ui.busy() {
        ui.poll();
        assert!(start.elapsed() < Duration::from_secs(12));
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn fixture(root: &Path, name: &str) -> Ui {
    let archive = root.join("打印机驱动.zip");
    let entry = matches!(
        name,
        "folder"
            | "extract"
            | "delete"
            | "menu"
            | "preview"
            | "info"
            | "conflict"
            | "search"
            | "tasks"
            | "task-record"
            | "history"
            | "overwrite"
    );
    let source = if name == "error" {
        root.join("损坏.zip")
    } else if entry {
        archive.clone()
    } else {
        root.to_owned()
    };
    let prefs = if name == "seven" {
        Preferences {
            format: Format::Seven,
            ..Preferences::default()
        }
    } else {
        Preferences::default()
    };
    let mut ui = Ui::new(&source, false, prefs);
    settle(&mut ui);
    if name == "error" {
        settle(&mut ui);
    }
    if entry {
        ui.navigate(
            Place {
                source: archive,
                chain: Vec::new(),
                base: "Drivers/x64".into(),
            }
            .into(),
            Travel::Visit,
            None,
        );
        settle(&mut ui);
        ui.browser.toggle(1);
        ui.browser.toggle(2);
        ui.browser.cursor(2, false);
    }
    match name {
        "add" | "advanced" | "seven" => {
            for source in ["素材", "说明.txt"] {
                ui.browser.toggle(ui.browser.view.pos(source).unwrap());
            }
            ui.execute(Cmd::Add);
            if name != "add" {
                ui.press(Button::Advanced);
                if name == "seven" {
                    ui.key("right", false);
                    ui.key("right", false);
                    ui.key("tab", false);
                    ui.key("right", false);
                }
            }
        }
        "folder" | "main" | "error" => (),
        "layout" => ui.execute(Cmd::Layout),
        "settings" => ui.execute(Cmd::Settings),
        "history" => {
            ui.execute(Cmd::Up);
            settle(&mut ui);
            ui.execute(Cmd::Up);
            settle(&mut ui);
            ui.execute(Cmd::Up);
            settle(&mut ui);
            ui.execute(Cmd::History);
            ui.key("down", false);
        }
        "retry" => {
            ui.browser
                .cursor(ui.browser.view.pos("说明.txt").unwrap(), false);
            ui.execute(Cmd::Add);
            ui.dialogs[0].set("name", "打印机驱动.zip");
            ui.changed();
            ui.press(Button::Ok);
            settle(&mut ui);
            assert!(ui.dialogs[0].error.contains("修改文件名"));
        }
        "tasks" | "task-record" => {
            for cmd in [Cmd::Test, Cmd::Preview, Cmd::Delete] {
                ui.execute(cmd);
                settle(&mut ui);
                ui.close_dialog();
            }
            ui.execute(Cmd::Tasks);
            assert_eq!(ui.dialogs[0].lines.len(), 3);
            ui.key("end", false);
            if name == "task-record" {
                ui.key("enter", false);
                assert_eq!(ui.dialogs.last().unwrap().title, "任务记录");
            }
        }
        "overwrite" => {
            ui.execute(Cmd::Extract);
            ui.dialogs[0].set("path", root.join("素材").display().to_string());
            for k in ["tab", "tab", "tab", "left"] {
                ui.key(k, false)
            }
            ui.press(Button::Ok);
            assert!(matches!(
                ui.dialogs.last().unwrap().sheet,
                Sheet::ConfirmOverwrite
            ));
        }
        "info" => ui.execute(Cmd::Info),
        "help" => ui.execute(Cmd::Help),
        "search" => {
            ui.execute(Cmd::Find);
            ui.editor().unwrap().insert("说明");
            ui.press(Button::Ok);
            settle(&mut ui);
            assert!(ui.browser.view.location.filter.is_some());
        }
        "conflict" => {
            ui.execute(Cmd::Extract);
            let d = ui.dialogs.last_mut().unwrap();
            d.set("path", root.join("素材").display().to_string());
            ui.press(Button::Ok);
            let start = Instant::now();
            while ui
                .dialogs
                .last()
                .is_none_or(|d| !matches!(d.sheet, Sheet::Conflict))
            {
                ui.poll();
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        "extract" => ui.execute(Cmd::Extract),
        "delete" => {
            ui.execute(Cmd::Delete);
            settle(&mut ui);
            assert!(matches!(
                ui.dialogs.last().unwrap().sheet,
                Sheet::Delete { .. }
            ));
        }
        "menu" => ui.execute(Cmd::Actions),
        "progress" => {
            ui.browser
                .cursor(ui.browser.view.pos("随机数据.bin").unwrap(), false);
            ui.execute(Cmd::Add);
            ui.press(Button::Ok);
            let start = Instant::now();
            while ui.progress().is_none_or(|p| p.bytes < 524288) {
                ui.poll();
                assert!(start.elapsed() < Duration::from_secs(8));
                std::thread::yield_now();
            }
            ui.press(Button::Pause);
            while ui.progress().is_none_or(|p| p.phase != Phase::Paused) {
                ui.poll();
                assert!(start.elapsed() < Duration::from_secs(8));
                std::thread::yield_now();
            }
        }
        "preview" => {
            ui.browser
                .cursor(ui.browser.view.pos("Drivers/x64/说明.txt").unwrap(), false);
            ui.execute(Cmd::Preview);
            let start = Instant::now();
            while ui.busy() {
                ui.poll();
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::yield_now();
            }
        }
        _ => unreachable!(),
    }
    ui
}

#[test]
#[ignore = "Requires Windows D3D11. Writes only Taba's own off-screen textures."]
fn offscreen_windows_frames() {
    let dll = taba_core::backend_path();
    fs::create_dir_all(dll.parent().unwrap()).unwrap();
    if !dll.is_file() {
        fs::copy("../../engine/7z.dll", dll).unwrap();
    }
    fs::create_dir_all("../../qa").unwrap();
    let sandbox = tempfile::Builder::new()
        .prefix("窗口回归-")
        .tempdir_in("../../qa")
        .unwrap();
    let root = std::path::absolute(sandbox.path()).unwrap();
    fs::copy(
        "../taba-core/tests/data/打印机驱动.zip",
        root.join("打印机驱动.zip"),
    )
    .unwrap();
    fs::create_dir_all(root.join("素材/空目录")).unwrap();
    fs::write(root.join("素材/日本語.txt"), "説明書").unwrap();
    fs::write(root.join("素材/打印机.inf"), "本地已有的说明文件").unwrap();
    fs::write(root.join("说明.txt"), "打包说明").unwrap();
    fs::write(root.join("损坏.zip"), "incomplete").unwrap();
    let mut state = 0x4241_3829u32;
    let mut f = fs::File::create_new(root.join("随机数据.bin")).unwrap();
    use std::io::Write;
    for _ in 0..48 {
        let mut buf = vec![0; 256 * 1024];
        for block in buf.as_chunks_mut::<4>().0 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            block.copy_from_slice(&state.to_le_bytes());
        }
        f.write_all(&buf).unwrap();
    }
    drop(f);
    let out = PathBuf::from("../../evidence/gpui-d3d11");
    fs::create_dir_all(&out).unwrap();
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    let finished = done.clone();
    let first_checks = std::rc::Rc::new(std::cell::Cell::new(0));
    let checked = first_checks.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.spawn(async move |cx| {
                for (w, h) in [(1000, 660), (800, 520)] {
                    let initial = fixture(&root, "main");
                    let window = cx.update(|cx| {
                        let bounds = Bounds::centered(None, size(px(w as f32), px(h as f32)), cx);
                        gpui_kit::open_window(
                            WindowOptions {
                                focus: false,
                                show: false,
                                window_bounds: Some(WindowBounds::Windowed(bounds)),
                                ..Default::default()
                            },
                            cx,
                            move |win, cx| cx.new(|cx| Desktop::new(initial, win, cx)),
                        )
                    });
                    let (window, view) = window.await.expect("offscreen window");
                    window
                        .update(cx, |_, win, _| win.resize(size(px(w as f32), px(h as f32))))
                        .unwrap();
                    // Windows reports the new client size asynchronously for a hidden HWND.
                    // Test the first drawable frame, without waiting for any image load.
                    let resize_start = Instant::now();
                    while !window.update(cx, |_,win,_| {
                        let actual=win.viewport_size();
                        actual.width>=px(w as f32-0.5) && actual.height>=px(h as f32-0.5)
                    }).unwrap() && resize_start.elapsed()<Duration::from_secs(2) {
                        cx.background_executor().timer(Duration::from_millis(2)).await;
                    }
                    for name in [
                        "main", "folder", "extract", "add", "advanced", "layout", "progress",
                        "error", "delete", "preview", "menu", "conflict", "seven", "info",
                        "search", "help", "settings", "retry", "tasks", "task-record", "overwrite","history",
                    ] {
                        let ui = fixture(&root, name);
                        assert!(!ui.dialogs.iter().any(|d| d.show));
                        window
                            .update(cx, |_, win, cx| {
                                view.update(cx, |v, cx| {
                                    v.ui = ui;
                                    v.edit = None;
                                    v.sync(win, cx);
                                });
                                win.draw(cx).clear(cx);
                                // Test the very first draw, before any timer or async
                                // asset completion. Only inspect our own render target.
                                if name == "main" {
                                    let first = win.render_to_image().expect("first D3D11 frame");
                                    let scale = win.scale_factor();
                                    let to_px = |logical: i32| (logical as f32 * scale).round() as u32;
                                    let mut count = 0;
                                    for tile in &view.read(cx).scene.tiles {
                                        let taba_classic::Decoration::Tool(index, _) = tile.decoration else { continue };
                                        let a = tile.area;
                                        let mut ink = 0;
                                        for y in to_px(a.y+3)..to_px(a.y+37) {
                                            for x in to_px(a.x+a.w/2-17)..to_px(a.x+a.w/2+17) {
                                                let pixel = first.get_pixel(x, y).0;
                                                let rgb = &pixel[..3];
                                                if rgb.iter().max().unwrap()-rgb.iter().min().unwrap() > 30 {
                                                    ink+=1;
                                                }
                                            }
                                        }
                                        if ink > 50 {
                                            count += 1;
                                        } else {eprintln!("missing color in toolbar icon {index:?} ({ink} pixels)");}
                                    }
                                    checked.set(checked.get()+count);
                                    let scene = &view.read(cx).scene;
                                    eprintln!("initial viewport {}x{} with {} tiles",scene.w,scene.h,scene.tiles.len());
                                    eprintln!("D3D11 first frame: {count} toolbar icons present at {w}x{h}");
                                }
                            })
                            .unwrap();
                        cx.background_executor()
                            .timer(Duration::from_millis(80))
                            .await;
                        window
                            .update(cx, |_, win, cx| {
                                win.draw(cx).clear(cx);
                                let image = win.render_to_image().expect("GPU texture readback");
                                let (pw, ph) = image.dimensions();
                                assert!(pw >= w && ph >= h);
                                image.save(out.join(format!("{name}-{w}.png"))).unwrap();
                                eprintln!(
                                    "D3D11 offscreen {name} {w}x{h}, {pw}x{ph} pixels, scale {}",
                                    win.scale_factor()
                                );
                            })
                            .unwrap();
                    }
                    // Keep the first hidden render target until both sizes are complete.
                }
                finished.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    assert!(done.get());
    assert_eq!(
        first_checks.get(),
        14,
        "all seven icons must be visible at both sizes"
    );
    assert!(!sandbox.path().join("随机数据.zip").exists());
    assert_eq!(
        fs::read_to_string(sandbox.path().join("素材/打印机.inf")).unwrap(),
        "本地已有的说明文件"
    );
}
