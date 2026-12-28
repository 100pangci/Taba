//! IFileOpenDialog with an explicit starting folder. FOS_NOCHANGEDIR keeps CLI paths stable.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::PathBuf;
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::*,
        UI::Shell::*,
    },
    core::{HRESULT, HSTRING, Result},
};
pub fn parent(window: &gpui::Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}
pub fn choose(file: bool, start: PathBuf, owner: Option<isize>) -> Result<Option<PathBuf>> {
    // A fresh STA is used because a reused worker can already belong to an MTA.
    std::thread::spawn(move || {
        // SAFETY: all COM objects are released on their originating thread before CoUninitialize.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
            let result = (|| {
                let dlg: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                let mut flags =
                    FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR | FOS_DONTADDTORECENT;
                flags |= if file {
                    FOS_FILEMUSTEXIST
                } else {
                    FOS_PICKFOLDERS
                };
                dlg.SetOptions(flags)?;
                let title = HSTRING::from(if file {
                    "打开压缩包"
                } else {
                    "选择目录"
                });
                dlg.SetTitle(&title)?;
                dlg.SetOkButtonLabel(&title)?;
                if let Some(dir) = start.ancestors().find(|p| p.is_dir()) {
                    let name = HSTRING::from(dir.as_os_str());
                    let item: IShellItem = SHCreateItemFromParsingName(&name, None)?;
                    dlg.SetFolder(&item)?;
                }
                if let Err(e) = dlg.Show(owner.map(|h| HWND(h as _))) {
                    if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                        return Ok(None);
                    }
                    return Err(e);
                }
                let path = dlg.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let value = path.to_string();
                CoTaskMemFree(Some(path.0.cast()));
                Ok(Some(PathBuf::from(value?)))
            })();
            CoUninitialize();
            result
        }
    })
    .join()
    .unwrap_or_else(|_| {
        Err(windows::core::Error::from_hresult(
            windows::Win32::Foundation::E_FAIL,
        ))
    })
}
