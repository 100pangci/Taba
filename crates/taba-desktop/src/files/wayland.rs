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
type Reader = (u64, bool, Result<Data>);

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
    workers: Vec<std::thread::JoinHandle<()>>,
}
struct Offer {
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
    data: Option<Result<Data>>,
}
struct Owned {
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
        if self.queue.dispatch_pending(&mut self.state).is_err() {
            self.state.emit(Event::Failed);
        }
        self.state.workers.retain(|w| !w.is_finished());
        while let Ok((id, drag, result)) = self.state.rx.try_recv() {
            if drag {
                if let Some(slot) = self.state.landing.as_mut().filter(|v| v.id == id) {
                    slot.data = Some(result);
                    self.state.deliver();
                }
            } else if let Some((requested, epoch)) = self.state.selection_read
                && requested == id
            {
                self.state.selection_read = None;
                let result = if epoch == self.state.epoch {
                    result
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
                let ok = s
                    .selected
                    .as_ref()
                    .and_then(|v| v.mime.map(|mime| (v.object.clone(), mime)))
                    .is_some_and(|(object, mime)| s.receive(id, false, &object, mime).is_ok());
                if ok {
                    s.selection_read = Some((id, s.epoch));
                } else {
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
        s.drag = None;
        s.clipboard = None;
        s.selected = None;
        s.candidate = None;
        s.landing = None;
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
        let source = manager.create_data_source(q, kind);
        for mime in [URI, KDE, GNOME] {
            source.offer(mime.into());
        }
        let record = Owned { source, id, files };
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
    ) -> Result<()> {
        if self.workers.len() >= 8 {
            return Err(unavailable());
        }
        let (read, writer) = io::pipe()?;
        object.receive(mime.to_owned(), writer.as_fd());
        drop(writer);
        let tx = self.tx.clone();
        self.workers.push(std::thread::spawn(move || {
            let result = receive_pipe(read);
            let _ = tx.send((id, drag, result));
        }));
        Ok(())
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
fn nonblocking(file: &impl AsRawFd) -> io::Result<()> {
    let fd = file.as_raw_fd();
    // SAFETY: owned, valid pipe descriptor, retained by this worker.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
// Poll a single transfer descriptor on its worker. Sleeping between
// partial writes can leave a gap right at an Xwayland INCR boundary.
fn ready(file: &impl AsRawFd, events: i16, started: Instant) -> bool {
    let mut fds = libc::pollfd {
        fd: file.as_raw_fd(),
        events,
        revents: 0,
    };
    while let Some(left) = DEADLINE.checked_sub(started.elapsed()) {
        // SAFETY: The worker owns one live descriptor and one writable pollfd.
        let n = unsafe { libc::poll(&mut fds, 1, left.as_millis() as i32) };
        if n >= 0 {
            return n > 0 && fds.revents & libc::POLLNVAL == 0;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
    false
}
fn receive_pipe(mut pipe: io::PipeReader) -> Result<Data> {
    nonblocking(&pipe)?;
    let start = Instant::now();
    let mut bytes = Vec::new();
    let mut block = [0u8; 16384];
    loop {
        if start.elapsed() > DEADLINE {
            return Err(unavailable());
        }
        match pipe.read(&mut block) {
            Ok(0) => return parse_uris(&bytes),
            Ok(n) if bytes.len() + n <= MAX_BYTES => bytes.extend_from_slice(&block[..n]),
            Ok(_) => return Err(Error::option("transfer.limit")),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if !ready(&pipe, libc::POLLIN, start) {
                    return Err(unavailable());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
            Err(_) => return Err(unavailable()),
        }
    }
}
fn send_pipe(mut pipe: File, files: Arc<FileSet>, mime: String) {
    let Some(bytes) = encoded(&files, &mime) else {
        return;
    };
    send_bytes(&mut pipe, &bytes);
}

// KWin converts Wayland selections into 63 KiB X11 INCR blocks. Keep
// individual writes aligned when the full URI list cannot be buffered.
// Nothing is added to or removed from the selection.
const BRIDGE_BLOCK: usize = 63 * 1024;
fn drained(pipe: &impl AsRawFd, started: Instant) -> bool {
    let fd = pipe.as_raw_fd();
    while started.elapsed() < DEADLINE {
        let mut unread: libc::c_int = 0;
        // SAFETY: the descriptor stays open for this worker, and FIONREAD
        // writes one integer. Sockets and regular files need no pipe probe.
        if unsafe { libc::ioctl(fd, libc::FIONREAD, &mut unread) } < 0 || unread == 0 {
            return true;
        }
        std::thread::sleep(Duration::from_micros(250));
    }
    false
}

fn send_bytes(pipe: &mut (impl Write + AsRawFd), bytes: &[u8]) {
    if nonblocking(pipe).is_err() {
        return;
    }
    let mut capacity = 0;
    if bytes.len() >= BRIDGE_BLOCK {
        // One block fits an ordinary Linux pipe. Avoid a smaller partial
        // write when the compositor is still draining the previous block.
        let fd = pipe.as_raw_fd();
        // SAFETY: owned transfer descriptor. Other descriptors and
        // restricted kernels use the same poll loop without resizing.
        unsafe {
            let size = libc::fcntl(fd, libc::F_GETPIPE_SZ);
            if size > 0 && size < 64 * 1024 {
                libc::fcntl(fd, libc::F_SETPIPE_SZ, 64 * 1024);
            }
            capacity = libc::fcntl(fd, libc::F_GETPIPE_SZ);
        }
    }
    let start = Instant::now();
    for (i, mut block) in bytes.chunks(BRIDGE_BLOCK).enumerate() {
        if !ready(pipe, libc::POLLOUT, start) {
            return;
        }
        if i > 0 && capacity > 0 {
            if !drained(pipe, start) {
                return;
            }
            // KWin can service an X property deletion while the next
            // pipe read is partial. Leave an acknowledgement interval at
            // complete INCR boundaries only, never in a partial block.
            std::thread::sleep(Duration::from_millis(16));
        }
        while !block.is_empty() {
            if start.elapsed() >= DEADLINE {
                return;
            }
            match pipe.write(block) {
                Ok(0) => return,
                Ok(n) => block = &block[n..],
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if !ready(pipe, libc::POLLOUT, start) {
                        return;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(_) => return,
            }
        }
    }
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
            source::Event::Send { mime_type, fd } if s.workers.len() < 8 => {
                let files = owned.files.clone();
                s.workers.push(std::thread::spawn(move || {
                    send_pipe(File::from(fd), files, mime_type)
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
                let data = s.receive(id, true, &obj, mime).err().map(Err);
                s.landing = Some(Landing {
                    id,
                    offer,
                    dropped: false,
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

    #[test]
    fn clipboard_stream_remains_exact_across_partial_reads_and_block_boundaries() {
        for len in [
            BRIDGE_BLOCK - 1,
            BRIDGE_BLOCK,
            BRIDGE_BLOCK + 1,
            24 * BRIDGE_BLOCK + 17,
        ] {
            let (mut reader, mut writer) = io::pipe().unwrap();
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
            worker.join().unwrap();
            assert!(result == expected);
        }
    }
}
