//! Extended shell dispatch is opt-in. The legacy one-path --gui form and
//! the TUI/CLI redirection rules stay in launch::route.
use std::{
    ffi::OsString,
    io::{self, IsTerminal},
    path::PathBuf,
};
use taba_core::{
    Code, Error, Result,
    integration::{self, Action, Launch},
};

pub fn extended(args: &[OsString]) -> bool {
    args.first().is_some_and(|s| s == "--gui")
        && matches!(
            args.get(1).and_then(|s| s.to_str()),
            Some("--new-tab" | "--new-window" | "--action" | "--paths-stdin" | "--nautilus")
        )
}

fn usage() -> Error {
    Error::msg(Code::Usage, "integration.usage")
}

pub fn parse(mut args: &[OsString]) -> Result<Launch> {
    let mut new_window = None;
    let mut action = None;
    let paths = loop {
        let Some((first, tail)) = args.split_first() else {
            if action.is_some() {
                return Err(usage());
            }
            break vec![];
        };
        args = tail;
        match first.to_str() {
            Some("--new-tab" | "--new-window") if new_window.is_none() => {
                new_window = Some(first == "--new-window")
            }
            Some("--action") if action.is_none() => {
                let (value, tail) = args.split_first().ok_or_else(usage)?;
                action = Some(
                    value
                        .to_str()
                        .and_then(Action::from_key)
                        .ok_or_else(usage)?,
                );
                args = tail;
            }
            Some("--") => {
                break args
                    .iter()
                    .map(|s| {
                        if s.is_empty() {
                            return Err(usage());
                        }
                        Ok(std::path::absolute(PathBuf::from(s))?)
                    })
                    .collect::<Result<Vec<_>>>()?;
            }
            Some("--paths-stdin")
                if args.is_empty() && action.is_some() && !io::stdin().is_terminal() =>
            {
                break integration::read_paths(io::stdin().lock())?;
            }
            #[cfg(target_os = "linux")]
            Some("--nautilus") if args.is_empty() && action.is_some() => {
                break integration::nautilus_paths()?;
            }
            _ => return Err(usage()),
        }
    };
    let request = Launch {
        paths,
        new_window: new_window.unwrap_or(false),
        action: action.unwrap_or(Action::Open),
    };
    request.validate()?;
    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn argv(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }
    #[test]
    fn separate_names_from_options_and_keep_order() {
        assert!(!extended(&argv(&["--gui", "--", "--action"])));
        assert!(!extended(&argv(&["--tui", "--new-tab"])));
        let args = argv(&[
            "--gui",
            "--action",
            "quick-add",
            "--new-window",
            "--",
            "--gui",
            "文件夹 a",
            "--password",
            "--action",
        ]);
        assert!(extended(&args));
        let request = parse(&args[1..]).unwrap();
        assert_eq!(request.action, Action::Quick);
        assert!(request.new_window);
        assert_eq!(
            request.paths,
            args[5..]
                .iter()
                .map(|path| std::path::absolute(path).unwrap())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn conflicting_or_empty_envelopes_are_errors() {
        for args in [
            &["--new-tab", "--new-window"][..],
            &["--action", "not-real", "--", "doc"],
            &["--action", "extract", "--"],
            &["--action", "open", "--", ""],
            &["--action", "extract", "--action", "add", "--", "one"],
            &["--paths-stdin"],
            &["--action", "add", "--paths-stdin", "x"],
            &["--action", "add", "--nautilus", "--"],
            &["--action", "open", "--password", "secret"],
            &["--new-window", "two"],
        ] {
            assert!(parse(&argv(args)).is_err(), "{args:?}");
        }
    }
}
