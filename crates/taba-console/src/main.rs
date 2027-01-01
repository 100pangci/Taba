mod cli;
mod close;
#[cfg(feature = "gui")]
mod desktop_args;
mod launch;
#[cfg(feature = "tui")]
mod tui;
use clap::Parser;
use std::process::ExitCode;
use taba_core::{Code, Error};
fn password_argument(s: &std::ffi::OsStr) -> bool {
    let arg = s.to_string_lossy();
    arg == "--password"
        || arg.starts_with("--password=")
        || arg.starts_with("--password-stdin=")
        || arg == "-p"
        || arg.starts_with("-p=")
}
fn main() -> ExitCode {
    let mut args = std::env::args_os().collect::<Vec<_>>();
    if args.len() == 2 && args[1] == "--build-features" {
        println!(
            "{}",
            serde_json::json!({"gui":cfg!(feature="gui"),"tui":cfg!(feature="tui")})
        );
        return ExitCode::SUCCESS;
    }
    #[cfg(any(windows, target_os = "linux"))]
    if args.len() == 2 && args[1] == "__worker" {
        return if taba_core::queue::worker().is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    // Retain Clap's "help <command>" alias without advertising an extra command.
    if args.get(1).is_some_and(|s| s == "help")
        && (args.len() == 2
            || (args.len() == 3 && args[2].to_str().is_some_and(launch::is_command)))
    {
        args.remove(1);
        args.push("--help".into());
    }
    let first = args
        .get(1)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let json = args
        .iter()
        .skip(1)
        .take_while(|a| *a != "--")
        .any(|a| a == "--json");
    let signals = launch::Signals::collect(args.len() == 1);
    #[cfg(feature = "gui")]
    if desktop_args::extended(&args[1..]) {
        // Reject an incomplete shell selection in the sending process.
        // Ordinary single-path startup retains the asynchronous navigator.
        return match desktop_args::parse(&args[2..]).and_then(|request| {
            request.verify()?;
            Ok(request)
        }) {
            Ok(request) => launch::desktop_request(request, signals),
            Err(error) => cli::output("help", json, Err(error)),
        };
    }
    match launch::route(&args[1..], signals) {
        launch::Route::Gui(path) => return launch::desktop(path, signals),
        launch::Route::Error(message) => {
            return cli::output("help", json, Err(Error::msg(Code::Usage, message)));
        }
        launch::Route::Tui => {
            if args.get(1).is_some_and(|s| s == "--tui") {
                args[1] = "tui".into();
            } else if args.get(1).is_none_or(|s| s != "tui") {
                args.insert(1, "tui".into());
            }
        }
        launch::Route::Cli => (),
        launch::Route::Usage => {
            println!(
                "Taba {}  ·  taba {}<list|test|extract|create|update|edit|view> …  ·  taba --help",
                taba_core::VERSION,
                if cfg!(feature = "tui") {
                    taba_core::Language::cli().text("usage.tui")
                } else {
                    ""
                }
            );
            return ExitCode::SUCCESS;
        }
    }
    let name = if launch::is_command(&first) {
        first.as_str()
    } else {
        "help"
    };
    // Reject password options before a value-taking parameter (such as
    // --entry) can accidentally treat one as a literal and echo it in an error.
    if args
        .iter()
        .skip(2)
        .take_while(|s| *s != "--")
        .any(|s| password_argument(s))
    {
        return cli::output(name, json, Err(Error::msg(Code::Usage, "usage.passarg")));
    }
    // Hyphenated names are legal, but never swallow an entire option as
    // a missing value. A leading double dash can still be written --entry=--name.
    if name == "extract"
        && args
            .windows(2)
            .take_while(|p| p[0] != "--")
            .any(|pair| pair[0] == "--entry" && pair[1].to_string_lossy().starts_with("--"))
    {
        return cli::output(name, json, Err(Error::msg(Code::Usage, "usage.badentry")));
    }
    cli::set_help_language(json);
    let app = match cli::App::try_parse_from(args) {
        Ok(app) => app,
        Err(e) if e.exit_code() == 0 => {
            if json {
                return cli::print_help(name, e.to_string());
            }
            use std::io::Write;
            let _ = std::io::stdout().write_all(e.to_string().as_bytes());
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            let error = if std::env::args_os().any(|s| {
                (s.to_string_lossy().starts_with("--password") && s != "--password-stdin")
                    || s.to_string_lossy().starts_with("-p")
            }) {
                Error::msg(Code::Usage, "usage.passarg")
            } else if json {
                Error::localized(
                    Code::Usage,
                    "usage.arguments",
                    [("command", name.to_owned())],
                )
            } else {
                return cli::usage_error(name, &e);
            };
            return cli::output(name, json, Err(error));
        }
    };
    #[cfg(feature = "tui")]
    if let cli::Command::Tui { path } = app.command {
        if !signals.interactive {
            return cli::output("tui", false, Err(Error::msg(Code::Usage, "usage.redirect")));
        }
        return match tui::run(&path) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => cli::output("tui", false, Err(e.into())),
        };
    }
    cli::output(name, json, cli::execute(app.command))
}
