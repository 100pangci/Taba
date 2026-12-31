//! Thin native, copy-only file transfer adapters. The platform deals in
//! files, never an association command, shell string or text fallback.
use gpui::Window;
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
};
use taba_classic::{
    Cmd, DropZone, Error, FileRequest, Pointer, Result, Scene, SendKind, Target, Ui,
    transfer::{FileSet, Sweeper},
};
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

fn unavailable() -> Error {
    Error::option("transfer.unavailable")
}
fn stale() -> Error {
    Error::option("transfer.stale")
}
fn empty() -> Error {
    Error::option("transfer.empty")
}

enum Event {
    Read(u64, Result<Vec<PathBuf>>),
    Published(u64, SendKind, Result<()>),
    Lost(u64, bool),
    #[cfg(target_os = "linux")]
    SendFailed(u64, Error),
    Hover(u64, f32, f32),
    Leave(u64),
    Drop(u64, Result<Vec<PathBuf>>),
    Failed,
}
trait Driver {
    fn poll(&mut self, _window: &Window) {}
    fn request(&mut self, request: FileRequest);
    fn physical(&self) -> bool {
        true
    }
}

struct Hover {
    id: u64,
    generation: u64,
    zone: DropZone,
}

pub(super) struct Bridge {
    driver: Box<dyn Driver>,
    rx: mpsc::Receiver<Event>,
    hover: Option<Hover>,
    sweeper: Sweeper,
    send_pending: bool,
    shell: Option<mpsc::Sender<Event>>,
}
impl Bridge {
    pub fn attach(window: &Window, ui: &mut Ui) -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let (tx, rx) = mpsc::channel();
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let raw = HasWindowHandle::window_handle(window).ok()?.as_raw();
        let (driver, shell): (Box<dyn Driver>, _) = match raw {
            #[cfg(target_os = "linux")]
            RawWindowHandle::Xcb(handle) => {
                // Some compositors send Xdnd directly to the application
                // window. Validate those drops on the X worker as well.
                let (send, direct) = mpsc::channel();
                (
                    Box::new(x11::X11::open(handle.window.get(), tx, direct)),
                    Some(send),
                )
            }
            #[cfg(target_os = "linux")]
            RawWindowHandle::Wayland(handle) => {
                (Box::new(wayland::Wayland::open(window, handle, tx)?), None)
            }
            #[cfg(windows)]
            RawWindowHandle::Win32(handle) => (
                Box::new(windows::Windows::open(handle.hwnd.get(), tx.clone())),
                Some(tx),
            ),
            _ => return None,
        };
        ui.enable_file_transfers();
        Some(Self {
            driver,
            rx,
            hover: None,
            sweeper: Sweeper::start(),
            send_pending: false,
            shell,
        })
    }
    pub fn send(&mut self, ui: &mut Ui) {
        while let Some(request) = ui.take_file_request() {
            match &request {
                FileRequest::Begin(_, SendKind::Drag) => self.send_pending = true,
                FileRequest::Publish(_, kind, files) => {
                    if *kind == SendKind::Drag {
                        self.send_pending = false;
                    }
                    self.sweeper.track(files);
                }
                _ => (),
            }
            self.driver.request(request);
        }
    }
    pub fn accepts_shell(&self) -> bool {
        self.shell.is_some()
    }
    pub fn shell_hover(&self, x: f32, y: f32) {
        if let Some(shell) = &self.shell {
            let _ = shell.send(Event::Hover(0, x, y));
        }
    }
    pub fn shell_drop(&self, paths: Vec<PathBuf>) {
        if let Some(shell) = &self.shell {
            let _ = shell.send(Event::Drop(0, Ok(paths)));
        }
    }
    pub fn shell_exit(&self) {
        if let Some(shell) = &self.shell {
            let _ = shell.send(Event::Leave(0));
        }
    }
    pub fn fast(&self) -> bool {
        self.hover.is_some() || self.send_pending
    }
    pub fn drag_start(&mut self, ui: &mut Ui, x: i32, y: i32, event: Pointer, width: i32) -> bool {
        if event == Pointer::Up && self.send_pending {
            self.send_pending = false;
            ui.cancel_file_drag();
        }
        if event == Pointer::Move
            && let Some(c) = &ui.capture
            && !c.right
            && let Target::Row(index) = c.target
            && index > 0
            // Leave an upward drag inside a tabbed window to the tab strip.
            // Sideways/outward drags still initiate the native offer.
            && !(ui.tab_count() > 1 && (0..c.at.1).contains(&y) && (0..width).contains(&x))
            && ((x - c.at.0).abs() >= 7 || (y - c.at.1).abs() >= 7)
        {
            return ui.start_file_drag(index);
        }
        false
    }
    pub fn zone(&self) -> Option<DropZone> {
        self.hover.as_ref().map(|h| h.zone)
    }
    pub fn poll(&mut self, window: &Window, ui: &mut Ui, scene: &Scene) -> bool {
        self.driver.poll(window);
        let mut update = false;
        let scale = if self.driver.physical() {
            window.scale_factor()
        } else {
            1.
        };
        for event in self.rx.try_iter().take(256) {
            let mut changed = true;
            let label = match event {
                Event::Read(id, items) => {
                    ui.files_read(id, items);
                    "read"
                }
                Event::Published(id, kind, res) => {
                    let ok = res.is_ok();
                    ui.offer_feedback(id, kind, res);
                    if ok { "published" } else { "publish-failed" }
                }
                Event::Lost(id, ok) => {
                    ui.offer_ended(id, ok);
                    if ok { "finished" } else { "released" }
                }
                #[cfg(target_os = "linux")]
                Event::SendFailed(id, error) => {
                    ui.offer_send_failed(id, error);
                    "send-failed"
                }
                Event::Hover(id, x, y) => {
                    // ID 0 is reserved for logical GPUI coordinates.
                    let scale = if id == 0 { 1. } else { scale };
                    let zone = zone(ui, scene, (x / scale) as i32, (y / scale) as i32);
                    if let Some(h) = self.hover.as_mut().filter(|h| h.id == id) {
                        changed = h.zone != zone;
                        h.zone = zone;
                    } else {
                        self.hover = Some(Hover {
                            id,
                            zone,
                            generation: ui.browser.generation,
                        });
                    }
                    "hover"
                }
                Event::Leave(id) => {
                    if self.hover.as_ref().is_some_and(|v| v.id == id) {
                        self.hover = None;
                    }
                    "leave"
                }
                Event::Drop(id, items) => {
                    if let Some(h) = self.hover.take().filter(|v| v.id == id) {
                        ui.receive_files(h.zone, h.generation, items);
                    }
                    "drop"
                }
                Event::Failed => {
                    self.hover = None;
                    ui.message = ui.language().diagnostic(&unavailable());
                    "unavailable"
                }
            };
            if changed && std::env::var_os("TABA_UI_PROBE").is_some() {
                eprintln!("TABA_UI files {label} zone={:?}", self.zone());
            }
            update |= changed;
        }
        if self.send_pending && !ui.busy() {
            self.send_pending = false;
        }
        update
    }
}

fn zone(ui: &Ui, scene: &Scene, x: i32, y: i32) -> DropZone {
    if ui.browser.archive().is_none() && matches!(scene.hit(x, y), Target::Command(Cmd::Add)) {
        return DropZone::Create;
    }
    if y < scene.list.y {
        return DropZone::Open;
    }
    if ui.browser.archive().is_some() {
        DropZone::Append
    } else {
        DropZone::Disk
    }
}

#[cfg(target_os = "linux")]
const URI: &str = "text/uri-list";
#[cfg(target_os = "linux")]
const GNOME: &str = "x-special/gnome-copied-files";
#[cfg(target_os = "linux")]
const KDE: &str = "application/x-kde-cutselection";
#[cfg(target_os = "linux")]
fn encoded(files: &FileSet, mime: &str) -> Option<Arc<[u8]>> {
    match mime {
        URI => Some(files.uris()),
        GNOME => {
            let mut bytes = b"copy\n".to_vec();
            bytes.extend(files.uris().iter().filter(|&&b| b != b'\r'));
            Some(bytes.into())
        }
        KDE => Some(Arc::from(&b"0"[..])),
        _ => None,
    }
}
