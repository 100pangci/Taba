use std::{
    ffi::OsString,
    io::{self, IsTerminal},
    path::PathBuf,
    process::ExitCode,
};

#[derive(Clone, Copy)]
pub struct Signals {
    pub interactive: bool,
    private_console: bool,
    gui: bool,
    tui: bool,
}
impl Signals {
    pub fn collect() -> Self {
        let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
        #[cfg(windows)]
        let private_console = interactive
            && io::stderr().is_terminal()
            && std::env::var_os("SSH_CONNECTION").is_none()
            && {
                use windows_sys::Win32::System::Console::{
                    GetConsoleProcessList, GetConsoleWindow,
                };
                let mut ids = [0; 2];
                // 独占新控制台且三个流均未重定向，才考虑桌面启动。
                unsafe {
                    GetConsoleProcessList(ids.as_mut_ptr(), 2) == 1
                        && ids[0] == std::process::id()
                        && !GetConsoleWindow().is_null()
                }
            };
        #[cfg(not(windows))]
        let private_console = false;
        Self {
            interactive,
            private_console,
            gui: cfg!(feature = "gui"),
            tui: cfg!(feature = "tui"),
        }
    }
}
#[derive(Debug, PartialEq)]
pub enum Route {
    Cli,
    Usage,
    Gui(Option<PathBuf>),
    Tui,
    Error(&'static str),
}

pub fn route(args: &[OsString], signals: Signals) -> Route {
    let first = args.first().and_then(|v| v.to_str());
    let explicit = matches!(first, Some("--gui" | "--tui" | "tui"));
    if !explicit
        && (matches!(
            first,
            Some(
                "list"
                    | "test"
                    | "extract"
                    | "create"
                    | "jobs"
                    | "engines"
                    | "batch"
                    | "help"
                    | "repair"
                    | "__worker"
            )
        ) || args
            .first()
            .is_some_and(|v| v != "--" && v.as_encoded_bytes().starts_with(b"-")))
    {
        return Route::Cli;
    }
    let gui = first == Some("--gui") || (!explicit && signals.gui && signals.private_console);
    if gui {
        if !signals.gui {
            return Route::Error("此构建不包含桌面界面，请使用完整版。");
        }
        let rest = &args[usize::from(explicit)..];
        return match rest {
            [] => Route::Gui(None),
            [dash] if explicit && dash == "--" => Route::Gui(None),
            [dash, path] if dash == "--" => Route::Gui(Some(path.into())),
            [path] if !path.as_encoded_bytes().starts_with(b"-") => Route::Gui(Some(path.into())),
            _ => Route::Error("桌面模式只接受一个路径，短横线开头的路径请放在 -- 之后。"),
        };
    }
    if args.is_empty() && (!signals.interactive || !signals.tui) {
        return Route::Usage;
    }
    if !signals.tui {
        return Route::Error("此构建不包含全屏终端，请使用终端版或完整版。");
    }
    if args.last().is_some_and(|a| a == "--") && args.len() == 1 + usize::from(explicit) {
        return Route::Error("-- 后缺少路径。");
    }
    Route::Tui
}

pub fn desktop(path: Option<PathBuf>, _signals: Signals) -> ExitCode {
    #[cfg(feature = "gui")]
    {
        #[cfg(windows)]
        if _signals.private_console {
            unsafe {
                windows_sys::Win32::System::Console::FreeConsole();
            }
        }
        #[cfg(target_os = "linux")]
        if !["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()))
        {
            eprintln!("无法打开桌面界面，未检测到 X11 或 Wayland 图形会话。");
            return ExitCode::FAILURE;
        }
        taba_desktop::run(path);
        ExitCode::SUCCESS
    }
    #[cfg(not(feature = "gui"))]
    {
        let _ = path;
        unreachable!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TTY: Signals = Signals {
        interactive: true,
        private_console: false,
        gui: true,
        tui: true,
    };
    fn decide(args: &[&str], s: Signals) -> Route {
        route(&args.iter().map(OsString::from).collect::<Vec<_>>(), s)
    }
    #[test]
    fn precedence() {
        let pipe = Signals {
            interactive: false,
            ..TTY
        };
        let desktop = Signals {
            private_console: true,
            ..TTY
        };
        assert_eq!(decide(&[], pipe), Route::Usage);
        assert_eq!(decide(&[], TTY), Route::Tui);
        assert_eq!(decide(&[], desktop), Route::Gui(None));
        for signal in [TTY, pipe, desktop] {
            for cmd in [
                "list",
                "jobs",
                "engines",
                "--help",
                "--version",
                "--unknown",
                "__worker",
            ] {
                assert_eq!(decide(&[cmd], signal), Route::Cli);
            }
            for name in ["list", "tui", "--gui", "-x", "中文 目录"] {
                assert_eq!(
                    decide(&["--gui", "--", name], signal),
                    Route::Gui(Some(name.into()))
                );
            }
            assert!(matches!(
                decide(&["--gui", "--tui"], signal),
                Route::Error(_)
            ));
            assert_eq!(decide(&["--tui"], signal), Route::Tui);
        }
        assert_eq!(decide(&["--", "list"], TTY), Route::Tui);
        assert!(matches!(
            decide(&["--gui"], Signals { gui: false, ..TTY }),
            Route::Error(_)
        ));
    }
    #[cfg(unix)]
    #[test]
    fn raw_path() {
        use std::os::unix::ffi::OsStringExt;
        let path = OsString::from_vec(vec![255]);
        assert_eq!(route(std::slice::from_ref(&path), TTY), Route::Tui);
        assert_eq!(
            route(&["--gui".into(), path.clone()], TTY),
            Route::Gui(Some(path.into()))
        );
    }
}
