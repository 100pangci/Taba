//! Explorer file lists only. Never consume IDataObject virtual streams,
//! execute a handler to materialize a shell item or request a move.
use super::*;
use ::windows::{
    Win32::{
        Foundation::{
            DATA_S_SAMEFORMATETC, DV_E_FORMATETC, E_NOTIMPL, GlobalFree, HANDLE, HGLOBAL, HWND,
            OLE_E_ADVISENOTSUPPORTED, S_OK,
        },
        System::{
            Com::{
                DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IAdviseSink, IDataObject,
                IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, STGMEDIUM, STGMEDIUM_0,
                TYMED_HGLOBAL,
            },
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
                IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{CF_HDROP, DROPEFFECT_COPY, IDropSource, OleInitialize, OleUninitialize},
        },
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
            Shell::{DROPFILES, DragQueryFileW, HDROP, SHCreateStdEnumFmtEtc, SHDoDragDrop},
            WindowsAndMessaging::GetForegroundWindow,
        },
    },
    core::{BOOL, HRESULT, Ref, Result as WinResult, implement, w},
};
use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    time::Duration,
};
use taba_core::transfer::MAX_BYTES;

const DROP: u32 = CF_HDROP.0 as u32;

fn encode(files: &[PathBuf]) -> Result<Vec<u8>> {
    if files.is_empty() || files.len() > 100_000 {
        return Err(empty());
    }
    let mut data = vec![0; size_of::<DROPFILES>()];
    data[0..4].copy_from_slice(&(size_of::<DROPFILES>() as u32).to_le_bytes());
    data[std::mem::offset_of!(DROPFILES, fWide)] = 1;
    for file in files {
        if !file.is_absolute() {
            return Err(empty());
        }
        for ch in file.as_os_str().encode_wide() {
            if ch == 0 || data.len() + 6 > MAX_BYTES {
                return Err(Error::option("transfer.limit"));
            }
            data.extend(ch.to_le_bytes());
        }
        data.extend([0, 0]);
    }
    data.extend([0, 0]);
    Ok(data)
}

/// Transfers ownership exactly once, to either the OS or the STGMEDIUM.
struct Block(HGLOBAL);
impl Block {
    fn new(bytes: &[u8]) -> WinResult<Self> {
        unsafe {
            let block = Self(GlobalAlloc(GMEM_MOVEABLE, bytes.len())?);
            let ptr = GlobalLock(block.0);
            if ptr.is_null() {
                return Err(windows_core::Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
            let _ = GlobalUnlock(block.0);
            Ok(block)
        }
    }
    fn put(self, format: u32) -> WinResult<()> {
        unsafe {
            SetClipboardData(format, Some(HANDLE(self.0.0)))?;
        }
        std::mem::forget(self);
        Ok(())
    }
}
impl Drop for Block {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalFree(Some(self.0));
        }
    }
}

struct Clipboard;
impl Clipboard {
    fn open(hwnd: HWND, expected: u32) -> Result<Self> {
        unsafe {
            OpenClipboard(Some(hwnd)).map_err(|_| unavailable())?;
            let guard = Self;
            if expected == 0
                || expected != GetClipboardSequenceNumber()
                || GetForegroundWindow() != hwnd
            {
                return Err(stale());
            }
            Ok(guard)
        }
    }
}
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn receive(mem: HGLOBAL) -> Result<Vec<PathBuf>> {
    unsafe {
        let bytes = GlobalSize(mem);
        if !(size_of::<DROPFILES>() + 2..=MAX_BYTES).contains(&bytes) {
            return Err(empty());
        }
        let drop = HDROP(mem.0);
        let n = DragQueryFileW(drop, u32::MAX, None);
        if !(1..=100_000).contains(&n) {
            return Err(empty());
        }
        let mut paths = Vec::with_capacity(n as usize);
        let mut capacity = MAX_BYTES / 2;
        for i in 0..n {
            let len = DragQueryFileW(drop, i, None);
            if !(1..=32767).contains(&len) {
                return Err(empty());
            }
            capacity = capacity.checked_sub(len as usize + 1).ok_or_else(empty)?;
            let mut buf = vec![0; len as usize + 1];
            if DragQueryFileW(drop, i, Some(&mut buf)) != len {
                return Err(empty());
            }
            paths.push(OsString::from_wide(&buf[..len as usize]).into());
        }
        Ok(paths)
    }
}
fn read(hwnd: HWND, expected: u32) -> Result<Vec<PathBuf>> {
    let _guard = Clipboard::open(hwnd, expected)?;
    unsafe {
        IsClipboardFormatAvailable(DROP).map_err(|_| empty())?;
        let handle = GetClipboardData(DROP).map_err(|_| empty())?;
        receive(HGLOBAL(handle.0))
    }
}

fn publish(hwnd: HWND, expected: u32, bytes: &[u8]) -> Result<u32> {
    let data = Block::new(bytes).map_err(|_| unavailable())?;
    let copy = Block::new(&DROPEFFECT_COPY.0.to_le_bytes()).map_err(|_| unavailable())?;
    let preferred = unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) };
    let _guard = Clipboard::open(hwnd, expected)?;
    // The user's copy request is still current under the clipboard lock.
    // Neither cancellation, ownership loss nor shutdown ever empties it.
    unsafe {
        EmptyClipboard().map_err(|_| unavailable())?;
    }
    data.put(DROP).map_err(|_| unavailable())?;
    if preferred != 0 {
        let _ = copy.put(preferred);
    }
    Ok(unsafe { GetClipboardSequenceNumber() })
}

#[implement(IDataObject)]
struct Files(Vec<u8>);

fn format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}
#[allow(non_snake_case)]
impl IDataObject_Impl for Files_Impl {
    fn GetData(&self, format: *const FORMATETC) -> WinResult<STGMEDIUM> {
        self.QueryGetData(format).ok()?;
        let block = Block::new(&self.0)?;
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: block.0 },
            ..Default::default()
        };
        std::mem::forget(block);
        Ok(medium)
    }
    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }
    fn QueryGetData(&self, query: *const FORMATETC) -> HRESULT {
        let Some(q) = (unsafe { query.as_ref() }) else {
            return DV_E_FORMATETC;
        };
        if q.cfFormat == CF_HDROP.0
            && q.dwAspect == DVASPECT_CONTENT.0
            && q.lindex == -1
            && q.tymed & TYMED_HGLOBAL.0 as u32 != 0
        {
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }
    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        if !out.is_null() {
            unsafe {
                (*out).ptd = std::ptr::null_mut();
            }
        }
        DATA_S_SAMEFORMATETC
    }
    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }
    fn EnumFormatEtc(&self, direction: u32) -> WinResult<IEnumFORMATETC> {
        if direction != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        unsafe { SHCreateStdEnumFmtEtc(&[format()]) }
    }
    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> WinResult<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
    fn DUnadvise(&self, _: u32) -> WinResult<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
    fn EnumDAdvise(&self) -> WinResult<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

pub(super) struct Windows {
    tx: mpsc::Sender<(FileRequest, u32)>,
    events: mpsc::Sender<Event>,
}
impl Windows {
    pub fn open(handle: isize, events: mpsc::Sender<Event>) -> Self {
        let (tx, rx) = mpsc::channel();
        let output = events.clone();
        std::thread::spawn(move || {
            if unsafe { OleInitialize(None) }.is_err() {
                let _ = output.send(Event::Failed);
                return;
            }
            drive(HWND(handle as _), rx, output);
            unsafe {
                OleUninitialize();
            }
        });
        Self { tx, events }
    }
}
impl Driver for Windows {
    fn physical(&self) -> bool {
        false
    }
    fn request(&mut self, item: FileRequest) {
        let sequence = unsafe { GetClipboardSequenceNumber() };
        if self.tx.send((item, sequence)).is_err() {
            let _ = self.events.send(Event::Failed);
        }
    }
}
fn drive(hwnd: HWND, rx: mpsc::Receiver<(FileRequest, u32)>, tx: mpsc::Sender<Event>) {
    let mut owned: Option<(u64, u32, Arc<FileSet>)> = None;
    let mut intent = None;
    loop {
        if owned
            .as_ref()
            .is_some_and(|(_, seq, _)| *seq != unsafe { GetClipboardSequenceNumber() })
        {
            let (id, _, _) = owned.take().unwrap();
            let _ = tx.send(Event::Lost(id, false));
        }
        let (request, sequence) = match rx.recv_timeout(Duration::from_millis(160)) {
            Ok(v) => v,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        };
        match request {
            FileRequest::Begin(id, kind) => intent = Some((id, kind, sequence)),
            FileRequest::CancelDrag => {
                if matches!(intent, Some((_, SendKind::Drag, _))) {
                    intent = None;
                }
            }
            FileRequest::Read(id) => {
                let _ = tx.send(Event::Read(id, read(hwnd, sequence)));
            }
            FileRequest::Publish(id, kind, files) => {
                let result = (|| {
                    let (_, _, expected) = intent
                        .take()
                        .filter(|&(i, k, _)| i == id && k == kind)
                        .ok_or_else(stale)?;
                    let bytes = encode(files.paths())?;
                    if kind == SendKind::Clipboard {
                        let seq = publish(hwnd, expected, &bytes)?;
                        if let Some((old, _, _)) = owned.replace((id, seq, files)) {
                            let _ = tx.send(Event::Lost(old, false));
                        }
                    } else {
                        if unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) } >= 0 {
                            return Err(stale());
                        }
                        let data: IDataObject = Files(bytes).into();
                        let _ = tx.send(Event::Published(id, kind, Ok(())));
                        let effect = unsafe {
                            SHDoDragDrop(Some(hwnd), &data, None::<&IDropSource>, DROPEFFECT_COPY)
                        };
                        let _ = tx.send(Event::Lost(
                            id,
                            effect.is_ok_and(|effect| effect == DROPEFFECT_COPY),
                        ));
                        drop(files);
                    }
                    Ok(())
                })();
                if kind == SendKind::Clipboard || result.is_err() {
                    let _ = tx.send(Event::Published(id, kind, result));
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shell_reads_unicode_files_without_using_the_system_clipboard() {
        let files = vec![
            PathBuf::from(r"C:\plain\one #%.txt"),
            PathBuf::from(r"D:\测试\第二"),
        ];
        let bytes = encode(&files).unwrap();
        assert_eq!(bytes[bytes.len() - 4..], [0, 0, 0, 0]);
        let data: IDataObject = Files(bytes).into();
        unsafe {
            let mut medium = data.GetData(&format()).unwrap();
            let paths = receive(medium.u.hGlobal);
            ::windows::Win32::System::Ole::ReleaseStgMedium(&mut medium);
            assert_eq!(paths.unwrap(), files);
            let bad = FORMATETC {
                cfFormat: 1,
                ..format()
            };
            assert!(data.GetData(&bad).is_err());
        }
    }
}
