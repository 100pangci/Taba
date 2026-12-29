//! Native file/folder picker with an explicit starting folder.
//! Windows uses IFileOpenDialog with FOS_NOCHANGEDIR so CLI paths stay stable.
//! Other desktops use the session's native portal helper (kdialog on KDE, zenity
//! on GTK) and never keep a shell process alive after the selection.
#[cfg(windows)]
mod platform {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::path::PathBuf;
    use windows::{
        Win32::{
            Foundation::{ERROR_CANCELLED, HWND},
            System::Com::*,
            UI::Shell::*,
        },
        core::{HSTRING, Result},
    };
    pub fn parent(window: &gpui::Window) -> Option<isize> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        }
    }
    pub fn choose(
        file: bool,
        start: PathBuf,
        owner: Option<isize>,
        lang: taba_core::Language,
    ) -> Result<Option<PathBuf>> {
        // A fresh STA is used because a reused worker can already belong to an MTA.
        std::thread::spawn(move || {
            // SAFETY: all COM objects are released on their originating thread before CoUninitialize.
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
                let result = (|| {
                    let dlg: IFileOpenDialog =
                        CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                    let mut flags = FOS_FORCEFILESYSTEM
                        | FOS_PATHMUSTEXIST
                        | FOS_NOCHANGEDIR
                        | FOS_DONTADDTORECENT;
                    flags |= if file {
                        FOS_FILEMUSTEXIST
                    } else {
                        FOS_PICKFOLDERS
                    };
                    dlg.SetOptions(flags)?;
                    let title = HSTRING::from(lang.text(if file {
                        "picker.archive"
                    } else {
                        "picker.directory"
                    }));
                    dlg.SetTitle(&title)?;
                    dlg.SetOkButtonLabel(&title)?;
                    if let Some(dir) = start.ancestors().find(|p| p.is_dir()) {
                        let name = HSTRING::from(dir.as_os_str());
                        let item: IShellItem = SHCreateItemFromParsingName(&name, None)?;
                        dlg.SetFolder(&item)?;
                    }
                    if let Err(e) = dlg.Show(owner.map(|h| HWND(h as _))) {
                        // windows 0.101 移除了 HRESULT::from_win32，改由 WIN32_ERROR 转换。
                        if e.code() == ERROR_CANCELLED.to_hresult() {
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
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use std::{
        ffi::OsString,
        io,
        path::{Path, PathBuf},
        process::Command,
    };

    pub fn parent(_window: &gpui::Window) -> Option<isize> {
        None
    }

    pub fn choose(
        file: bool,
        start: PathBuf,
        _owner: Option<isize>,
        lang: taba_core::Language,
    ) -> io::Result<Option<PathBuf>> {
        std::thread::spawn(move || choose_sync(file, start, lang))
            .join()
            .unwrap_or_else(|_| Err(io::Error::other(lang.text("picker.thread"))))
    }

    fn choose_sync(
        file: bool,
        start: PathBuf,
        lang: taba_core::Language,
    ) -> io::Result<Option<PathBuf>> {
        let dir = start
            .ancestors()
            .find(|p| p.is_dir())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("/"));
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let kde = desktop
            .split(':')
            .any(|name| name.eq_ignore_ascii_case("KDE"))
            || std::env::var_os("KDE_FULL_SESSION").is_some();
        let attempts: [(&str, bool); 2] = if kde {
            [("kdialog", true), ("zenity", false)]
        } else {
            [("zenity", false), ("kdialog", true)]
        };
        let mut missing = None;
        for (program, kdialog) in attempts {
            match pick(program, kdialog, file, &dir, lang) {
                Ok(selected) => return Ok(selected),
                Err(error) if error.kind() == io::ErrorKind::NotFound => missing = Some(error),
                Err(error) => return Err(error),
            }
        }
        Err(missing.unwrap_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, lang.text("picker.missing"))
        }))
    }

    fn pick(
        program: &str,
        kdialog: bool,
        file: bool,
        dir: &Path,
        lang: taba_core::Language,
    ) -> io::Result<Option<PathBuf>> {
        let title = lang.text(if file {
            "picker.archive"
        } else {
            "picker.directory"
        });
        let mut command = Command::new(program);
        if kdialog {
            command.arg("--title").arg(title);
            if file {
                command.arg("--getopenfilename").arg(dir);
            } else {
                command.arg("--getexistingdirectory").arg(dir);
            }
        } else {
            let mut start = OsString::from("--filename=");
            start.push(dir);
            if !dir.as_os_str().as_encoded_bytes().ends_with(b"/") {
                start.push("/");
            }
            command
                .arg("--file-selection")
                .arg(format!("--title={title}"))
                .arg(start);
            if !file {
                command.arg("--directory");
            }
        }
        let output = command.output()?;
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if path.is_empty() {
                Ok(None)
            } else {
                Ok(Some(PathBuf::from(path)))
            }
        } else if output.status.code() == Some(1) {
            // Both helpers use exit status 1 for a cancelled dialog.
            Ok(None)
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(io::Error::other(lang.format(
                "picker.exit",
                &[
                    ("program", program),
                    ("code", &format!("{:?}", output.status.code())),
                    ("detail", stderr.trim()),
                ],
            )))
        }
    }
}

#[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
mod platform {
    use std::{io, path::PathBuf};
    pub fn parent(_window: &gpui::Window) -> Option<isize> {
        None
    }
    pub fn choose(
        _file: bool,
        _start: PathBuf,
        _owner: Option<isize>,
        lang: taba_core::Language,
    ) -> io::Result<Option<PathBuf>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            lang.text("picker.unsupported"),
        ))
    }
}

pub use platform::{choose, parent};
