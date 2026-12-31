//! Xdnd v5 and ICCCM file selections. This connection owns a tiny proxy
//! window, never the GPUI event queue. All X round-trips stay off the UI.
use super::*;
use std::time::{Duration, Instant};
use taba_core::transfer::{MAX_BYTES, parse_uris};
use x11rb::{
    COPY_FROM_PARENT, CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event as XEvent, xfixes,
        xproto::{self as x, Atom, AtomEnum, ConnectionExt as _, EventMask, PropMode},
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

type XResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const CHUNK: usize = 48 * 1024;
const TIMEOUT: Duration = Duration::from_secs(8);
x11rb::atom_manager! {
    Atoms:AtomsCookie{
        CLIPBOARD,TARGETS,TIMESTAMP,INCR,TABA_URI,TABA_CLOCK,WM_STATE,
        Uri:b"text/uri-list",
        Gnome:b"x-special/gnome-copied-files",
        Kde:b"application/x-kde-cutselection",
        XDND_DATA,XdndAware,XdndProxy,XdndStatus,XdndEnter,XdndLeave,XdndPosition,
        XdndSelection,XdndDrop,XdndFinished,XdndTypeList,XdndActionCopy,XdndActionList,
    }
}

pub(super) struct X11 {
    commands: mpsc::Sender<FileRequest>,
    events: mpsc::Sender<Event>,
}
impl X11 {
    pub fn open(window: u32, events: mpsc::Sender<Event>, direct: mpsc::Receiver<Event>) -> Self {
        let (commands, rx) = mpsc::channel();
        let tx = events.clone();
        std::thread::spawn(move || {
            if State::open(window, tx.clone())
                .and_then(|state| state.run(rx, direct))
                .is_err()
            {
                let _ = tx.send(Event::Failed);
            }
        });
        Self { commands, events }
    }
}
impl Driver for X11 {
    fn request(&mut self, item: FileRequest) {
        if let Err(error) = self.commands.send(item) {
            let event = match error.0 {
                FileRequest::Publish(id, kind, _) => Event::Published(id, kind, Err(unavailable())),
                FileRequest::Read(id) => Event::Read(id, Err(unavailable())),
                _ => return,
            };
            let _ = self.events.send(event);
        }
    }
}

mod direct;
use direct::Direct;

struct Offer {
    id: u64,
    time: u32,
    data: Arc<FileSet>,
}
struct Intent {
    id: u64,
    owner: u32,
    generation: u64,
    time: u32,
}
struct Send {
    window: u32,
    property: Atom,
    target: Atom,
    bytes: Arc<[u8]>,
    offset: usize,
    start: Instant,
}
struct Read {
    requestor: u32,
    id: u64,
    selection: Atom,
    owner: u32,
    minimum: Option<usize>,
    bytes: Vec<u8>,
    start: Instant,
    drag: bool,
    target: Atom,
}
// ICCCM INCR properties. The INCR header is a lower bound, not an allocation
// request. Even a syntactically valid list may only be a truncated prefix.
fn minimum_bytes(prop: &x::GetPropertyReply) -> Result<usize> {
    if prop.format != 32 || prop.value_len != 1 || prop.value.len() != 4 || prop.bytes_after != 0 {
        return Err(Error::option("transfer.invalid"));
    }
    prop.value32()
        .and_then(|mut v| v.next())
        .map(|n| n as usize)
        .filter(|&size| size <= MAX_BYTES)
        .ok_or_else(|| Error::option("transfer.limit"))
}

struct Arrival {
    source: u32,
    id: u64,
    supported: bool,
    dropped: bool,
}
#[derive(Copy, Clone, PartialEq, Eq, Default)]
struct Destination {
    window: u32,
    proxy: u32,
    version: u32,
}
struct Sending {
    offer: Offer,
    dest: Destination,
    point: Option<(i16, i16, u32)>,
    accepted: bool,
    released: Option<Instant>,
    claimed: bool,
    native_since: Option<Instant>,
    moved: Instant,
    sent: Instant,
    dropped: bool,
}
struct State {
    conn: RustConnection,
    atoms: Atoms,
    main: u32,
    root: u32,
    proxy: u32,
    events: mpsc::Sender<Event>,
    serial: u64,
    intent: Option<Intent>,
    clipboard: Option<Offer>,
    generation: u64,
    arrival: Option<Arrival>,
    drag: Option<Sending>,
    read: Option<Read>,
    sends: Vec<Send>,
    direct: Direct,
    managed: bool,
}
impl State {
    fn open(main: u32, events: mpsc::Sender<Event>) -> XResult<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let atoms = Atoms::new(&conn)?.reply()?;
        let root = conn.setup().roots[screen].root;
        let wm = conn
            .intern_atom(true, b"_NET_SUPPORTING_WM_CHECK")?
            .reply()?
            .atom;
        let managed = wm != NONE
            && conn
                .get_property(false, root, wm, AtomEnum::WINDOW, 0, 1)?
                .reply()?
                .value_len
                == 1
            && conn.query_extension(b"XWAYLAND")?.reply()?.present;
        let proxy = conn.generate_id()?;
        conn.create_window(
            COPY_FROM_PARENT as u8,
            proxy,
            root,
            0,
            0,
            1,
            1,
            0,
            x::WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &x::CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?
        .check()?;
        conn.change_window_attributes(
            main,
            &x::ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?
        .check()?;
        // Qt and other toolkit sources validate both sides of XdndProxy.
        for w in [proxy, main] {
            conn.change_property32(PropMode::REPLACE, w, atoms.XdndAware, AtomEnum::ATOM, &[5])?
                .check()?;
            conn.change_property32(
                PropMode::REPLACE,
                w,
                atoms.XdndProxy,
                AtomEnum::WINDOW,
                &[proxy],
            )?
            .check()?;
        }
        conn.change_property32(
            PropMode::REPLACE,
            proxy,
            atoms.XdndActionList,
            AtomEnum::ATOM,
            &[atoms.XdndActionCopy],
        )?;
        if xfixes::query_version(&conn, 5, 0).is_ok_and(|v| v.reply().is_ok()) {
            xfixes::select_selection_input(
                &conn,
                proxy,
                atoms.XdndSelection,
                xfixes::SelectionEventMask::SET_SELECTION_OWNER,
            )?;

            xfixes::select_selection_input(
                &conn,
                proxy,
                atoms.CLIPBOARD,
                xfixes::SelectionEventMask::SET_SELECTION_OWNER
                    | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY
                    | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE,
            )?;
        }
        conn.flush()?;
        Ok(Self {
            conn,
            atoms,
            main,
            root,
            proxy,
            events,
            managed,
            serial: 0,
            intent: None,
            clipboard: None,
            generation: 0,
            arrival: None,
            drag: None,
            read: None,
            sends: Vec::new(),
            direct: Direct::default(),
        })
    }
    fn run(
        mut self,
        rx: mpsc::Receiver<FileRequest>,
        direct: mpsc::Receiver<Event>,
    ) -> XResult<()> {
        loop {
            // A GPUI drop follows SelectionNotify on another X connection.
            // Drain the corresponding property events before the callback.
            let callbacks = direct.try_iter().take(256).collect::<Vec<_>>();
            for _ in 0..256 {
                let Some(e) = self.conn.poll_for_event()? else {
                    break;
                };
                if self.handle(e).is_err() {
                    self.abort_read(unavailable());
                    self.end_drag(false);
                }
            }
            if self.direct.expired() {
                self.direct_error(unavailable());
            }
            for event in callbacks {
                self.direct_event(event);
            }
            if self
                .read
                .as_ref()
                .is_some_and(|r| r.start.elapsed() > TIMEOUT)
            {
                self.abort_read(unavailable());
            }
            for i in (0..self.sends.len()).rev() {
                if self.sends[i].start.elapsed() >= TIMEOUT {
                    self.remove_send(i)?;
                }
            }
            if self.drag.is_some() && self.step().is_err() {
                self.end_drag(false);
            }
            self.conn.flush()?;
            let wait = if self.drag.is_some() || self.read.is_some() || !self.sends.is_empty() {
                6
            } else {
                18
            };
            match rx.recv_timeout(Duration::from_millis(wait)) {
                Ok(FileRequest::Begin(id, _)) => {
                    // The property event gives us the time of the user request.
                    // X rejects a selection claim older than the last owner change.
                    let owner = self.owner(self.atoms.CLIPBOARD)?;
                    self.intent = Some(Intent {
                        id,
                        owner,
                        generation: self.generation,
                        time: 0,
                    });
                    self.conn
                        .change_property8(
                            PropMode::REPLACE,
                            self.proxy,
                            self.atoms.TABA_CLOCK,
                            AtomEnum::INTEGER,
                            &[0],
                        )?
                        .check()?;
                }
                Ok(FileRequest::Publish(id, kind, data)) => {
                    let result = self
                        .publish(id, kind, data)
                        .unwrap_or_else(|_| Err(unavailable()));
                    self.emit(Event::Published(id, kind, result));
                }
                Ok(FileRequest::CancelDrag) => self.end_drag(false),
                Ok(FileRequest::Read(id)) => {
                    if self.receive(id, false, CURRENT_TIME).is_err() {
                        self.emit(Event::Read(id, Err(empty())))
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.end_drag(false);
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
        Ok(())
    }
    fn emit(&self, e: Event) {
        let _ = self.events.send(e);
    }
    fn owner(&self, atom: Atom) -> XResult<u32> {
        Ok(self.conn.get_selection_owner(atom)?.reply()?.owner)
    }
    fn publish(&mut self, id: u64, kind: SendKind, data: Arc<FileSet>) -> XResult<Result<()>> {
        let Some(intent) = self.intent.take().filter(|i| i.id == id && i.time != 0) else {
            return Ok(Err(stale()));
        };
        let offer = Offer {
            id,
            time: intent.time,
            data,
        };
        match kind {
            SendKind::Clipboard => {
                let focus = self.conn.get_input_focus()?.reply()?.focus;
                if intent.generation != self.generation
                    || intent.owner != self.owner(self.atoms.CLIPBOARD)?
                    || (focus != self.main && focus != u32::from(x::InputFocus::POINTER_ROOT))
                {
                    return Ok(Err(stale()));
                }
                self.conn
                    .set_selection_owner(self.proxy, self.atoms.CLIPBOARD, intent.time)?
                    .check()?;
                if self.owner(self.atoms.CLIPBOARD)? != self.proxy {
                    return Ok(Err(stale()));
                }
                self.clipboard = Some(offer);
            }
            SendKind::Drag => {
                let pointer = self.conn.query_pointer(self.root)?.reply()?;
                if !pointer.mask.contains(x::KeyButMask::BUTTON1) || self.drag.is_some() {
                    return Ok(Err(stale()));
                }
                if !self.managed {
                    self.claim_drag(intent.time)?;
                }
                self.drag = Some(Sending {
                    claimed: !self.managed,
                    native_since: None,
                    moved: Instant::now(),
                    sent: Instant::now(),
                    offer,
                    dest: Destination::default(),
                    point: None,
                    accepted: false,
                    released: None,
                    dropped: false,
                });
            }
        }
        Ok(Ok(()))
    }

    // Do not accumulate subscriptions on every past drag destination or
    // interfere with an INCR request still running on the same window.
    fn watch(&self, window: u32) -> XResult<()> {
        if window == NONE || window == self.main || window == self.proxy {
            return Ok(());
        }
        let mut mask = EventMask::NO_EVENT;
        if self.sends.iter().any(|s| s.window == window) {
            mask |= EventMask::PROPERTY_CHANGE;
        }
        if self.drag.as_ref().is_some_and(|d| d.dest.window == window) {
            mask |= EventMask::STRUCTURE_NOTIFY;
        }
        self.conn.change_window_attributes(
            window,
            &x::ChangeWindowAttributesAux::new().event_mask(mask),
        )?;
        Ok(())
    }

    fn remove_send(&mut self, index: usize) -> XResult<()> {
        let old = self.sends.swap_remove(index);
        self.watch(old.window)
    }

    fn selection_request(&mut self, e: x::SelectionRequestEvent) -> XResult<()> {
        let a = &self.atoms;
        let prop = if e.property == NONE {
            e.target
        } else {
            e.property
        };
        let offer = if e.selection == a.CLIPBOARD {
            self.clipboard.as_ref()
        } else if e.selection == a.XdndSelection {
            self.drag.as_ref().filter(|d| d.claimed).map(|d| &d.offer)
        } else {
            None
        };
        let mut reply = x::SelectionNotifyEvent {
            response_type: x::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property: NONE,
        };
        if let Some(offer) = offer
            && e.requestor != NONE
            && e.requestor != self.proxy
        {
            let mode = PropMode::REPLACE;
            if e.target == a.TARGETS {
                self.conn.change_property32(
                    mode,
                    e.requestor,
                    prop,
                    AtomEnum::ATOM,
                    &[a.TARGETS, a.TIMESTAMP, a.Uri, a.Gnome, a.Kde],
                )?;
                reply.property = prop;
            } else if e.target == a.TIMESTAMP {
                self.conn.change_property32(
                    mode,
                    e.requestor,
                    prop,
                    AtomEnum::INTEGER,
                    &[offer.time],
                )?;
                reply.property = prop;
            } else if let Some(mime) = [(a.Uri, URI), (a.Kde, KDE), (a.Gnome, GNOME)]
                .into_iter()
                .find_map(|(target, mime)| (target == e.target).then_some(mime))
                && let Some(bytes) = encoded(&offer.data, mime)
            {
                if bytes.len() <= CHUNK {
                    self.conn
                        .change_property8(mode, e.requestor, prop, e.target, &bytes)?;
                    reply.property = prop;
                } else if self.sends.len() < 8
                    && !self
                        .sends
                        .iter()
                        .any(|s| s.window == e.requestor && s.property == prop)
                {
                    let size = bytes.len() as u32;
                    self.sends.push(Send {
                        window: e.requestor,
                        property: prop,
                        target: e.target,
                        bytes,
                        offset: 0,
                        start: Instant::now(),
                    });
                    self.watch(e.requestor)?;
                    self.conn
                        .change_property32(mode, e.requestor, prop, a.INCR, &[size])?;
                    reply.property = prop;
                }
            }
        }
        self.conn
            .send_event(false, e.requestor, EventMask::NO_EVENT, reply)?;
        Ok(())
    }
    fn next_chunk(&mut self, event: x::PropertyNotifyEvent) -> XResult<()> {
        let Some(i) = self
            .sends
            .iter()
            .position(|s| s.window == event.window && s.property == event.atom)
        else {
            return Ok(());
        };
        let send = &mut self.sends[i];
        let end = (send.offset + CHUNK).min(send.bytes.len());
        self.conn.change_property8(
            PropMode::REPLACE,
            send.window,
            send.property,
            send.target,
            &send.bytes[send.offset..end],
        )?;
        if end == send.offset {
            self.remove_send(i)?;
        } else {
            send.offset = end;
            send.start = Instant::now();
        }
        Ok(())
    }
    fn receive(&mut self, id: u64, drag: bool, time: u32) -> XResult<()> {
        if self.read.is_some() {
            return Err("busy".into());
        }
        let a = &self.atoms;
        let selection = if drag { a.XdndSelection } else { a.CLIPBOARD };
        let owner = self.owner(selection)?;
        if owner == NONE {
            return Err("no owner".into());
        }
        if !drag && owner == self.proxy {
            let offer = self.clipboard.as_ref().ok_or("lost ownership")?;
            self.emit(Event::Read(id, Ok(offer.data.paths().to_vec())));
            return Ok(());
        }
        let target = a.Uri;
        // A timed-out owner can still write to its requestor. Never reuse
        // the same property on the same window for another clipboard read.
        // Xdnd sources expect the original negotiated proxy.
        let requestor = if drag {
            self.proxy
        } else {
            let window = self.conn.generate_id()?;
            self.conn
                .create_window(
                    COPY_FROM_PARENT as u8,
                    window,
                    self.root,
                    0,
                    0,
                    1,
                    1,
                    0,
                    x::WindowClass::INPUT_OUTPUT,
                    COPY_FROM_PARENT,
                    &x::CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
                )?
                .check()?;
            window
        };
        if let Err(error) = self
            .conn
            .convert_selection(requestor, selection, target, a.TABA_URI, time)
        {
            if !drag {
                let _ = self.conn.destroy_window(requestor);
            }
            return Err(error.into());
        }
        self.read = Some(Read {
            requestor,
            id,
            selection,
            owner,
            minimum: None,
            bytes: Vec::new(),
            start: Instant::now(),
            drag,
            target,
        });
        Ok(())
    }
    fn received(&mut self, start: bool) -> XResult<()> {
        let Some(item) = self.read.as_ref() else {
            return Ok(());
        };
        if self.owner(item.selection)? != item.owner {
            self.abort_read(stale());
            return Ok(());
        }
        if start == item.minimum.is_some() {
            return Ok(());
        }
        let a = &self.atoms;
        let prop = self
            .conn
            .get_property(
                true,
                item.requestor,
                a.TABA_URI,
                AtomEnum::ANY,
                0,
                (MAX_BYTES / 4 + 1) as u32,
            )?
            .reply()?;
        let item = self.read.as_mut().unwrap();
        if start && prop.type_ == a.INCR {
            match minimum_bytes(&prop) {
                Ok(size) => item.minimum = Some(size),
                Err(error) => self.abort_read(error),
            }
            return Ok(());
        }
        if prop.bytes_after != 0
            || prop.format != 8
            || prop.type_ != item.target
            || prop.value.len() + item.bytes.len() > MAX_BYTES
        {
            self.abort_read(Error::option("transfer.invalid"));
            return Ok(());
        }
        if let Some(minimum) = item.minimum {
            if !prop.value.is_empty() {
                item.bytes.extend_from_slice(&prop.value);
                item.start = Instant::now();
                return Ok(());
            }
            if item.bytes.len() < minimum {
                self.abort_read(Error::option("transfer.invalid"));
                return Ok(());
            }
        }
        item.bytes.extend(prop.value);
        let result = parse_uris(&item.bytes);
        let (selection, owner) = (item.selection, item.owner);
        if self.owner(selection)? != owner {
            self.abort_read(stale());
        } else {
            self.deliver(result);
        }
        Ok(())
    }
    fn abort_read(&mut self, error: Error) {
        self.deliver(Err(error));
    }
    fn deliver(&mut self, result: Result<Vec<PathBuf>>) {
        let Some(item) = self.read.take() else { return };
        if item.drag {
            if let Some(drop) = self.arrival.take().filter(|d| d.id == item.id) {
                self.finished(drop.source, result.is_ok());
                self.emit(Event::Drop(item.id, result));
            }
        } else {
            let _ = self.conn.destroy_window(item.requestor);
            self.emit(Event::Read(item.id, result))
        }
    }

    fn send_to(&self, window: u32, proxy: u32, kind: Atom, data: [u32; 5]) -> XResult<()> {
        let event = x::ClientMessageEvent::new(32, window, kind, data);
        self.conn
            .send_event(false, proxy, EventMask::NO_EVENT, event)?;
        Ok(())
    }
    fn finished(&self, source: u32, success: bool) {
        let _ = self.send_to(
            source,
            source,
            self.atoms.XdndFinished,
            [
                self.main,
                success as u32,
                if success {
                    self.atoms.XdndActionCopy
                } else {
                    NONE
                },
                0,
                0,
            ],
        );
    }
    fn get_numbers(&self, window: u32, atom: Atom, kind: impl Into<Atom>) -> XResult<Vec<u32>> {
        let prop = self
            .conn
            .get_property(false, window, atom, kind, 0, 128)?
            .reply()?;
        Ok(prop.value32().map_or_else(Vec::new, Iterator::collect))
    }
    fn incoming(&mut self, e: x::ClientMessageEvent) -> XResult<()> {
        let a = &self.atoms;
        let [source, flags, p, time, action] = e.data.as_data32();
        if e.format != 32 || source == self.proxy || source == NONE {
            return Ok(());
        }
        if e.type_ == a.XdndEnter {
            if let Some(old) = &self.arrival {
                if old.dropped {
                    return Ok(());
                }
                self.emit(Event::Leave(old.id));
            }
            let formats = if flags & 1 != 0 {
                self.get_numbers(source, a.XdndTypeList, AtomEnum::ATOM)?
            } else {
                vec![p, time, action]
            };
            let actions = self.get_numbers(source, a.XdndActionList, AtomEnum::ATOM)?;
            self.serial += 1;
            self.arrival = Some(Arrival {
                source,
                id: self.serial,
                supported: flags >> 24 >= 3
                    && formats.contains(&a.Uri)
                    && (actions.is_empty() || actions.contains(&a.XdndActionCopy)),
                dropped: false,
            });
        } else if e.type_ == a.XdndStatus {
            if let Some(out) = &mut self.drag
                && out.dest.window == source
            {
                out.accepted = flags & 1 == 1 && action == a.XdndActionCopy;
            }
        } else if e.type_ == a.XdndFinished {
            if let Some(out) = &self.drag
                && out.dropped
                && out.dest.window == source
            {
                let ok = out.dest.version < 5 || (flags & 1 == 1 && p == a.XdndActionCopy);
                self.end_drag(ok);
            }
        } else if let Some(drop) = &self.arrival
            && source == drop.source
            && !drop.dropped
        {
            if e.type_ == a.XdndPosition {
                let copy = drop.supported;
                self.send_to(
                    source,
                    source,
                    a.XdndStatus,
                    [
                        self.main,
                        2 | u32::from(copy),
                        0,
                        0,
                        if copy { a.XdndActionCopy } else { NONE },
                    ],
                )?;
                if copy {
                    let pos = self
                        .conn
                        .translate_coordinates(self.root, self.main, (p >> 16) as i16, p as i16)?
                        .reply()?;
                    self.emit(Event::Hover(drop.id, pos.dst_x.into(), pos.dst_y.into()));
                }
            } else if e.type_ == a.XdndLeave {
                self.emit(Event::Leave(drop.id));
                self.arrival = None;
            } else if e.type_ == a.XdndDrop {
                let id = drop.id;
                if drop.supported && self.receive(id, true, p).is_ok() {
                    self.arrival.as_mut().unwrap().dropped = true;
                } else {
                    self.finished(source, false);
                    self.emit(Event::Drop(id, Err(empty())));
                    self.arrival = None;
                }
            }
        }
        Ok(())
    }
    fn destination(&self, mut window: u32) -> XResult<Destination> {
        let a = &self.atoms;
        for _ in 0..24 {
            if window == NONE || window == self.main || window == self.proxy {
                break;
            }
            let mut proxy = window;
            if let Some(&hint) = self
                .get_numbers(window, a.XdndProxy, AtomEnum::WINDOW)?
                .first()
                && hint != NONE
                && self
                    .get_numbers(hint, a.XdndProxy, AtomEnum::WINDOW)?
                    .first()
                    == Some(&hint)
            {
                proxy = hint;
            }
            if let Some(&version) = self
                .get_numbers(proxy, a.XdndAware, AtomEnum::ATOM)?
                .first()
                && version >= 3
            {
                return Ok(Destination {
                    window,
                    proxy,
                    version: version.min(5),
                });
            }
            window = self.conn.query_pointer(window)?.reply()?.child;
        }
        Ok(Destination::default())
    }
    fn claim_drag(&self, time: u32) -> XResult<()> {
        self.conn
            .set_selection_owner(self.proxy, self.atoms.XdndSelection, time)?
            .check()?;
        if self.owner(self.atoms.XdndSelection)? != self.proxy {
            return Err("busy".into());
        }
        Ok(())
    }
    // Claiming XdndSelection while Button1 is down starts a compositor drag
    // on rootless Xwayland. KWin consumes Escape itself. Keep X-to-X drags
    // cancellable in GPUI until release, and enter the native bridge only
    // when the pointer stays outside both our window and an X recipient.
    fn wait_for_target(&mut self, pointer: &x::QueryPointerReply) -> XResult<bool> {
        let point = (pointer.root_x, pointer.root_y, pointer.child);
        if self.drag.as_ref().unwrap().point != Some(point) {
            let geo = self.conn.get_geometry(self.main)?;
            let local = self
                .conn
                .translate_coordinates(self.root, self.main, point.0, point.1)?
                .reply()?;
            let geo = geo.reply()?;
            let mine = (0..i32::from(geo.width)).contains(&i32::from(local.dst_x))
                && (0..i32::from(geo.height)).contains(&i32::from(local.dst_y));
            let native = !mine && self.destination(pointer.child)?.window == NONE;
            let out = self.drag.as_mut().unwrap();
            out.point = Some(point);
            out.moved = Instant::now();
            if native {
                out.native_since.get_or_insert(out.moved);
            } else {
                out.native_since = None;
            }
        }
        Ok(self
            .drag
            .as_ref()
            .unwrap()
            .native_since
            .is_none_or(|t| t.elapsed() < Duration::from_millis(36)))
    }
    fn position(&mut self, dest: Destination, point: (i16, i16, u32)) -> XResult<()> {
        let xy = ((point.0 as u16 as u32) << 16) | (point.1 as u16 as u32);
        self.send_to(
            dest.window,
            dest.proxy,
            self.atoms.XdndPosition,
            [self.proxy, 0, xy, CURRENT_TIME, self.atoms.XdndActionCopy],
        )?;
        self.drag.as_mut().unwrap().sent = Instant::now();
        Ok(())
    }
    fn drop_if_accepted(&mut self) -> XResult<()> {
        let current = self.drag.as_ref().unwrap();
        if !current.dropped && current.accepted {
            let dest = current.dest;
            self.send_to(
                dest.window,
                dest.proxy,
                self.atoms.XdndDrop,
                [self.proxy, 0, CURRENT_TIME, 0, 0],
            )?;
            self.drag.as_mut().unwrap().dropped = true;
        }
        Ok(())
    }
    fn step(&mut self) -> XResult<()> {
        let current = self.drag.as_ref().unwrap();
        if let Some(t) = current.released {
            // The pointer may already be over another window while we wait
            // for Status / Finished. Never retarget after button release.
            if t.elapsed() > TIMEOUT || !current.dropped && t.elapsed() > Duration::from_millis(400)
            {
                self.end_drag(false);
            } else {
                self.drop_if_accepted()?;
            }
            return Ok(());
        }
        if current.moved.elapsed() > Duration::from_secs(120) {
            self.end_drag(false);
            return Ok(());
        }
        let pointer = self.conn.query_pointer(self.root)?.reply()?;
        let point = (pointer.root_x, pointer.root_y, pointer.child);
        let pressed = pointer.mask.contains(x::KeyButMask::BUTTON1);
        if !current.claimed {
            let stamp = current.offer.time;
            if pressed && self.wait_for_target(&pointer)? {
                return Ok(());
            }
            self.claim_drag(stamp)?;
            let out = self.drag.as_mut().unwrap();
            out.claimed = true;
            out.point = None;
            if pressed {
                return Ok(());
            }
            out.native_since = None;
        }
        let current = self.drag.as_ref().unwrap();
        // On release KWin can immediately report the underlying child
        // instead of its Xdnd proxy, without the pointer ever moving.
        let unchanged_bridge = !pressed
            && current.native_since.is_some()
            && current.dest.window != NONE
            && current
                .point
                .is_some_and(|(x, y, _)| (x, y) == (point.0, point.1));
        if !unchanged_bridge && current.point != Some(point) {
            let dest = self.destination(pointer.child)?;
            let a = &self.atoms;
            let previous = current.dest;
            if previous != dest {
                // If we crossed empty space and already started a native
                // drag, Escape may have been consumed by the compositor.
                // Never route a late release to an ordinary managed X app.
                if dest.window != NONE
                    && current.native_since.is_some()
                    && !self
                        .get_numbers(dest.window, a.WM_STATE, a.WM_STATE)?
                        .is_empty()
                {
                    self.end_drag(false);
                    return Ok(());
                }
                if previous.window != NONE {
                    self.send_to(
                        previous.window,
                        previous.proxy,
                        a.XdndLeave,
                        [self.proxy, 0, 0, 0, 0],
                    )?;
                }
                let out = self.drag.as_mut().unwrap();
                out.dest = dest;
                out.accepted = false;
                self.watch(previous.window)?;
                self.watch(dest.window)?;
                if dest.window != NONE {
                    self.send_to(
                        dest.window,
                        dest.proxy,
                        a.XdndEnter,
                        [self.proxy, dest.version << 24, a.Uri, 0, 0],
                    )?;
                }
            }
            if dest.window != NONE {
                self.position(dest, point)?;
            }
            let out = self.drag.as_mut().unwrap();
            out.point = Some(point);
            out.moved = Instant::now();
        } else if !current.accepted
            && current.dest.window != NONE
            && current.native_since.is_some()
            && current.moved.elapsed() < Duration::from_millis(500)
            && current.sent.elapsed() >= Duration::from_millis(16)
        {
            // The compositor can answer the first Position before the
            // native target has selected Copy. Re-query while stationary.
            self.position(current.dest, point)?;
        }
        if !pressed {
            let out = self.drag.as_mut().unwrap();
            if out.dest.window == NONE {
                self.end_drag(false);
            } else {
                out.released = Some(Instant::now());
                self.drop_if_accepted()?;
            }
        }
        Ok(())
    }
    fn end_drag(&mut self, ok: bool) {
        if let Some(d) = self.drag.take() {
            let _ = self.watch(d.dest.window);
            if !d.claimed {
                self.emit(Event::Lost(d.offer.id, false));
                return;
            }
            if !d.dropped && d.dest.window != NONE {
                let _ = self.send_to(
                    d.dest.window,
                    d.dest.proxy,
                    self.atoms.XdndLeave,
                    [self.proxy, 0, 0, 0, 0],
                );
            }
            // The original timestamp makes this a no-op if another drag has
            // already acquired the selection. Never clear CLIPBOARD here.
            let _ = self
                .conn
                .set_selection_owner(NONE, self.atoms.XdndSelection, d.offer.time);
            self.emit(Event::Lost(d.offer.id, ok));
        }
    }
    fn handle(&mut self, event: XEvent) -> XResult<()> {
        let a = &self.atoms;
        match event {
            XEvent::SelectionRequest(req) => self.selection_request(req)?,
            XEvent::SelectionClear(clear) if clear.selection == a.CLIPBOARD => {
                if let Some(old) = self.clipboard.take() {
                    self.emit(Event::Lost(old.id, false))
                }
            }
            XEvent::SelectionClear(clear) if clear.selection == a.XdndSelection => {
                self.end_drag(false)
            }
            XEvent::XfixesSelectionNotify(notice) if notice.selection == a.CLIPBOARD => {
                self.generation += 1;
            }
            XEvent::SelectionNotify(e)
                if self.read.as_ref().is_some_and(|r| {
                    e.requestor == r.requestor && e.selection == r.selection && e.target == r.target
                }) =>
            {
                if e.property == a.TABA_URI {
                    self.received(true)?;
                } else if let Some(r) = self.read.as_mut()
                    && !r.drag
                    && r.target == a.Uri
                {
                    r.target = a.Gnome;
                    self.conn.convert_selection(
                        r.requestor,
                        r.selection,
                        r.target,
                        a.TABA_URI,
                        CURRENT_TIME,
                    )?;
                } else {
                    self.abort_read(empty());
                }
            }
            XEvent::PropertyNotify(e) if e.state == x::Property::DELETE => self.next_chunk(e)?,
            XEvent::PropertyNotify(e) if e.window == self.proxy && e.atom == a.TABA_CLOCK => {
                if let Some(intent) = &mut self.intent {
                    intent.time = e.time;
                }
            }
            XEvent::PropertyNotify(e)
                if e.atom == a.TABA_URI
                    && self
                        .read
                        .as_ref()
                        .is_some_and(|r| e.window == r.requestor && r.minimum.is_some()) =>
            {
                self.received(false)?
            }
            XEvent::PropertyNotify(e) if e.window == self.main && e.atom == a.XDND_DATA => {
                if self.direct_data().is_err() {
                    self.direct_error(unavailable());
                }
            }
            XEvent::XfixesSelectionNotify(notice)
                if notice.selection == a.XdndSelection && notice.owner != NONE =>
            {
                self.forget_direct();
            }
            XEvent::UnmapNotify(x::UnmapNotifyEvent { window, .. })
            | XEvent::DestroyNotify(x::DestroyNotifyEvent { window, .. })
                if self
                    .drag
                    .as_ref()
                    .is_some_and(|d| d.dest.window == window && !d.dropped) =>
            {
                self.end_drag(false);
            }
            XEvent::ClientMessage(e) => self.incoming(e)?,
            _ => (),
        }
        Ok(())
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn incr_requires_one_complete_bounded_word() {
        let mut reply = x::GetPropertyReply {
            format: 32,
            value_len: 1,
            value: 42u32.to_ne_bytes().to_vec(),
            ..Default::default()
        };
        assert_eq!(minimum_bytes(&reply).unwrap(), 42);
        reply.value.extend(1u32.to_ne_bytes());
        assert!(minimum_bytes(&reply).is_err());
        reply.value.clear();
        assert!(minimum_bytes(&reply).is_err());
        reply.value = (MAX_BYTES as u32 + 1).to_ne_bytes().to_vec();
        assert!(minimum_bytes(&reply).is_err());
        reply.value = 0u32.to_ne_bytes().to_vec();
        reply.bytes_after = 4;
        assert!(minimum_bytes(&reply).is_err());
        reply.bytes_after = 0;
        reply.format = 8;
        assert!(minimum_bytes(&reply).is_err());
    }
}
