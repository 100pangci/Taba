mod cli;
mod close;
#[cfg(feature = "tui")]
mod tui;
use clap::Parser;
use std::{
    io::{self, IsTerminal},
    process::ExitCode,
};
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
    #[cfg(target_os = "linux")]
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
            || (args.len() == 3
                && args[2]
                    .to_str()
                    .is_some_and(|s| matches!(s, "tui" | "create" | "extract" | "list" | "test"))))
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
    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
    if first.is_empty() && (!interactive || !cfg!(feature = "tui")) {
        println!(
            "Taba {}  ·  taba {}<list|test|extract|create> …  ·  taba --help",
            taba_core::VERSION,
            if cfg!(feature = "tui") {
                "tui [路径]  /  "
            } else {
                ""
            }
        );
        return ExitCode::SUCCESS;
    }
    #[cfg(feature = "tui")]
    if !matches!(
        first.as_str(),
        "list" | "test" | "extract" | "create" | "jobs" | "engines" | "batch" | "tui" | "help"
    ) && !first.starts_with('-')
    {
        args.insert(1, "tui".into());
    }
    let name = match first.as_str() {
        "list" | "test" | "extract" | "create" | "jobs" | "engines" | "batch" | "tui" => {
            first.as_str()
        }
        _ => "help",
    };
    // Reject password options before a value-taking parameter (such as
    // --entry) can accidentally treat one as a literal and echo it in an error.
    if args
        .iter()
        .skip(2)
        .take_while(|s| *s != "--")
        .any(|s| password_argument(s))
    {
        return cli::output(
            name,
            json,
            Err(Error::new(
                Code::Usage,
                "禁止在参数中传入密码。请使用 --password-stdin 和重定向的标准输入。",
            )),
        );
    }
    // Hyphenated names are legal, but never swallow an entire option as
    // a missing value. A leading double dash can still be written --entry=--name.
    if name == "extract"
        && args
            .windows(2)
            .take_while(|p| p[0] != "--")
            .any(|pair| pair[0] == "--entry" && pair[1].to_string_lossy().starts_with("--"))
    {
        return cli::output(
            name,
            json,
            Err(Error::new(
                Code::Usage,
                "--entry 缺少名称。名称以两个短横线开头时请用 --entry=--名称。",
            )),
        );
    }
    let app = match cli::App::try_parse_from(args) {
        Ok(app) => app,
        Err(e) if e.exit_code() == 0 => {
            if json {
                return cli::print_help(name, e.to_string());
            }
            let _ = e.print();
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            let reason = if std::env::args_os().any(|s| {
                (s.to_string_lossy().starts_with("--password") && s != "--password-stdin")
                    || s.to_string_lossy().starts_with("-p")
            }) {
                "禁止在参数中传入密码。请使用 --password-stdin 和重定向的标准输入。".into()
            } else if json {
                format!("参数无效或缺少必填参数，请运行 taba {name} --help")
            } else {
                e.to_string()
            };
            return cli::output(name, json, Err(Error::new(Code::Usage, reason)));
        }
    };
    #[cfg(feature = "tui")]
    if let cli::Command::Tui { path } = app.command {
        if !interactive {
            return cli::output(
                "tui",
                false,
                Err(Error::new(
                    Code::Usage,
                    "全屏终端需要未重定向的标准输入和标准输出。脚本请使用 list、test、extract 或 create。",
                )),
            );
        }
        return match tui::run(&path) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => cli::output("tui", false, Err(e.into())),
        };
    }
    cli::output(name, json, cli::execute(app.command))
}
