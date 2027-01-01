use clap::{Args, Parser, Subcommand};
use serde::Serialize;
use std::{
    io::{self, BufRead, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};
use taba_core::*;
use zeroize::Zeroizing;
#[path = "compression.rs"]
mod compression;
#[path = "view.rs"]
mod view;

// Clap receives localized definitions. No user data or rendered help is scanned.
// Structured help is pinned to the original language for script consumers.
static HELP_LANGUAGE: std::sync::OnceLock<Language> = std::sync::OnceLock::new();

pub fn set_help_language(json: bool) {
    let _ = HELP_LANGUAGE.set(if json {
        Language::Chinese
    } else {
        Language::cli()
    });
}

pub(crate) fn help_text(id: &'static str) -> &'static str {
    HELP_LANGUAGE
        .get()
        .copied()
        .unwrap_or(Language::Chinese)
        .text(id)
}

fn help_template(top: bool) -> String {
    let (about, section, body) = if top {
        ("{about}  {version}", "cli.commands", "{subcommands}")
    } else {
        ("{about}", "cli.path", "{positionals}")
    };
    format!(
        "{about}\n\n{}  {{usage}}\n\n{}\n{body}\n\n{}\n{{options}}{{after-help}}",
        help_text("cli.usage"),
        help_text(section),
        help_text("cli.flags")
    )
}

fn start_help() -> String {
    let keys: &[&str] = match (cfg!(feature = "gui"), cfg!(feature = "tui")) {
        (true, true) => &["cli.full", "cli.also", "cli.desktop_actions", "cli.script"],
        (true, false) => &["cli.gui", "cli.script"],
        (false, true) => &["cli.terminal", "cli.script"],
        (false, false) => &["cli.slim"],
    };
    keys.iter()
        .map(|id| help_text(id))
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Parser)]
#[command(
    name = "taba",
    version,
    about = format!("Taba · {}", help_text("cli.title")),
    propagate_version = true,
    disable_help_flag = true,
    disable_help_subcommand = true,
    disable_version_flag = true,
    help_template = help_template(true),
    after_help = start_help()
)]
pub struct App {
    #[arg(short = 'h', long, global = true, action = clap::ArgAction::Help, display_order=90, help=help_text("cli.help"))]
    help: Option<bool>,
    #[arg(short = 'V', long, global = true, action = clap::ArgAction::Version, display_order=91, help=help_text("cli.version"))]
    version: Option<bool>,
    #[command(subcommand)]
    pub command: Command,
}
#[derive(Subcommand)]
pub enum Command {
    #[cfg(feature = "gui")]
    #[command(about=help_text("cli.integration"), help_template=help_template(false), after_help=help_text("cli.integration_example"))]
    Integration {
        #[arg(value_parser=["status","install","repair","uninstall"], help=help_text("cli.integration_op"))]
        operation: String,
        #[arg(long, help=help_text("cli.integration_ext"))]
        extensions: Option<String>,
        #[arg(long, help=help_text("cli.integration_menu"))]
        menus: Option<String>,
        #[arg(long)]
        json: bool,
    },
    #[cfg(any(windows, target_os = "linux"))]
    #[command(about=help_text("cli.repair"), help_template=help_template(false))]
    Repair {
        archive: PathBuf,
        #[arg(long, required_unless_present="plan", help = help_text("cli.output"))]
        output: Option<PathBuf>,
        #[arg(long, help = help_text("cli.repair_group"))]
        group: bool,
        #[arg(long, help = help_text("cli.repair_plan"))]
        plan: bool,
        #[arg(long,conflicts_with_all=["plan","group"],help=help_text("cli.salvage"))]
        salvage: bool,
        #[arg(long,requires="salvage",help=help_text("cli.stdin"))]
        password_stdin: bool,
        #[arg(long)]
        json: bool,
    },
    #[cfg(any(windows, target_os = "linux"))]
    #[command(help_template=help_template(false), about = help_text("cli.engines"), after_help = help_text("cli.engines_example"))]
    Engines {
        #[arg(long,help=help_text("cli.matrix"))]
        matrix: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(
        help_template=help_template(false), about = help_text("cli.batch"),
        after_help = help_text("cli.batch_example")
    )]
    Batch(Batch),
    #[cfg(any(windows, target_os = "linux"))]
    #[command(
        help_template=help_template(false), about = help_text("cli.jobs"),
        after_help = help_text("cli.jobs_example")
    )]
    Jobs(Jobs),
    #[cfg(feature = "tui")]
    #[command(about = help_text("cli.tui"), help_template=help_template(false),after_help=help_text("cli.interactive"))]
    Tui {
        #[arg(
            default_value = ".",
            hide_default_value = true,
            help = help_text("cli.local")
        )]
        path: PathBuf,
    },
    #[command(about=help_text("cli.edit"),help_template=help_template(true))]
    Edit {
        #[arg(long,global=true,help=help_text("cli.json"))]
        json: bool,
        #[command(subcommand)]
        action: EditTask,
    },
    #[command(about=help_text("cli.view"), help_template=help_template(false), after_help=help_text("cli.view_example"))]
    View(view::Options),
    #[command(about = help_text("cli.list"), help_template=help_template(false))]
    List(Source),
    #[command(about = help_text("cli.test"), help_template=help_template(false))]
    Test(Source),
    #[command(about = help_text("cli.extract"), help_template=help_template(false), after_help=[help_text("cli.recursive"), help_text("cli.extract_example")].join("\n"))]
    Extract {
        #[command(flatten)]
        source: Source,
        #[arg(long, help = help_text("cli.dest"))]
        dest: PathBuf,
        #[arg(
            long,
            default_value = "",
            hide_default_value = true,
            help = help_text("cli.base")
        )]
        base: String,
        #[arg(
            long = "entry",
            value_name = "ENTRY",
            allow_hyphen_values = true,
            help = help_text("cli.entry")
        )]
        entries: Vec<String>,
        #[arg(long, default_value="fail", value_parser=["fail","skip","rename","overwrite","newer","ask"],hide_possible_values=true, hide_default_value=true, help=help_text("cli.conflict"))]
        on_conflict: String,
        #[arg(long, value_parser=["rename","skip"],conflicts_with="skip_links",help=help_text("cli.duplicates"))]
        duplicates: Option<String>,
        #[arg(long,help=help_text("cli.skip_links"))]
        skip_links: bool,
        #[arg(long,help=help_text("cli.extract_plan"))]
        plan: bool,
        #[arg(long,help=help_text("cli.smart"))]
        smart: bool,
        #[arg(long,requires="smart",help=help_text("cli.smart_target"))]
        target: Option<PathBuf>,
    },
    #[command(about=help_text("cli.update"),help_template=help_template(false))]
    Update {
        #[arg(help=help_text("cli.source"))]
        archive: PathBuf,
        #[arg(required=true,num_args=1..,help=help_text("cli.inputs"))]
        sources: Vec<PathBuf>,
        #[arg(long,help=help_text("cli.inner"))]
        inner: Vec<String>,
        #[arg(long,default_value="",hide_default_value=true,help=help_text("cli.at"))]
        at: String,
        #[arg(long,help=help_text("cli.replace"))]
        replace: bool,
        #[arg(long,help=help_text("cli.update_plan"))]
        plan: bool,
        #[arg(long,value_parser=["add","replace","update","sync"],help=help_text("cli.update_mode"))]
        mode: Option<String>,
        #[arg(long,help=help_text("cli.include"))]
        include: Vec<String>,
        #[arg(long,help=help_text("cli.exclude"))]
        exclude: Vec<String>,
        #[arg(long,requires="mode",conflicts_with="plan",help=help_text("cli.confirm_sync"))]
        confirm_sync: Option<String>,
        #[arg(long,help=help_text("cli.json"))]
        json: bool,
    },
    #[command(about = help_text("cli.create"), help_template=help_template(false), after_help=[help_text("cli.password"), help_text("cli.create_example")].join("\n"))]
    Create {
        #[arg(help = help_text("cli.archive"))]
        output: PathBuf,
        #[arg(required=true,num_args=1..,help=help_text("cli.inputs"))]
        sources: Vec<PathBuf>,
        #[arg(long, value_parser=["7z","zip","rar","tar","tar.gz","tar.bz2","tar.xz"],hide_possible_values=true, help=help_text("cli.format"))]
        format: Option<String>,
        #[arg(long, default_value="normal",value_parser=["store","fastest","fast","normal","good","max"],hide_default_value=true, hide_possible_values=true, help=help_text("cli.level"))]
        level: String,
        #[arg(long, help = help_text("cli.dictionary"))]
        dict_size: Option<String>,
        #[arg(long, help = help_text("cli.volume"))]
        volume_size: Option<String>,
        #[arg(long, help = help_text("cli.encrypt"))]
        encrypt_names: bool,
        #[arg(long, help = help_text("cli.record"))]
        recovery_percent: Option<u8>,
        #[arg(long, help = help_text("cli.solid"))]
        solid: bool,
        #[arg(long, help = help_text("cli.work"))]
        cache_dir: Option<PathBuf>,
        #[command(flatten)]
        flags: Box<compression::CreateFlags>,
        #[command(flatten)]
        common: Common,
    },
}
#[derive(Subcommand)]
pub enum EditTask {
    #[command(about=help_text("cli.checkout"),help_template=help_template(false))]
    Checkout {
        #[arg(help=help_text("cli.source"))]
        archive: PathBuf,
        #[arg(long,help=help_text("cli.inner"))]
        inner: Vec<String>,
        #[arg(long,value_parser=["auto","utf-8","gbk","cp936","gb18030","cp932","cp437"],ignore_case=true,help=help_text("zip.encoding"))]
        encoding: Option<String>,
        #[arg(long,help=help_text("cli.edit_member"))]
        entry: String,
        #[arg(long,help=help_text("cli.stdin"))]
        password_stdin: bool,
    },
    #[command(about=help_text("cli.edits"),help_template=help_template(false))]
    List,
    #[command(about=help_text("cli.edit_check"),help_template=help_template(false))]
    Check { id: String },
    #[command(about=help_text("cli.apply"),help_template=help_template(false))]
    Apply {
        id: String,
        #[arg(long,help=help_text("cli.digest"))]
        sha256: String,
    },
    #[command(about=help_text("cli.export"),help_template=help_template(false))]
    Save {
        id: String,
        #[arg(long,help=help_text("cli.edit_dest"))]
        output: PathBuf,
    },
    #[command(about=help_text("cli.discard"),help_template=help_template(false))]
    Discard {
        id: String,
        #[arg(long,help=help_text("cli.digest"))]
        sha256: String,
    },
}

#[derive(Args)]
pub struct Source {
    #[cfg_attr(any(windows, target_os = "linux"), arg(conflicts_with = "background"))]
    #[arg(long, value_parser=["auto","utf-8","gbk","cp936","gb18030","cp932","cp437"], ignore_case=true, help=help_text("zip.encoding"))]
    encoding: Option<String>,
    #[cfg_attr(any(windows, target_os = "linux"), arg(conflicts_with = "background"))]
    #[arg(long, help = help_text("cli.inner"))]
    inner: Vec<String>,
    #[arg(help = help_text("cli.source"))]
    archive: PathBuf,
    #[command(flatten)]
    common: Common,
}
#[derive(Args)]
pub struct Common {
    #[cfg(any(windows, target_os = "linux"))]
    #[arg(long, help = help_text("cli.background"))]
    background: bool,
    #[cfg(any(windows, target_os = "linux"))]
    #[arg(long, requires = "background", help = help_text("cli.key"))]
    request_id: Option<String>,
    #[arg(long, help = help_text("cli.stdin"))]
    password_stdin: bool,
    #[arg(long, help = help_text("cli.json"))]
    json: bool,
}
fn password(requested: bool) -> Result<Option<Secret>> {
    if !requested {
        return Ok(None);
    }
    if io::stdin().is_terminal() {
        return Err(Error::option("usage.stdin"));
    }
    password_line(io::stdin().lock()).map(Some)
}
fn password_line(reader: impl BufRead) -> Result<Secret> {
    let mut bytes = Zeroizing::new(Vec::new());
    reader
        .take(8194)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| Error::option("usage.read"))?;
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    let s = std::str::from_utf8(&bytes).map_err(|_| Error::option("usage.utf8"))?;
    validate_password(s)?;
    Ok(Secret::new(s.to_owned()))
}
fn read(source: &Source, c: &Control) -> Result<(Archive, Option<Secret>)> {
    read_with_names(source, &[], c)
}
fn read_with_names(
    source: &Source,
    parents: &[String],
    c: &Control,
) -> Result<(Archive, Option<Secret>)> {
    let pass = password(source.common.password_stdin)?;
    let archive = list_chain_with_names(
        &source.archive,
        &source.inner,
        parents,
        pass.as_ref().map(|s| s.as_str()),
        c,
    )?;
    let archive = if let Some(name) = &source.encoding {
        let a = std::sync::Arc::new(archive).zip_names(&name.to_ascii_lowercase(), c)?;
        std::sync::Arc::unwrap_or_clone(a)
    } else {
        archive
    };
    Ok((archive, pass))
}
// Keep the archive in its native form. A 100k item list should occupy one
// index plus a fixed output buffer, including for a non-JSON invocation.
#[derive(Serialize)]
#[serde(untagged)]
enum Payload {
    #[cfg(feature = "gui")]
    Integration(Box<integration::Status>),
    View(Box<view::Output>),
    Extra(serde_json::Value),
    Help {
        text: String,
    },
    List(Archive),
    Update {
        path: String,
        required: u64,
        targets: Vec<UpdateTarget>,
    },
    Write(Report),
    Test {
        format: Format,
        entries: usize,
        warnings: u64,
        verified: bool,
        volumes: usize,
        #[serde(skip)]
        path: PathBuf,
    },
}
#[derive(Serialize)]
struct Document<'a> {
    schema_version: u32,
    command: &'a str,
    status: &'static str,
    data: Option<Payload>,
    error: Option<Error>,
}

pub struct Response {
    data: Payload,
    partial: bool,
}
fn written(r: Report) -> Response {
    Response {
        partial: r.is_partial(),
        data: Payload::Write(r),
    }
}
fn extra(v: serde_json::Value) -> Response {
    Response {
        data: Payload::Extra(v),
        partial: false,
    }
}
fn edit_task(action: EditTask, c: &Control) -> Result<Response> {
    use EditTask::*;
    use serde_json::json;
    let describe = |copy: &edit::Copy| json!({"id":copy.id(),"location":copy.logical_name(),"writable":copy.writable(),"file":copy.path()});
    let checked = |copy: &edit::Copy| -> Result<Response> {
        let snapshot = copy.snapshot(c)?;
        let mut data = describe(copy);
        data["changed"] = json!(snapshot.modified());
        data["sha256"] = json!(hex_lower(&snapshot.digest));
        Ok(extra(data))
    };
    let store = match &action {
        List | Check { .. } => match edit::Store::existing()? {
            Some(store) => store,
            None if matches!(action, List) => return Ok(extra(json!({"copies":[], "damaged":[]}))),
            None => {
                return Err(
                    Error::msg(Code::NotFound, "paths.folder").at(edit::Store::system_path()?)
                );
            }
        },
        _ => edit::Store::system()?,
    };
    let expected = |id: &str, digest: &str| -> Result<edit::Snapshot> {
        let current = store.load(id)?.snapshot(c)?;
        if hex_lower(&current.digest) != digest {
            return Err(Error::msg(Code::Changed, "edit.changed"));
        }
        Ok(current)
    };
    match action {
        List => {
            let entries = store.inventory(c)?;
            let mut result = extra(
                json!({"copies":entries.copies.iter().map(describe).collect::<Vec<_>>(),"damaged":entries.damaged}),
            );
            result.partial = !entries.damaged.is_empty();
            Ok(result)
        }
        Checkout {
            archive,
            inner,
            entry,
            encoding,
            password_stdin,
        } => {
            let pass = password(password_stdin)?;
            let secret = pass.as_ref().map(|s| s.as_str());
            let a = std::sync::Arc::new(list_chain(&archive, &inner, secret, c)?);
            let a = if let Some(name) = encoding {
                a.zip_names(&name.to_ascii_lowercase(), c)?
            } else {
                a
            };
            let copy = store.checkout(&a, &entry, secret, c)?;
            checked(&copy)
        }
        Check { id } => checked(&store.load(&id)?),
        Apply { id, sha256 } => checked(&expected(&id, &sha256)?.apply(c)?),
        Save { id, output } => Ok(written(store.load(&id)?.snapshot(c)?.export(&output, c)?)),
        Discard { id, sha256 } => {
            expected(&id, &sha256)?.discard(c)?;
            Ok(extra(json!({"discarded":id})))
        }
    }
}

impl Document<'_> {
    fn write_json(&self, w: &mut impl Write) -> io::Result<()> {
        serde_json::to_writer(&mut *w, self).map_err(io::Error::other)?;
        w.write_all(b"\n")
    }
    fn write_human(&self, w: &mut impl Write) -> io::Result<()> {
        let lang = Language::cli();
        if let Some(e) = &self.error {
            writeln!(w, "{}", safe_text(&lang.diagnostic(e)))?;
        }
        match &self.data {
            #[cfg(feature = "gui")]
            Some(Payload::Integration(info)) => {
                writeln!(w, "{}", info.description(lang))?;
                if let Some(exe) = &info.exe {
                    writeln!(w, "{}", safe_text(&exe.to_string_lossy()))?;
                }
                writeln!(
                    w,
                    "{}  {}",
                    lang.text("integration.extensions"),
                    info.selection
                        .extensions
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                )?;
                writeln!(
                    w,
                    "{}  {}",
                    lang.text("integration.menus"),
                    info.selection
                        .actions
                        .iter()
                        .map(|action| lang.text(action.label()))
                        .collect::<Vec<_>>()
                        .join(", ")
                )?;
                writeln!(
                    w,
                    "{}",
                    lang.format(
                        "integration.summary",
                        &[
                            ("changed", &info.changed.to_string()),
                            ("missing", &info.missing.len().to_string()),
                            ("foreign", &info.foreign.len().to_string())
                        ]
                    )
                )?;
                for id in info.missing.iter().chain(&info.foreign) {
                    writeln!(w, "  {}", safe_text(id))?;
                }
            }
            Some(Payload::View(v)) => v.print(w, lang)?,
            Some(Payload::Extra(v)) => writeln!(w, "{v:#}")?,
            Some(Payload::Help { text }) => writeln!(w, "{text}")?,
            Some(Payload::Update {
                path,
                required,
                targets,
            }) => {
                writeln!(w, "{}", safe_text(path))?;
                writeln!(
                    w,
                    "{}",
                    lang.format("update.required", &[("size", &size(*required))])
                )?;
                for target in targets {
                    let id = if target.replace_index.is_some() {
                        "form.replace"
                    } else {
                        "cmd.Add"
                    };
                    writeln!(w, "{}  {}", lang.text(id), safe_text(&target.path))?;
                }
            }
            Some(Payload::List(a)) => {
                writeln!(
                    w,
                    "{}  ·  {}  ·  {}",
                    a.format.name(),
                    safe_text(&a.logical_name()),
                    lang.count("entries", a.entries.len())
                )?;
                if a.warnings != 0 {
                    writeln!(w, "{} 0x{:X}", lang.text("cli.header"), a.warnings)?;
                }
                for e in &a.entries {
                    let bytes = if e.dir() {
                        "<DIR>".into()
                    } else {
                        e.size.map(size).unwrap_or_else(|| "–".into())
                    };
                    writeln!(w, "{:>12}  {}", bytes, safe_text(&e.path))?;
                }
            }
            Some(Payload::Test {
                path,
                entries,
                warnings,
                ..
            }) => {
                writeln!(
                    w,
                    "{}  ·  {}  ·  {}",
                    if *warnings == 0 {
                        lang.text("cli.success").to_owned()
                    } else {
                        format!("{} 0x{warnings:X}", lang.text("cli.warnings"))
                    },
                    safe_text(&path.to_string_lossy()),
                    lang.count("tested", *entries)
                )?;
            }
            Some(Payload::Write(r)) => {
                writeln!(
                    w,
                    "{}",
                    lang.format(
                        "cli.summary",
                        &[
                            ("done", &r.completed.len().to_string()),
                            ("skipped", &r.skipped.len().to_string()),
                            ("renamed", &r.renamed.len().to_string()),
                            ("failed", &r.failed.len().to_string())
                        ]
                    )
                )?;
                if r.warnings != 0 {
                    writeln!(w, "{} 0x{:X}", lang.text("cli.header"), r.warnings)?;
                }
                if let Some(comp) = &r.compression {
                    writeln!(w, "{}", safe_text(&comp.describe_in(lang)))?;
                }
                if let Some(items) = &r.salvage {
                    writeln!(w, "{}", lang.text("salvage.partial"))?;
                    for item in items {
                        writeln!(
                            w,
                            "{}",
                            lang.format(
                                "salvage.row",
                                &[
                                    ("path", &safe_text(&item.path)),
                                    ("reason", lang.text(item.reason))
                                ]
                            )
                        )?;
                    }
                    return Ok(());
                }
                for name in &r.created_parents {
                    writeln!(w, "{}  {}", lang.text("cli.parents"), safe_text(name))?;
                }
                for name in &r.completed {
                    writeln!(w, "{}", safe_text(name))?;
                }
                for name in &r.skipped {
                    writeln!(w, "{}  {}", lang.text("form.skip"), safe_text(name))?;
                }
                for (from, to) in &r.renamed {
                    writeln!(
                        w,
                        "{}  {} → {}",
                        lang.text("cli.renamed"),
                        safe_text(from),
                        safe_text(to)
                    )?;
                }
                for name in &r.failed {
                    writeln!(w, "{}  {}", lang.text("phase.error"), safe_text(name))?;
                }
            }
            None => (),
        }
        Ok(())
    }
    fn send(&self, out: impl Write, structured: bool) -> io::Result<()> {
        let mut w = io::BufWriter::with_capacity(65536, out);
        if structured {
            self.write_json(&mut w)?;
        } else {
            self.write_human(&mut w)?;
        }
        w.flush()
    }
}
pub fn print_help(command: &str, text: String) -> ExitCode {
    output(
        command,
        true,
        Ok(Response {
            data: Payload::Help { text },
            partial: false,
        }),
    )
}
pub fn execute(cmd: Command) -> Result<Response> {
    let c = Control::default();
    let cancel = c.clone();
    ctrlc::set_handler(move || cancel.cancel())
        .map_err(|_| Error::msg(Code::Internal, "usage.cancel"))?;
    // Register after ctrlc. Ctrl+C falls through to its handler, while the
    // host-close callback waits for owned staging files to be released.
    #[cfg(any(windows, unix))]
    let _close = {
        c.set_cancel_flag(&crate::close::LOST);
        crate::close::Guard::install()?
    };
    let result = perform(cmd, &c);
    c.finish(match &result {
        Ok(v) if v.partial => Phase::Partial,
        Ok(_) => Phase::Completed,
        Err(e) if e.code == Code::Cancelled => Phase::Cancelled,
        Err(e) if e.exit_code() == 4 => Phase::Partial,
        Err(_) => Phase::Failed,
    });
    result
}
fn perform(cmd: Command, c: &Control) -> Result<Response> {
    #[cfg(any(windows, target_os = "linux"))]
    let _activity = matches!(
        &cmd,
        Command::Repair { .. }
            | Command::Batch(_)
            | Command::Edit { .. }
            | Command::Test(_)
            | Command::Extract { .. }
            | Command::Update { .. }
            | Command::Create { .. }
            | Command::View(_)
    )
    .then(|| queue::foreground(c))
    .transpose()?;
    match cmd {
        #[cfg(feature = "gui")]
        Command::Integration {
            operation,
            extensions,
            menus,
            ..
        } => {
            use integration::{Choices, Operation};
            let op = match operation.as_str() {
                "status" => Operation::Status,
                "install" => Operation::Install,
                "repair" => Operation::Repair,
                "uninstall" => Operation::Uninstall,
                _ => return Err(Error::option("integration.selection")),
            };
            let choices = Choices::parse(extensions.as_deref(), menus.as_deref())?;
            let info = integration::manage(op, choices, c)?;
            Ok(Response {
                partial: op != Operation::Status && info.partial(),
                data: Payload::Integration(Box::new(info)),
            })
        }
        #[cfg(feature = "tui")]
        Command::Tui { .. } => unreachable!(),
        #[cfg(any(windows, target_os = "linux"))]
        Command::Engines { matrix, .. } => {
            let rar = rar::probe_with(c, false);
            let mut data = serde_json::json!({"rar":rar,"seven_zip":seven_probe()});
            if matrix {
                data["formats"] = compression_matrix(&rar);
            }
            Ok(extra(data))
        }
        #[cfg(any(windows, target_os = "linux"))]
        Command::Jobs(args) => manage(args, c),
        Command::Batch(args) => batch_command(args, c),
        #[cfg(any(windows, target_os = "linux"))]
        Command::Repair {
            archive,
            output,
            group,
            plan,
            salvage: rescue,
            password_stdin,
            ..
        } => {
            if plan {
                let info = rar::recovery_plan(&archive, c)?
                    .ok_or_else(|| Error::msg(Code::Unsupported, "recovery.no_material"))?;
                return Ok(extra(serde_json::json!(info)));
            }
            let output = output.ok_or_else(|| Error::option("repair.destination"))?;
            if rescue {
                let pass = password(password_stdin)?;
                return Ok(written(salvage(
                    &archive,
                    &output,
                    pass.as_ref().map(|s| s.as_str()),
                    c,
                )?));
            }
            Ok(written(rar::repair_with(
                &archive, &output, group, None, c,
            )?))
        }
        Command::Edit { action, .. } => edit_task(action, c),
        Command::View(options) => options.run(c),
        Command::List(s) => {
            #[cfg(any(windows, target_os = "linux"))]
            if s.common.background {
                return Err(Error::option("usage.foreground"));
            }
            let (a, _) = read(&s, c)?;
            Ok(Response {
                partial: a.warnings != 0,
                data: Payload::List(a),
            })
        }
        Command::Test(s) => {
            #[cfg(any(windows, target_os = "linux"))]
            if s.common.background {
                return accept(vec![queue::Plan::read(s.archive, None)?], &s.common);
            }
            let (a, pass) = read(&s, c)?;
            test(&a, pass.as_ref().map(|s| s.as_str()), c)?;
            Ok(Response {
                partial: a.warnings != 0,
                data: Payload::Test {
                    format: a.format,
                    entries: a.entries.len(),
                    warnings: a.warnings,
                    verified: true,
                    volumes: a.parts.len(),
                    path: PathBuf::from(a.logical_name()),
                },
            })
        }
        Command::Extract {
            source,
            dest,
            base,
            entries,
            on_conflict,
            duplicates,
            skip_links,
            plan,
            smart,
            target,
        } => {
            let policy = match duplicates.as_deref() {
                Some("rename") => Some(MemberPolicy::KeepBoth),
                Some("skip") => Some(MemberPolicy::SkipDuplicates),
                _ if skip_links => Some(MemberPolicy::SkipLinks),
                _ => None,
            };
            #[cfg(any(windows, target_os = "linux"))]
            if (policy.is_some() || plan) && source.common.background {
                return Err(Error::option("extract.policy_scope"));
            }
            if (policy.is_some() || (plan && !smart)) && (!base.is_empty() || !entries.is_empty()) {
                return Err(Error::option("extract.policy_scope"));
            }
            let conflict = match on_conflict.as_str() {
                #[cfg(any(windows, target_os = "linux"))]
                "ask" if source.common.background => Conflict::Ask,
                "ask" => return Err(Error::option("usage.wait")),
                "rename" => Conflict::Rename,
                "skip" => Conflict::Skip,
                "overwrite" => Conflict::Overwrite,
                "newer" => Conflict::Newer,
                _ => Conflict::Fail,
            };

            let req = ExtractRequest {
                selection: Selection { base, entries },
                dest,
                conflict,
            };
            #[cfg(any(windows, target_os = "linux"))]
            if source.common.background && !smart {
                return accept(
                    vec![queue::Plan::read(source.archive, Some(&req))?],
                    &source.common,
                );
            }
            let (a, pass) = read(&source, c)?;
            if smart {
                let mut layout = SmartPlan::new(&a, &req, policy, &[], c)?;
                if let Some(path) = target {
                    layout.set_target(path, c)?;
                }
                #[cfg(any(windows, target_os = "linux"))]
                if source.common.background {
                    let queued = queue::Plan::from_archive(&a, &req, Some(&layout), c)?;
                    return Ok(extra(queue::submit(
                        vec![queued],
                        source.common.request_id,
                        pass.as_deref().map(String::as_str),
                    )?));
                }
                if plan {
                    return Ok(extra(serde_json::json!({
                        "target":layout.target(),"mappings":layout.mappings(),
                        "temp_required":layout.temp_required(),"temp_available":layout.temp_available(),
                        "collisions":layout.collisions(),"skipped":layout.skipped()
                    })));
                }
                return Ok(written(layout.execute(
                    &a,
                    &req,
                    policy,
                    pass.as_deref().map(String::as_str),
                    c,
                )?));
            }
            if plan {
                let policy = policy.ok_or_else(|| Error::option("extract.policy_scope"))?;
                return Ok(extra(serde_json::json!(policy.plan(&a, c)?)));
            }
            Ok(written(extract_with_policy(
                &a,
                &req,
                policy,
                pass.as_ref().map(|s| s.as_str()),
                c,
            )?))
        }
        Command::Update {
            archive,
            sources,
            inner,
            at,
            replace,
            plan,
            mode,
            include,
            exclude,
            confirm_sync,
            ..
        } => {
            let a = list_chain(&archive, &inner, None, c)?;
            let extended = mode.is_some() || !include.is_empty() || !exclude.is_empty();
            let mode = match mode.as_deref() {
                Some("replace") => UpdateMode::Replace,
                Some("update") => UpdateMode::Update,
                Some("sync") => UpdateMode::Sync,
                _ => UpdateMode::Add,
            };
            let update = if extended {
                UpdatePlan::append_mode(
                    &a,
                    mode,
                    &at,
                    &sources,
                    &NameFilter::new(&include, &exclude)?,
                    c,
                )?
            } else {
                UpdatePlan::append(&a, &at, &sources, c)?
            };
            if extended {
                let preview = update.preview();
                if plan {
                    return Ok(extra(serde_json::json!({
                        "path":a.logical_name(),"required":update.required(),"targets":preview.changes,
                        "mode":mode,"deletions":preview.deletions,
                        "confirm_sync":(!preview.deletions.is_empty()).then(||update.confirmation_id())
                    })));
                }
                let confirmation = if !preview.deletions.is_empty() {
                    if confirm_sync.as_deref() != Some(&update.confirmation_id()) {
                        return Err(Error::msg(Code::Conflict, "update.confirm_sync"));
                    }
                    confirm_sync.as_deref()
                } else {
                    if confirm_sync.is_some() {
                        return Err(Error::msg(Code::Changed, "update.confirm_sync"));
                    }
                    None
                };
                return Ok(written(update.commit_confirmed(
                    &a,
                    replace,
                    confirmation,
                    c,
                )?));
            }
            if plan {
                return Ok(Response {
                    partial: false,
                    data: Payload::Update {
                        path: a.logical_name(),
                        required: update.required(),
                        targets: update.targets().to_vec(),
                    },
                });
            }
            Ok(written(update.commit(&a, replace, c)?))
        }
        Command::Create {
            output,
            sources,
            format,
            level,
            dict_size,
            volume_size,
            encrypt_names,
            recovery_percent,
            solid,
            cache_dir,
            flags,
            common,
        } => {
            let mut opts = CreateOptions {
                format: format
                    .as_deref()
                    .and_then(Format::from_name)
                    .or_else(|| flags.sfx.then_some(Format::Rar))
                    .or_else(|| Format::for_path(&output))
                    .unwrap_or_default(),
                level: match level.as_str() {
                    "store" => Level::Store,
                    "fastest" => Level::Fastest,
                    "fast" => Level::Fast,
                    "good" => Level::Good,
                    "max" => Level::Max,
                    _ => Level::Normal,
                },
                dictionary: dict_size.as_deref().map(parse_size).transpose()?,
                volume: volume_size.as_deref().map(parse_size).transpose()?,
                password: password(common.password_stdin)?,
                encrypt_names,
                recovery_percent,
                solid,
                cache_dir,
                ..Default::default()
            };
            flags.configure(&mut opts)?;
            opts.validate(&output)?;
            NameFilter::new(&opts.include, &opts.exclude)?;
            if let Some(path) = &flags.export_preset {
                if opts.sfx {
                    return Err(Error::option("form.sfx_preset"));
                }
                let name = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| Error::option("settings.preset_name"))?;
                Preset::from_options(name.to_owned(), &opts).export(path)?;
                return Ok(extra(serde_json::json!({"preset":path})));
            }
            if flags.delete_sources {
                let prepared = CreationWithRemoval::plan(&output, &sources, &opts, c)?;
                let id = prepared.confirmation_id()?;
                if flags.plan {
                    return Ok(extra(
                        serde_json::json!({"output":prepared.output(),"delete_sources":prepared.items(),"confirm_delete":id}),
                    ));
                }
                if flags.confirm_delete.as_deref() != Some(&id) {
                    return Err(Error::msg(Code::Conflict, "create.confirm_remove"));
                }
                return Ok(written(prepared.commit(true, None, c, |c| c.check())?));
            }
            #[cfg(any(windows, target_os = "linux"))]
            if common.background {
                return Ok(extra(queue::submit(
                    vec![queue::Plan::create(output, sources, &opts)?],
                    common.request_id,
                    opts.password.as_ref().map(|p| p.as_str()),
                )?));
            }
            Ok(written(create(&output, &sources, &opts, c)?))
        }
    }
}
#[path = "batch.rs"]
mod batch;
use batch::*;
#[cfg(any(windows, target_os = "linux"))]
#[path = "jobs.rs"]
mod jobs;
#[cfg(any(windows, target_os = "linux"))]
use jobs::*;

/// Format parser errors only for the human stream. Do not feed user-supplied
/// arguments to the static help translator or repeat rejected values.
pub fn usage_error(command: &str, err: &clap::Error) -> ExitCode {
    use clap::error::{ContextKind, ErrorKind};
    let lang = Language::cli();
    let argument = |kind| err.get(kind).map(|value| safe_text(&value.to_string()));
    let current = argument(ContextKind::InvalidArg);
    let prior = argument(ContextKind::PriorArg);
    let reason = match err.kind() {
        ErrorKind::UnknownArgument => "usage.unknown_option",
        ErrorKind::MissingRequiredArgument => "usage.required",
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => "usage.value",
        ErrorKind::ArgumentConflict if current.is_some() && current == prior => "usage.repeated",
        ErrorKind::ArgumentConflict => "usage.conflict",
        ErrorKind::TooFewValues | ErrorKind::WrongNumberOfValues | ErrorKind::TooManyValues => {
            "usage.count"
        }
        _ => "code.Usage",
    };
    let mut parts = vec![lang.text(reason).to_owned()];
    parts.extend(current);
    parts.extend(prior);
    parts.dedup();
    if let Some(options) = argument(ContextKind::ValidValue).filter(|v| !v.is_empty()) {
        parts.push(lang.format("usage.valid", &[("options", &options)]));
    }
    let help = if command == "help" {
        "taba --help".to_owned()
    } else {
        format!("taba {command} --help")
    };
    parts.push(lang.format("usage.see", &[("help", &help)]));
    if writeln!(io::stderr().lock(), "{}", parts.join(" · ")).is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::from(2)
}

pub fn output(command: &str, structured: bool, out: Result<Response>) -> ExitCode {
    let (exit, status, data, error) = match out {
        Ok(Response {
            data: Payload::Extra(v),
            ..
        }) if v.get("exit_code").is_some() => {
            let exit = v["exit_code"].as_i64().unwrap_or(1) as i32;
            (
                exit,
                match exit {
                    0 => "ok",
                    4 => "partial",
                    130 => "cancelled",
                    _ => "error",
                },
                Some(Payload::Extra(v)),
                None,
            )
        }
        Ok(v) if v.partial => (4, "partial", Some(v.data), None),
        Ok(v) => (0, "ok", Some(v.data), None),
        Err(mut e) => {
            let exit = e.exit_code();
            let status = match exit {
                130 => "cancelled",
                4 => "partial",
                _ => "error",
            };
            let partial = e.partial.take().map(|r| Payload::Write(*r));
            (exit, status, partial, Some(e))
        }
    };
    let doc = Document {
        schema_version: 1,
        command,
        status,
        data,
        error,
    };
    let write = if structured || doc.error.is_none() {
        doc.send(io::stdout().lock(), structured)
    } else {
        doc.send(io::stderr().lock(), false)
    };
    ExitCode::from(if write.is_err() { 1 } else { exit as u8 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdin_one_line_only_keeps_spaces_no_secret_in_diagnostics() {
        let first = Zeroizing::new(format!("  中文 {:?}  ", std::time::Instant::now()));
        for ending in ["", "\r", "\n", "\r\n", "\nignored"] {
            let line = Zeroizing::new(format!("{}{ending}", first.as_str()));
            let secret = password_line(line.as_bytes()).expect("有效的 UTF-8 行");
            assert!(secret.as_str() == first.as_str());
        }
        for bad in [&b""[..], b"\n", b"\r\n", b"\xFF", b"\0", b"\rinside"] {
            assert!(matches!(
                password_line(bad),
                Err(Error {
                    code: Code::InvalidOption,
                    ..
                })
            ));
        }
        let invalid = Zeroizing::new(first.repeat(100));
        let Err(error) = password_line(invalid.as_bytes()) else {
            panic!("未拒绝超长输入")
        };
        assert!(!error.to_string().contains(first.as_str()));
    }

    #[test]
    fn clap_defaults_literal_entries_and_noninteractive_contract() {
        use clap::CommandFactory;
        App::command().debug_assert();
        let cmd = App::try_parse_from([
            "taba",
            "extract",
            "中文 名.zip",
            "--dest",
            "目标",
            "--entry",
            "@文件",
            "--entry=-a",
        ])
        .unwrap()
        .command;
        let Command::Extract {
            base,
            entries,
            on_conflict,
            source,
            ..
        } = cmd
        else {
            panic!()
        };
        assert!(base.is_empty() && !source.common.password_stdin && !source.common.json);
        assert_eq!(entries, ["@文件", "-a"]);
        assert_eq!(on_conflict, "fail");
        let cmd = App::try_parse_from(["taba", "create", "输出.7z", "文件"])
            .unwrap()
            .command;
        let Command::Create {
            level,
            common,
            encrypt_names,
            dict_size: None,
            ..
        } = cmd
        else {
            panic!()
        };
        assert!(level == "normal" && !common.password_stdin && !encrypt_names);
        assert!(App::try_parse_from(["taba", "test", "a.zip", "--password"]).is_err());
        assert!(App::try_parse_from(["taba", "delete", "a.zip"]).is_err());
        assert_eq!(
            App::try_parse_from(["taba", "tui", "."]).is_ok(),
            cfg!(feature = "tui")
        );
    }

    #[test]
    fn error_exit_contract_and_report() {
        for (code, exit) in [
            (Code::Internal, 1),
            (Code::InvalidOption, 2),
            (Code::Usage, 2),
            (Code::Conflict, 3),
            (Code::Changed, 3),
            (Code::Cancelled, 130),
        ] {
            let mut e = Error::msg(code, "cmd.Test");
            assert_eq!(e.exit_code(), exit);
            e.partial = Some(Box::new(Report {
                completed: vec!["完成".into()],
                ..Report::default()
            }));
            assert_eq!(e.exit_code(), if exit == 130 { 130 } else { 4 });
        }
        let clean = written(Report::default());
        let skipped = written(Report {
            skipped: vec!["已存在".into()],
            ..Report::default()
        });
        assert!(
            !clean.partial
                && skipped.partial
                && serde_json::to_value(skipped.data).unwrap()["skipped"][0] == "已存在"
        );
    }
}
