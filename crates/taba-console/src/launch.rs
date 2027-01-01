use std::{
    ffi::OsString,
    io::{self, IsTerminal},
    path::PathBuf,
    process::ExitCode,
};

#[derive(Clone, Copy)]
pub struct Signals {
    pub interactive: bool,
    desktop_launch: bool,
    gui: bool,
    tui: bool,
}
impl Signals {
    pub fn collect(_bare: bool) -> Self {
        let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
        #[cfg(windows)]
        let desktop_launch = interactive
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
        #[cfg(target_os = "linux")]
        let desktop_launch = _bare
            && cfg!(feature = "gui")
            && !io::stdin().is_terminal()
            && !io::stdout().is_terminal()
            && !io::stderr().is_terminal()
            && linux_desktop_launch();
        #[cfg(not(any(windows, target_os = "linux")))]
        let desktop_launch = false;
        Self {
            interactive,
            desktop_launch,
            gui: cfg!(feature = "gui"),
            tui: cfg!(feature = "tui"),
        }
    }
}

#[cfg(target_os = "linux")]
fn has_display() -> bool {
    ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()))
}

#[cfg(target_os = "linux")]
fn linux_desktop_launch() -> bool {
    use std::os::unix::{fs::FileTypeExt, process::parent_id};
    if !has_display()
        || ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
    {
        return false;
    }
    // Dolphin can exec a bare ELF without an activation token on Xwayland.
    if std::fs::read_link(format!("/proc/{}/exe", parent_id()))
        .is_ok_and(|path| path.file_name().is_some_and(|name| name == "dolphin"))
    {
        return true;
    }
    // Launchers may delegate to the session manager. A token inherited by
    // a script must not turn its captured stdout or output file into a GUI.
    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()))
        && std::fs::metadata("/proc/self/fd/1")
            .is_ok_and(|m| m.file_type().is_char_device() || m.file_type().is_socket())
}
#[derive(Debug, PartialEq)]
pub enum Route {
    Cli,
    Usage,
    Gui(Option<PathBuf>),
    Tui,
    Error(&'static str),
}

pub fn is_command(name: &str) -> bool {
    use clap::CommandFactory;
    crate::cli::App::command().find_subcommand(name).is_some()
}

pub fn route(args: &[OsString], signals: Signals) -> Route {
    let first = args.first().and_then(|v| v.to_str());
    let explicit = matches!(first, Some("--gui" | "--tui" | "tui"));
    if !explicit
        && (first.is_some_and(is_command)
            || matches!(first, Some("help" | "__worker" | "jobs" | "batch"))
            || args
                .first()
                .is_some_and(|v| v != "--" && v.as_encoded_bytes().starts_with(b"-")))
    {
        return Route::Cli;
    }
    let gui = first == Some("--gui") || (!explicit && signals.gui && signals.desktop_launch);
    if gui {
        if !signals.gui {
            return Route::Error("usage.nogui");
        }
        let rest = &args[usize::from(explicit)..];
        return match rest {
            [] => Route::Gui(None),
            [dash] if explicit && dash == "--" => Route::Gui(None),
            [dash, path] if dash == "--" => Route::Gui(Some(path.into())),
            [path] if !path.as_encoded_bytes().starts_with(b"-") => Route::Gui(Some(path.into())),
            _ => Route::Error("usage.guipath"),
        };
    }
    if args.is_empty() && (!signals.interactive || !signals.tui) {
        return Route::Usage;
    }
    if !signals.tui {
        return Route::Error("usage.notui");
    }
    if args.last().is_some_and(|a| a == "--") && args.len() == 1 + usize::from(explicit) {
        return Route::Error("usage.missing");
    }
    Route::Tui
}

pub fn desktop(path: Option<PathBuf>, _signals: Signals) -> ExitCode {
    #[cfg(feature = "gui")]
    {
        use taba_core::integration::{Action, Launch};
        let paths = match path.as_deref().map(std::path::absolute).transpose() {
            Ok(path) => path.into_iter().collect(),
            Err(error) => return crate::cli::output("help", false, Err(error.into())),
        };
        desktop_request(
            Launch {
                paths,
                action: Action::Open,
                new_window: false,
            },
            _signals,
        )
    }
    #[cfg(not(feature = "gui"))]
    {
        let _ = path;
        unreachable!()
    }
}

#[cfg(feature = "gui")]
pub fn desktop_request(request: taba_core::integration::Launch, _signals: Signals) -> ExitCode {
    #[cfg(windows)]
    if _signals.desktop_launch {
        unsafe {
            windows_sys::Win32::System::Console::FreeConsole();
        }
    }
    #[cfg(target_os = "linux")]
    if !has_display() {
        eprintln!("{}", taba_core::Language::cli().text("cli.nodisplay"));
        return ExitCode::FAILURE;
    }
    match taba_desktop::run(request) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => crate::cli::output("help", false, Err(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TTY: Signals = Signals {
        interactive: true,
        desktop_launch: false,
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
            desktop_launch: true,
            ..TTY
        };
        assert_eq!(decide(&[], pipe), Route::Usage);
        assert_eq!(decide(&[], TTY), Route::Tui);
        assert_eq!(decide(&[], desktop), Route::Gui(None));
        for signal in [TTY, pipe, desktop] {
            for cmd in [
                "list",
                "jobs",
                "batch",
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
