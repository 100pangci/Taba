//! Only desktop invocations enter this channel. IPC threads never manipulate
//! GPUI state, and the window loop never waits for a sender.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use taba_core::{
    Code, Error,
    integration::Launch,
    queue::desktop::{self, Instance},
};

struct Recent(AnyWindowHandle);
impl Global for Recent {}

pub(super) fn activated(window: &Window, cx: &mut App) {
    cx.set_global(Recent(window.window_handle()));
}

struct Delivery {
    request: Launch,
    waiting: Arc<AtomicBool>,
    ack: mpsc::SyncSender<taba_core::Result<()>>,
}

fn busy() -> Error {
    Error::msg(Code::Conflict, "integration.busy")
}
fn unavailable() -> Error {
    Error::msg(Code::Unsupported, "integration.unavailable")
}

fn receive(sender: &async_channel::Sender<Delivery>, request: Launch) -> taba_core::Result<()> {
    let (ack, receipt) = mpsc::sync_channel(1);
    let waiting = Arc::new(AtomicBool::new(true));
    sender
        .try_send(Delivery {
            request,
            waiting: waiting.clone(),
            ack,
        })
        .map_err(|_| busy())?;
    match receipt.recv_timeout(Duration::from_secs(2)) {
        Ok(result) => result,
        Err(_) => {
            // A request that has timed out in the channel may no longer
            // create a window later when a blocked event loop recovers.
            waiting.store(false, Ordering::Release);
            Err(busy())
        }
    }
}

fn target(cx: &App) -> Option<(AnyWindowHandle, Entity<Desktop>)> {
    let recent = cx.try_global::<Recent>().map(|last| last.0);
    cx.active_window()
        .into_iter()
        .chain(recent)
        .chain(cx.windows())
        .find_map(|handle| {
            let view = handle
                .read::<gpui_kit::base::Root, _, _>(cx, |root, cx| {
                    root.read(cx).view().clone().downcast::<Desktop>().ok()
                })
                .ok()??;
            Some((handle, view))
        })
}

pub(super) fn dispatch(request: Launch, cx: &mut App) -> Task<taba_core::Result<()>> {
    let Some((window, view)) = target(cx) else {
        return Task::ready(Err(unavailable()));
    };
    let current = view.read(cx);
    let separate = request.new_window
        || current.detaching
        || current.ui.exit
        || current.ui.busy()
        || current.ui.is_loading()
        || current.ui.menu.is_some()
        || current.ui.capture.is_some()
        || current.ui.native.is_some()
        || !current.ui.dialogs.is_empty()
        || current
            .edit
            .as_ref()
            .is_some_and(|(_, _, input)| input.read(cx).is_composing());
    if separate {
        let mut ui = match Ui::from_launch(request, current.ui.prefs.clone()) {
            Ok(ui) => ui,
            Err(error) => return Task::ready(Err(error)),
        };
        ui.resume_edits();
        let opening = open_desktop_window(ui, true, None, cx);
        return cx.spawn(async move |cx| {
            let (handle, _) = opening.await.map_err(|_| unavailable())?;
            handle
                .update(cx, |_, window, cx| {
                    window.activate_window();
                    cx.activate(true);
                })
                .map_err(|_| unavailable())
        });
    }
    let result = window
        .update(cx, move |_, window, cx| {
            view.update(cx, |this, cx| {
                this.pull(cx);
                this.ui.open_launch(request)?;
                this.sync(window, cx);
                window.activate_window();
                cx.activate(true);
                cx.notify();
                Ok(())
            })
        })
        .unwrap_or_else(|_| Err(unavailable()));
    Task::ready(result)
}

pub(super) struct Inbox(async_channel::Receiver<Delivery>);

impl Inbox {
    pub fn start(self, cx: &mut App) {
        cx.spawn(async move |cx| {
            while let Ok(delivery) = self.0.recv().await {
                if delivery.waiting.swap(false, Ordering::AcqRel) {
                    let opened = cx.update(|cx| dispatch(delivery.request, cx));
                    let _ = delivery.ack.send(opened.await);
                }
            }
        })
        .detach();
    }
}

#[cfg(target_os = "linux")]
fn check_display() -> taba_core::Result<()> {
    // GPUI panics if the initial display connection fails. Probe only for a
    // new instance, in GPUI's backend order. An inherited WAYLAND_SOCKET is
    // single-use and must be left for GPUI itself.
    let connected = if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        std::env::var_os("WAYLAND_SOCKET").is_some()
            || wayland_client::Connection::connect_to_env().is_ok()
    } else {
        x11rb::xcb_ffi::XCBConnection::connect(None).is_ok()
    };
    if !connected {
        return Err(Error::msg(Code::Io, "cli.display_connect"));
    }
    Ok(())
}

pub(super) fn run(request: Launch) -> taba_core::Result<()> {
    let start = std::time::Instant::now();
    let measure = std::env::var_os("TABA_STARTUP_PROBE").is_some_and(|v| v == "1")
        && request.paths.len() == 1;
    request.validate()?;
    let (send, recv) = async_channel::bounded(4);
    let instance = if measure || request.paths.iter().any(|path| path.to_str().is_none()) {
        // The desktop wire format is UTF-8. Keep raw local names in this
        // process instead of replacing bytes during a forward.
        Instance::Independent
    } else {
        desktop::connect_or_listen(&request, move |launch| receive(&send, launch))?
    };
    let inbox = match &instance {
        Instance::Forwarded => return Ok(()),
        Instance::Primary(_) => Some(Inbox(recv)),
        Instance::Independent => None,
    };
    #[cfg(target_os = "linux")]
    check_display()?;
    let mut ui = Ui::from_launch(request, Preferences::load())?;
    ui.resume_edits();
    super::desktop(ui, measure.then_some(start), inbox);
    drop(instance);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Arc, AtomicBool, Code, Delivery, Launch, mpsc, receive};
    #[test]
    fn a_closed_or_full_channel_never_acknowledges() {
        let request = Launch {
            action: taba_core::integration::Action::Open,
            paths: vec![],
            new_window: false,
        };
        let (tx, rx) = async_channel::bounded(1);
        let (ack, _) = mpsc::sync_channel(1);
        tx.try_send(Delivery {
            ack,
            request: request.clone(),
            waiting: Arc::new(AtomicBool::new(true)),
        })
        .unwrap();
        assert_eq!(
            receive(&tx, request.clone()).unwrap_err().code,
            Code::Conflict
        );
        drop(rx);
        assert_eq!(receive(&tx, request).unwrap_err().code, Code::Conflict);
    }
}
