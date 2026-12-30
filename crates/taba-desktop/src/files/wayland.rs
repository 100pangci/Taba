//! Use a separate data device on the GPUI Wayland connection. A second
//! display connection cannot use the window's pointer grab. The compositor
//! owns input routing; no data-control privilege or clipboard helper process
//! is needed. GPUI reads the socket. We only dispatch our own pending events.
use super::*;
use manager::DndAction;
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle, WaylandWindowHandle};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsFd, AsRawFd},
    os::unix::fs::FileTypeExt,
    sync::Weak,
    time::{Duration, Instant},
};
use taba_core::transfer::{MAX_BYTES, parse_uris};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    backend::{Backend, ObjectId},
    delegate_noop, event_created_child,
    protocol::{
        wl_data_device as device, wl_data_device_manager as manager, wl_data_offer as offer,
        wl_data_source as source, wl_keyboard, wl_pointer, wl_registry, wl_seat,
        wl_surface::WlSurface,
    },
};
type Data = Vec<PathBuf>;
type Reader = (u64, bool, Result<Option<Data>>);

pub(super) struct Wayland {
    queue: EventQueue<State>,
    connection: Connection,
    state: State,
}
struct State {
    surface: WlSurface,
    manager: Option<manager::WlDataDeviceManager>,
    seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    device: Option<device::WlDataDevice>,
    serial: Option<u32>,
    button: Option<u32>,
    focused: bool,
    over: bool,
    epoch: u64,
    intent: Option<(u64, u64, u32)>,
    clipboard: Option<Owned>,
    drag: Option<Owned>,
    candidate: Option<Offer>,
    selected: Option<Offer>,
    landing: Option<Landing>,
    sequence: u64,
    selection_read: Option<(u64, u64)>,
    events: mpsc::Sender<Event>,
    tx: mpsc::Sender<Reader>,
    rx: mpsc::Receiver<Reader>,
    session: Arc<()>,
    workers: Vec<std::thread::JoinHandle<()>>,
}
struct Offer {
    lifetime: Arc<()>,
    object: offer::WlDataOffer,
    mime: Option<&'static str>,
    copy: bool,
}
impl Drop for Offer {
    fn drop(&mut self) {
        self.object.destroy();
    }
}
struct Landing {
    id: u64,
    offer: Offer,
    dropped: bool,
    requested_again: bool,
    data: Option<Result<Data>>,
}
struct Owned {
    lifetime: Arc<()>,
    source: source::WlDataSource,
    id: u64,
    files: Arc<FileSet>,
}
impl Drop for Owned {
    fn drop(&mut self) {
        self.source.destroy();
    }
}

impl Wayland {
    pub fn open(
        window: &Window,
        handle: WaylandWindowHandle,
        events: mpsc::Sender<Event>,
    ) -> Option<Self> {
        let RawDisplayHandle::Wayland(display) =
            HasDisplayHandle::display_handle(window).ok()?.as_raw()
        else {
            return None;
        };
        // SAFETY: GPUI owns wl_display for the lifetime of its application.
        // This adapter is window-local and only used on that window's thread.
        // No Wayland proxy is ever captured by an I/O worker. The guest
        // backend does not disconnect or dispatch the host event queue.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        // SAFETY: window_handle is a live wl_surface borrowed from the same
        // GPUI window. It is used for identity and start_drag only. We never
        // destroy this proxy or use it after the window closes.
        let id =
            unsafe { ObjectId::from_ptr(WlSurface::interface(), handle.surface.as_ptr().cast()) }
                .ok()?;
        let surface = WlSurface::from_id(&connection, id).ok()?;
        let queue = connection.new_event_queue();
        connection.display().get_registry(&queue.handle(), ());
        let (tx, rx) = mpsc::channel();
        let state = State {
            surface,
            manager: None,
            seat: None,
            keyboard: None,
            pointer: None,
            device: None,
            serial: None,
            button: None,
            focused: false,
            over: false,
            epoch: 0,
            intent: None,
            clipboard: None,
            drag: None,
            candidate: None,
            selected: None,
            landing: None,
            sequence: 0,
            selection_read: None,
            events,
            tx,
            rx,
            session: Arc::new(()),
            workers: Vec::new(),
        };
        let _ = connection.flush();
        Some(Self {
            queue,
            connection,
            state,
        })
    }
    fn dispatch(&mut self) {
        self.state.workers.retain(|w| !w.is_finished());
        if self.queue.dispatch_pending(&mut self.state).is_err() {
            self.state.emit(Event::Failed);
        }
        while let Ok((id, drag, result)) = self.state.rx.try_recv() {
            if drag {
                self.state.drag_read(id, result);
            } else if let Some((requested, epoch)) = self.state.selection_read
                && requested == id
            {
                self.state.selection_read = None;
                let result = if epoch == self.state.epoch {
                    result.and_then(|data| data.ok_or_else(|| Error::option("transfer.empty")))
                } else {
                    Err(stale())
                };
                self.state.emit(Event::Read(id, result));
            }
        }
        let _ = self.connection.flush();
    }
}
impl Driver for Wayland {
    fn physical(&self) -> bool {
        false
    }
    fn poll(&mut self, _window: &Window) {
        self.dispatch();
    }
    fn request(&mut self, request: FileRequest) {
        self.dispatch();
        let s = &mut self.state;
        match request {
            FileRequest::Begin(id, kind) => {
                let serial = match kind {
                    SendKind::Clipboard => s.serial,
                    SendKind::Drag => s.button,
                };
                s.intent = serial.map(|v| (id, s.epoch, v));
            }
            FileRequest::Publish(id, kind, files) => {
                let result = s.publish(id, kind, files, &self.queue.handle());
                s.emit(Event::Published(id, kind, result));
            }
            FileRequest::CancelDrag => {
                if let Some(prev) = s.drag.take() {
                    s.emit(Event::Lost(prev.id, false))
                }
            }
            FileRequest::Read(id) => {
                // A superseding request revokes the previous pipe, even
                // when the compositor is still offering the same selection.
                let ok = s
                    .selected
                    .as_mut()
                    .and_then(|v| {
                        v.lifetime = Arc::new(());
                        v.mime
                            .map(|mime| (v.object.clone(), mime, Arc::downgrade(&v.lifetime)))
                    })
                    .is_some_and(|(object, mime, lifetime)| {
                        s.receive(id, false, &object, mime, lifetime).is_ok()
                    });
                if ok {
                    s.selection_read = Some((id, s.epoch));
                } else {
                    s.selection_read = None;
                    s.emit(Event::Read(id, Err(empty())))
                }
            }
        }
        let _ = self.connection.flush();
    }
}
impl Drop for Wayland {
    fn drop(&mut self) {
        let s = &mut self.state;
        s.session = Arc::new(());
        s.drag = None;
        s.clipboard = None;
        s.selected = None;
        s.candidate = None;
        s.landing = None;
        // All offer tokens are revoked. Nonblocking workers wake within
        // a poll interval and drop the last file-set lease on their way out.
        for worker in s.workers.drain(..) {
            let _ = worker.join();
        }
        if let Some(d) = s.device.take() {
            d.release();
        }
        if let Some(k) = s.keyboard.take() {
            k.release();
        }
        if let Some(p) = s.pointer.take() {
            p.release();
        }
        if let Some(seat) = s.seat.take()
            && seat.version() >= 5
        {
            seat.release();
        }
        let _ = self.connection.flush();
    }
}

impl State {
    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }
    fn publish(
        &mut self,
        id: u64,
        kind: SendKind,
        files: Arc<FileSet>,
        q: &QueueHandle<Self>,
    ) -> Result<()> {
        let (_, epoch, serial) = self
            .intent
            .take()
            .filter(|(i, _, _)| *i == id)
            .ok_or_else(stale)?;
        let manager = self.manager.as_ref().ok_or_else(unavailable)?;
        let device = self.device.as_ref().ok_or_else(unavailable)?;
        match kind {
            SendKind::Clipboard if !self.focused || self.epoch != epoch => return Err(stale()),
            SendKind::Drag if self.button != Some(serial) || self.drag.is_some() => {
                return Err(stale());
            }
            _ => (),
        }
        // A soft quota can shrink *new* pipes to two pages. Fail before
        // replacing the selection, without waiting on the UI thread. The
        // actual receiver's descriptor still needs its own reservation.
        let need = files.uris().len().saturating_add(5).min(BRIDGE_BLOCK);
        if need > 8192 {
            let (_reader, writer) = io::pipe()?;
            ensure_capacity(&writer, need, true)?;
        }
        let source = manager.create_data_source(q, kind);
        for mime in [URI, KDE, GNOME] {
            source.offer(mime.into());
        }
        let record = Owned {
            source,
            id,
            files,
            lifetime: Arc::new(()),
        };
        match kind {
            SendKind::Clipboard => {
                device.set_selection(Some(&record.source), serial);
                self.clipboard = Some(record);
            }
            SendKind::Drag => {
                record.source.set_actions(DndAction::Copy);
                device.start_drag(Some(&record.source), &self.surface, None, serial);
                self.drag = Some(record);
                self.button = None;
            }
        }
        Ok(())
    }
    fn receive(
        &mut self,
        id: u64,
        drag: bool,
        object: &offer::WlDataOffer,
        mime: &str,
        lifetime: Weak<()>,
    ) -> Result<()> {
        if self.workers.len() >= 8 {
            return Err(unavailable());
        }
        let (read, writer) = io::pipe()?;
        object.receive(mime.to_owned(), writer.as_fd());
        drop(writer);
        let tx = self.tx.clone();
        self.workers.push(std::thread::spawn(move || {
            let result = receive_pipe(read, &lifetime, DEADLINE);
            let _ = tx.send((id, drag, result));
        }));
        Ok(())
    }
    fn drag_read(&mut self, id: u64, result: Result<Option<Data>>) {
        let Some(slot) = self.landing.as_mut().filter(|slot| slot.id == id) else {
            return;
        };
        if let Some(data) = resolve_drag(result, slot.dropped, &mut slot.requested_again) {
            slot.data = Some(data);
            self.deliver();
            return;
        }
        let object = slot.offer.object.clone();
        let mime = slot
            .offer
            .mime
            .expect("landing requires a negotiated MIME type");
        let lifetime = Arc::downgrade(&slot.offer.lifetime);
        if let Err(error) = self.receive(id, true, &object, mime, lifetime) {
            self.drag_read(id, Err(error));
        }
    }
    fn deliver(&mut self) {
        if !self
            .landing
            .as_ref()
            .is_some_and(|slot| slot.dropped && slot.data.is_some())
        {
            return;
        }
        let mut slot = self.landing.take().unwrap();
        let result = slot.data.take().unwrap();
        if slot.offer.copy && result.is_ok() {
            slot.offer.object.finish();
        }
        self.emit(Event::Drop(slot.id, result));
    }
    fn offer(&mut self, object: &offer::WlDataOffer) -> Option<Offer> {
        self.candidate.take().filter(|v| v.object == *object)
    }
}
const DEADLINE: Duration = Duration::from_secs(7);
fn nonblocking(file: &impl AsRawFd) -> io::Result<i32> {
    let fd = file.as_raw_fd();
    // SAFETY: owned, valid pipe descriptor, retained by this worker.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(flags)
    }
}
// Poll a single transfer descriptor on its worker. Sleeping between
// partial writes can leave a gap right at an Xwayland INCR boundary.
fn ready(
    file: &impl AsRawFd,
    events: i16,
    started: Instant,
    lifetime: &Weak<()>,
    timeout: Duration,
) -> bool {
    let mut fds = libc::pollfd {
        fd: file.as_raw_fd(),
        events,
        revents: 0,
    };
    while let Some(left) = timeout.checked_sub(started.elapsed()) {
        if lifetime.strong_count() == 0 {
            return false;
        }
        let interval = left.as_millis().clamp(1, 50) as i32;
        // SAFETY: The worker owns one live descriptor and one writable pollfd.
        let n = unsafe { libc::poll(&mut fds, 1, interval) };
        if n == 0 {
            continue;
        }
        if n > 0 {
            return fds.revents & libc::POLLNVAL == 0;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
    false
}
// A bridge can close the first pipe without delivering a single byte.
// Only the same live hover may request a fresh pipe. Never combine streams
// or request another transfer after drop, malformed input or a read error.
fn resolve_drag(
    result: Result<Option<Data>>,
    dropped: bool,
    requested_again: &mut bool,
) -> Option<Result<Data>> {
    match result {
        Ok(None) if !dropped && !*requested_again => {
            *requested_again = true;
            None
        }
        other => Some(other.and_then(|data| data.ok_or_else(unavailable))),
    }
}

fn receive_pipe(
    mut pipe: io::PipeReader,
    lifetime: &Weak<()>,
    timeout: Duration,
) -> Result<Option<Data>> {
    nonblocking(&pipe)?;
    let mut start = Instant::now();
    let mut bytes = Vec::new();
    let mut block = [0u8; 16384];
    loop {
        if lifetime.strong_count() == 0 || start.elapsed() > timeout {
            return Err(unavailable());
        }
        match pipe.read(&mut block) {
            Ok(0) if bytes.is_empty() => return Ok(None),
            Ok(0) => return parse_uris(&bytes).map(Some),
            Ok(n) if bytes.len() + n <= MAX_BYTES => {
                bytes.extend_from_slice(&block[..n]);
                start = Instant::now();
            }
            Ok(_) => return Err(Error::option("transfer.limit")),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if !ready(&pipe, libc::POLLIN, start, lifetime, timeout) {
                    return Err(unavailable());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
            Err(_) => return Err(unavailable()),
        }
    }
}
// KWin forwards Wayland selections in 63 KiB X11 INCR blocks. If the X
// client acknowledges a property during a partial pipe read, KWin can
// publish an incomplete block. The source cannot observe X acknowledgements
// or tell whether the receiving Wayland client is the Xwayland bridge.
const BRIDGE_BLOCK: usize = 63 * 1024;
const RESERVE_WAIT: Duration = Duration::from_millis(600);

fn send_error() -> Error {
    Error::option("transfer.send_failed")
}

// Reserve space for one write *before* sending any part of a large list.
// Linux can reduce new pipes to two pages at the per-user soft limit.
// Resizing may work after a concurrent transfer closes. Never change the
// system limit or emit a prefix as a substitute for the complete list.
fn ensure_capacity(pipe: &impl AsRawFd, need: usize, grow: bool) -> Result<()> {
    let fd = pipe.as_raw_fd();
    // SAFETY: the borrowed descriptor stays live and both arguments are integers.
    if unsafe {
        libc::fcntl(fd, libc::F_GETPIPE_SZ) >= need as i32
            || grow && libc::fcntl(fd, libc::F_SETPIPE_SZ, need as i32) >= need as i32
    } {
        Ok(())
    } else {
        Err(Error::option("transfer.pipe"))
    }
}

fn reserve_block(pipe: &File, need: usize, wait: Duration, lifetime: &Weak<()>) -> Result<()> {
    let start = Instant::now();
    loop {
        if lifetime.strong_count() == 0 {
            return Err(stale());
        }
        let result = ensure_capacity(pipe, need, start.elapsed() < wait);
        if result.is_ok() || start.elapsed() >= wait {
            return result;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn drained(pipe: &impl AsRawFd, mut started: Instant, lifetime: &Weak<()>) -> bool {
    let mut previous = i32::MAX;
    let fd = pipe.as_raw_fd();
    while lifetime.strong_count() > 0 && started.elapsed() < DEADLINE {
        let mut unread: libc::c_int = 0;
        // SAFETY: the descriptor stays open for this worker, and FIONREAD
        // writes one integer. Only called for a pipe.
        if unsafe { libc::ioctl(fd, libc::FIONREAD, &mut unread) } < 0 {
            return false;
        }
        if unread < previous {
            previous = unread;
            started = Instant::now();
        }
        if unread == 0 {
            return true;
        }
        std::thread::sleep(Duration::from_micros(250));
    }
    false
}

#[cfg(test)]
fn send_bytes(pipe: &mut File, bytes: &[u8]) -> Result<()> {
    write_selection(pipe, bytes, RESERVE_WAIT)
}

#[cfg(test)]
fn write_selection(pipe: &mut File, bytes: &[u8], reserve_wait: Duration) -> Result<()> {
    let owner = Arc::new(());
    write_offer(pipe, bytes, reserve_wait, &Arc::downgrade(&owner))
}

#[cfg(test)]
fn write_offer(pipe: &mut File, bytes: &[u8], wait: Duration, lifetime: &Weak<()>) -> Result<()> {
    let session = Arc::new(());
    stream_offer(pipe, bytes, wait, lifetime, &Arc::downgrade(&session))
}

fn stream_offer(
    pipe: &mut File,
    bytes: &[u8],
    reserve_wait: Duration,
    lifetime: &Weak<()>,
    session: &Weak<()>,
) -> Result<()> {
    let flags = nonblocking(pipe).map_err(|_| send_error())?;
    let fifo = pipe
        .metadata()
        .map_err(|_| send_error())?
        .file_type()
        .is_fifo();
    let incremental = fifo && bytes.len() > BRIDGE_BLOCK;
    if fifo && flags & libc::O_DIRECT != 0 {
        // Packet mode would split a write into PIPE_BUF records.
        return Err(Error::option("transfer.pipe"));
    }
    // Even a sub-block list can exceed this particular pipe's capacity.
    // Reserve the entire first write before exposing any URI to the reader.
    if fifo {
        reserve_block(pipe, bytes.len().min(BRIDGE_BLOCK), reserve_wait, lifetime)?;
    }
    let mut start = Instant::now();
    // The requestor owns this stream once the transfer begins. Selection
    // replacement must not turn a valid URI prefix into an apparent EOF.
    // Closing the window still revokes all workers, including stalled ones.
    if lifetime.strong_count() == 0 {
        return Err(stale());
    }
    let lifetime = session;
    for (i, mut block) in bytes.chunks(BRIDGE_BLOCK).enumerate() {
        if incremental {
            if !drained(pipe, start, lifetime) {
                return Err(send_error());
            }
            if i > 0 {
                // A drained pipe is not an acknowledgement of the X property.
                // Give the compositor time to process its event queue.
                std::thread::sleep(Duration::from_millis(16));
            }
        }
        while !block.is_empty() {
            if lifetime.strong_count() == 0 || start.elapsed() >= DEADLINE {
                return Err(send_error());
            }
            match pipe.write(block) {
                Ok(0) => return Err(send_error()),
                Ok(n) => {
                    block = &block[n..];
                    start = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if !ready(pipe, libc::POLLOUT, start, lifetime, DEADLINE) {
                        return Err(send_error());
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(_) => return Err(send_error()),
            }
        }
    }
    Ok(())
}

delegate_noop!(State:ignore manager::WlDataDeviceManager);

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        registry: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = e
        {
            match interface.as_str() {
                "wl_seat" if s.seat.is_none() && version >= 3 => {
                    s.seat = Some(registry.bind(name, version.min(7), q, ()))
                }
                "wl_data_device_manager" if s.manager.is_none() && version >= 3 => {
                    s.manager = Some(registry.bind(name, 3, q, ()))
                }
                _ => return,
            }
            if let (Some(manager), Some(seat)) = (&s.manager, &s.seat)
                && s.device.is_none()
            {
                s.device = Some(manager.get_data_device(seat, q, ()));
            }
        }
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        s: &mut Self,
        seat: &wl_seat::WlSeat,
        e: wl_seat::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = e
        {
            if caps.contains(wl_seat::Capability::Keyboard) {
                if s.keyboard.is_none() {
                    s.keyboard = Some(seat.get_keyboard(q, ()));
                }
            } else if let Some(k) = s.keyboard.take() {
                k.release();
                s.focused = false;
                s.epoch += 1;
            }
            if caps.contains(wl_seat::Capability::Pointer) {
                if s.pointer.is_none() {
                    s.pointer = Some(seat.get_pointer(q, ()));
                }
            } else if let Some(p) = s.pointer.take() {
                p.release();
                s.button = None;
                s.over = false;
            }
        }
    }
}
impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        s: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        e: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Only retain focus and the compositor's input serial. Text input,
        // modifier interpretation and IME handling stay entirely with GPUI.
        match e {
            wl_keyboard::Event::Enter { surface, .. } => {
                s.focused = surface.id() == s.surface.id();
                s.epoch += 1;
            }
            wl_keyboard::Event::Leave { .. } => {
                s.focused = false;
                s.epoch += 1;
                s.serial = None;
            }
            wl_keyboard::Event::Modifiers { mods_depressed, .. }
                if s.focused && std::env::var_os("TABA_UI_PROBE").is_some() =>
            {
                // A nested compositor can deliver the modifier state after
                // the next key. Expose just the transition for XTEST.
                eprintln!("TABA_UI modifiers active={}", mods_depressed != 0);
            }
            wl_keyboard::Event::Key {
                serial,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } if s.focused => s.serial = Some(serial),
            _ => (),
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        s: &mut Self,
        _: &wl_pointer::WlPointer,
        e: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            wl_pointer::Event::Enter { surface, .. } => s.over = surface.id() == s.surface.id(),
            wl_pointer::Event::Leave { .. } => {
                s.over = false;
                s.button = None;
            }
            wl_pointer::Event::Button {
                serial,
                button,
                state: WEnum::Value(state),
                ..
            } => {
                if state == wl_pointer::ButtonState::Pressed && s.over {
                    s.serial = Some(serial);
                    if button == 0x110 {
                        s.button = Some(serial);
                    }
                } else if button == 0x110 {
                    s.button = None;
                }
            }
            _ => (),
        }
    }
}
impl Dispatch<source::WlDataSource, SendKind> for State {
    fn event(
        s: &mut Self,
        object: &source::WlDataSource,
        e: source::Event,
        kind: &SendKind,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let live = match kind {
            SendKind::Clipboard => &mut s.clipboard,
            SendKind::Drag => &mut s.drag,
        };
        let Some(owned) = live.as_ref().filter(|v| v.source == *object) else {
            return;
        };
        match e {
            source::Event::Send { mime_type, fd } => {
                let id = owned.id;
                if s.workers.len() >= 8 {
                    s.emit(Event::SendFailed(id, send_error()));
                    return;
                }
                let lifetime = Arc::downgrade(&owned.lifetime);
                let session = Arc::downgrade(&s.session);
                let files = owned.files.clone();
                let events = s.events.clone();
                s.workers.push(std::thread::spawn(move || {
                    let mut pipe = File::from(fd);
                    if let Some(bytes) = encoded(&files, &mime_type)
                        && let Err(error) =
                            stream_offer(&mut pipe, &bytes, RESERVE_WAIT, &lifetime, &session)
                        && lifetime.strong_count() > 0
                    {
                        let _ = events.send(Event::SendFailed(id, error));
                    }
                }));
            }
            source::Event::DndFinished | source::Event::Cancelled => {
                let id = owned.id;
                *live = None;
                s.emit(Event::Lost(id, matches!(e, source::Event::DndFinished)));
            }
            _ => (),
        }
    }
}

impl Dispatch<offer::WlDataOffer, ()> for State {
    fn event(
        s: &mut Self,
        object: &offer::WlDataOffer,
        e: offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(candidate) = s
            .candidate
            .iter_mut()
            .chain(s.selected.iter_mut())
            .chain(s.landing.iter_mut().map(|v| &mut v.offer))
            .find(|v| v.object == *object)
        else {
            return;
        };
        match e {
            offer::Event::Offer { mime_type } if mime_type == URI => candidate.mime = Some(URI),
            offer::Event::Offer { mime_type } if mime_type == GNOME && candidate.mime.is_none() => {
                candidate.mime = Some(GNOME)
            }
            offer::Event::Action {
                dnd_action: WEnum::Value(action),
            } => candidate.copy = action == DndAction::Copy,
            _ => (),
        }
    }
}

impl Dispatch<device::WlDataDevice, ()> for State {
    fn event(
        s: &mut Self,
        _: &device::WlDataDevice,
        e: device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            device::Event::DataOffer { id } => {
                s.candidate = Some(Offer {
                    lifetime: Arc::new(()),
                    object: id,
                    mime: None,
                    copy: false,
                })
            }
            device::Event::Selection { id } => {
                s.epoch += 1;
                s.selected = id.and_then(|v| s.offer(&v));
            }
            device::Event::Enter {
                serial,
                surface,
                x,
                y,
                id: Some(obj),
            } => {
                let Some(offer) = s.offer(&obj) else { return };
                if s.drag.is_some()
                    || surface.id() != s.surface.id()
                    || s.landing.as_ref().is_some_and(|l| l.dropped)
                {
                    obj.accept(serial, None);
                    return;
                }
                let Some(mime) = offer.mime else {
                    obj.accept(serial, None);
                    return;
                };
                obj.accept(serial, Some(mime.to_owned()));
                obj.set_actions(DndAction::Copy, DndAction::Copy);
                s.sequence += 1;
                let id = s.sequence;
                // Read the bounded URI description on enter, never the files.
                // The user must drop before any path is accessed.
                let data = s
                    .receive(id, true, &obj, mime, Arc::downgrade(&offer.lifetime))
                    .err()
                    .map(Err);
                s.landing = Some(Landing {
                    id,
                    offer,
                    dropped: false,
                    requested_again: false,
                    data,
                });
                s.emit(Event::Hover(id, x as f32, y as f32));
            }
            device::Event::Motion { x, y, .. } => {
                if let Some(l) = &s.landing
                    && !l.dropped
                {
                    s.emit(Event::Hover(l.id, x as f32, y as f32));
                }
            }
            device::Event::Leave => {
                if s.landing.as_ref().is_some_and(|l| !l.dropped)
                    && let Some(prev) = s.landing.take()
                {
                    s.emit(Event::Leave(prev.id));
                }
            }
            device::Event::Drop => {
                if let Some(slot) = s.landing.as_mut() {
                    slot.dropped = true;
                    s.deliver();
                }
            }
            _ => (),
        }
    }
    event_created_child!(State,device::WlDataDevice,[
        device::EVT_DATA_OFFER_OPCODE=>(offer::WlDataOffer,()),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::OwnedFd;

    fn test_pipe() -> (io::PipeReader, File) {
        let (reader, writer) = io::pipe().unwrap();
        (reader, File::from(OwnedFd::from(writer)))
    }

    #[test]
    fn exhausted_small_pipe_sends_no_prefix_and_still_accepts_a_small_list() {
        let (mut reader, mut writer) = test_pipe();
        // SAFETY: only this test owns this fresh anonymous pipe.
        let size = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_SETPIPE_SZ, 8192) };
        assert!(size > 0);
        if size >= BRIDGE_BLOCK as i32 {
            // On a 64 KiB page even the minimum pipe holds a complete block.
            return;
        }
        let large = vec![b'x'; BRIDGE_BLOCK + 1];
        // An expired reservation budget exercises the exact no-growth path
        // without depending on the host's per-user pipe quota.
        let error = write_selection(&mut writer, &large, Duration::ZERO).unwrap_err();
        assert_eq!(error.message, Error::option("transfer.pipe").message);
        let small = b"file:///file%20name\r\n";
        send_bytes(&mut writer, small).unwrap();
        drop(writer);
        let mut actual = Vec::new();
        reader.read_to_end(&mut actual).unwrap();
        assert_eq!(actual, small);
    }

    #[test]
    fn stalled_receiver_below_bridge_threshold_never_gets_a_prefix() {
        let (mut reader, mut writer) = test_pipe();
        // SAFETY: This fresh pipe belongs exclusively to this test.
        let capacity = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) };
        assert!(capacity > 0);
        if capacity as usize >= BRIDGE_BLOCK {
            return;
        }
        let bytes = vec![b'x'; capacity as usize + 1];
        let result = write_selection(&mut writer, &bytes, Duration::ZERO);
        drop(writer);
        let mut seen = Vec::new();
        reader.read_to_end(&mut seen).unwrap();
        assert_eq!(seen.len(), 0);
        assert_eq!(
            result.unwrap_err().message,
            Error::option("transfer.pipe").message
        );
    }

    #[test]
    fn owner_loss_interrupts_blocked_receive_and_stale_send() {
        let owner = Arc::new(());
        let lifetime = Arc::downgrade(&owner);
        let (reader, _held_writer) = test_pipe();
        let ticket = lifetime.clone();
        let task = std::thread::spawn(move || receive_pipe(reader, &ticket, DEADLINE));
        std::thread::sleep(Duration::from_millis(20));
        let start = Instant::now();
        drop(owner);
        assert!(task.join().unwrap().is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
        let (mut reader, mut writer) = test_pipe();
        assert!(write_offer(&mut writer, b"file:///stale\r\n", RESERVE_WAIT, &lifetime).is_err());
        drop(writer);
        assert_eq!(reader.read(&mut [0; 1]).unwrap(), 0);
    }

    #[test]
    fn accepted_stream_survives_selection_replacement() {
        let (mut reader, mut writer) = test_pipe();
        let owner = Arc::new(());
        let lifetime = Arc::downgrade(&owner);
        let expected = vec![42u8; BRIDGE_BLOCK * 3];
        let data = expected.clone();
        let worker =
            std::thread::spawn(move || write_offer(&mut writer, &data, RESERVE_WAIT, &lifetime));
        let mut result = vec![0; 1];
        reader.read_exact(&mut result).unwrap();
        drop(owner);
        reader.read_to_end(&mut result).unwrap();
        worker.join().unwrap().unwrap();
        assert_eq!(result.len(), expected.len());
        assert!(result == expected);
    }

    #[test]
    fn only_an_empty_live_drag_can_request_one_fresh_stream() {
        let owner = Arc::new(());
        let read = |bytes: &[u8]| {
            let (reader, mut writer) = test_pipe();
            writer.write_all(bytes).unwrap();
            drop(writer);
            receive_pipe(reader, &Arc::downgrade(&owner), DEADLINE)
        };
        let mut again = false;
        assert!(resolve_drag(read(b""), false, &mut again).is_none());
        assert!(resolve_drag(read(b""), false, &mut again).unwrap().is_err());
        let mut fresh = false;
        for input in [
            read(b"file:///a\r\nbad"),
            read(b"# comment\n"),
            Err(unavailable()),
        ] {
            assert!(resolve_drag(input, false, &mut fresh).unwrap().is_err());
        }
        assert!(resolve_drag(read(b""), true, &mut fresh).unwrap().is_err());
        assert!(!fresh);
        assert!(resolve_drag(read(b""), false, &mut fresh).is_none());
        assert_eq!(
            resolve_drag(read(b"file:///a\r\nfile:///b\r\n"), true, &mut fresh)
                .unwrap()
                .unwrap(),
            vec![PathBuf::from("/a"), PathBuf::from("/b")]
        );
    }

    #[test]
    fn slow_receive_uses_an_idle_deadline() {
        let owner = Arc::new(());
        let (reader, mut writer) = test_pipe();
        let task = std::thread::spawn(move || {
            for _ in 0..6 {
                writer.write_all(b"file:///example\r\n").unwrap();
                std::thread::sleep(Duration::from_millis(80));
            }
        });
        let result = receive_pipe(reader, &Arc::downgrade(&owner), Duration::from_millis(350));
        task.join().unwrap();
        assert_eq!(result.unwrap(), Some(vec![PathBuf::from("/example"); 6]));
    }

    #[test]
    fn closed_receiver_reports_an_interrupted_file_list() {
        let (reader, mut writer) = test_pipe();
        drop(reader);
        let err = send_bytes(&mut writer, b"file:///example\r\n").unwrap_err();
        assert_eq!(err.message, send_error().message);
    }

    #[test]
    fn packet_pipe_never_receives_an_incremental_file_list() {
        let (mut reader, mut writer) = test_pipe();
        let fd = writer.as_raw_fd();
        // SAFETY: only this test owns the new anonymous pipe.
        unsafe {
            let old = libc::fcntl(fd, libc::F_GETFL);
            assert!(old >= 0);
            assert_eq!(libc::fcntl(fd, libc::F_SETFL, old | libc::O_DIRECT), 0);
        }
        let thread = std::thread::spawn(move || {
            let mut contents = Vec::new();
            reader.read_to_end(&mut contents).unwrap();
            contents.len()
        });
        assert!(send_bytes(&mut writer, &vec![1; 2 * BRIDGE_BLOCK + 1]).is_err());
        drop(writer);
        assert_eq!(thread.join().unwrap(), 0);
    }

    #[test]
    fn clipboard_stream_remains_exact_across_partial_reads_and_block_boundaries() {
        for len in [
            BRIDGE_BLOCK - 1,
            BRIDGE_BLOCK,
            BRIDGE_BLOCK + 1,
            24 * BRIDGE_BLOCK + 17,
        ] {
            let (mut reader, mut writer) = test_pipe();
            let bytes = (0..len).map(|i| (i % 251) as u8).collect::<Vec<_>>();
            let expected = bytes.clone();
            let worker = std::thread::spawn(move || send_bytes(&mut writer, &bytes));
            let mut result = Vec::new();
            let mut block = [0; 713];
            loop {
                let n = reader.read(&mut block).unwrap();
                if n == 0 {
                    break;
                }
                result.extend_from_slice(&block[..n]);
            }
            worker.join().unwrap().unwrap();
            assert!(result == expected);
        }
    }
}
