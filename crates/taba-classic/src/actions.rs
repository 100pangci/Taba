use crate::interaction::{POLICIES, conflict_choice};
use crate::*;
use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[cfg(any(windows, target_os = "linux"))]
pub(super) const FORMATS: [Format; 7] = [
    Format::Zip,
    Format::Seven,
    Format::Rar,
    Format::Tar,
    Format::Gzip,
    Format::Bzip2,
    Format::Xz,
];
#[cfg(not(any(windows, target_os = "linux")))]
pub(super) const FORMATS: [Format; 2] = [Format::Zip, Format::Seven];
pub(super) fn levels(format: Format) -> &'static [Level] {
    if format == Format::Tar {
        &[Level::Store]
    } else if format.tar_stream() {
        &[Level::Fast, Level::Normal, Level::Max]
    } else if format == Format::Rar {
        &[
            Level::Store,
            Level::Fastest,
            Level::Fast,
            Level::Normal,
            Level::Good,
            Level::Max,
        ]
    } else {
        &[Level::Store, Level::Fast, Level::Normal, Level::Max]
    }
}
const DICT: [&str; 17] = [
    "hint.auto",
    "64 KiB",
    "1 MiB",
    "4 MiB",
    "8 MiB",
    "16 MiB",
    "32 MiB",
    "64 MiB",
    "128 MiB",
    "4 KiB",
    "8 KiB",
    "16 KiB",
    "32 KiB",
    "128 KiB",
    "256 KiB",
    "512 KiB",
    "2 MiB",
];
const SPLITS: [&str; 5] = [
    "compact.pack.off",
    "10 MiB",
    "100 MiB",
    "700 MiB",
    "form.custom",
];
const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "B"];
pub(super) fn writer_name(format: Format) -> &'static str {
    match format {
        Format::Gzip => "TAR.GZ",
        Format::Bzip2 => "TAR.BZ2",
        Format::Xz => "TAR.XZ",
        Format::Zstd => "TAR.ZST",
        _ => format.name(),
    }
}
fn algorithm_field(format: Format, level: Level, algorithm: Algorithm) -> Field {
    let methods = format.algorithms(level);
    Field::choice(
        "algorithm",
        "form.algorithm",
        methods.iter().map(|m| {
            if *m == Algorithm::Auto {
                "hint.auto"
            } else {
                m.name()
            }
        }),
        methods.iter().position(|m| *m == algorithm).unwrap_or(0),
    )
}
fn format_field(v: Format) -> Field {
    Field::choice(
        "format",
        "form.format",
        FORMATS.map(writer_name),
        FORMATS.iter().position(|&f| f == v).unwrap_or(0),
    )
}
pub(super) fn method_label(format: Format, level: Level) -> &'static str {
    match format {
        Format::Tar => "Copy",
        Format::Gzip => "Deflate",
        Format::Bzip2 => "BZip2",
        Format::Xz => "LZMA2",
        Format::Zstd => "Zstandard",
        Format::Rar => {
            if level == Level::Store {
                "Copy"
            } else {
                "RAR"
            }
        }
        _ => level.method(format),
    }
}
fn selected_method(fields: &[Field], format: Format, level: Level) -> &'static str {
    let selected = fields
        .iter()
        .find(|f| f.id == "algorithm")
        .map_or(0, Field::index);
    match format.algorithms(level).get(selected) {
        None | Some(Algorithm::Auto) => method_label(format, level),
        Some(method) => method.name(),
    }
}

fn advanced_summary(fields: &[Field], format: Format, level: Level) -> Message {
    let method = selected_method(fields, format, level);
    let can_select = format.capabilities(level).dictionary && !matches!(method, "PPMd" | "BZip2");
    Message::new(
        "display.advanced",
        [
            ("format", Argument::Raw(writer_name(format).into())),
            ("method", Argument::Raw(method.into())),
            (
                "dictionary",
                Argument::Text(if can_select {
                    "form.advanced_dictionary"
                } else {
                    "form.dictionary_fixed"
                }),
            ),
        ],
    )
}

fn sfx_disabled(probe: Option<&serde_json::Value>) -> Option<&'static str> {
    let probe = probe?;
    if probe["sfx"] == true {
        return None;
    }
    Some(match probe["sfx_reason"].as_str() {
        Some("rar.sfx_trial") => "rar.sfx_trial",
        Some("rar.sfx_license") => "rar.sfx_license",
        Some("rar.sfx_switch") => "rar.sfx_switch",
        Some("rar.sfx_module") => "rar.sfx_module",
        Some("rar.sfx_probe") => "rar.sfx_probe",
        _ => "model.sfx",
    })
}

fn level_field(format: Format, v: Level) -> Field {
    let levels = levels(format);
    let index = levels
        .iter()
        .position(|&l| l == v)
        .unwrap_or_else(|| levels.iter().position(|&l| l == Level::Normal).unwrap_or(0));
    Field::choice(
        "level",
        "form.level",
        levels.iter().map(|l| l.label_id()),
        index,
    )
}
fn set_level(d: &mut Dialog, format: Format, v: Level) {
    if let Some(field) = d.fields.iter_mut().find(|f| f.id == "level") {
        *field = level_field(format, v)
    }
}
fn preset_name(text: &str) -> Result<String> {
    let name = text.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(Error::option("settings.preset_name"));
    }
    Ok(name.to_owned())
}
impl Preferences {
    pub(super) fn valid_presets(&self) -> bool {
        self.presets.len() <= 32
            && self.presets.iter().enumerate().all(|(index, preset)| {
                preset_name(&preset.name).is_ok_and(|name| name == preset.name)
                    && !self.presets[..index].iter().any(|p| p.name == preset.name)
            })
            && self
                .default_preset
                .as_ref()
                .is_none_or(|name| self.presets.iter().any(|p| &p.name == name))
    }

    fn preferred(&self) -> Option<(usize, &Preset)> {
        self.presets
            .iter()
            .enumerate()
            .find(|(_, p)| Some(&p.name) == self.default_preset.as_ref())
    }

    pub(super) fn add_preset(&mut self, preset: Preset) -> Result<()> {
        if self.presets.iter().any(|p| p.name == preset.name) {
            return Err(Error::option("settings.preset_exists"));
        }
        if self.presets.len() >= 32 {
            return Err(Error::option("settings.preset_count"));
        }
        self.presets.push(preset);
        Ok(())
    }
    pub(super) fn manage_preset(&mut self, index: usize, rename: Option<&str>) -> Result<()> {
        let Some(n) = index.checked_sub(1).filter(|&n| n < self.presets.len()) else {
            return Err(Error::option("settings.preset_required"));
        };
        let preferred = self.default_preset.as_ref() == Some(&self.presets[n].name);
        if let Some(name) = rename {
            let name = preset_name(name)?;
            if self
                .presets
                .iter()
                .enumerate()
                .any(|(i, p)| i != n && p.name == name)
            {
                return Err(Error::option("settings.preset_exists"));
            }
            if preferred {
                self.default_preset = Some(name.clone());
            }
            self.presets[n].name = name;
        } else {
            if preferred {
                self.default_preset = None;
            }
            self.presets.remove(n);
        }
        Ok(())
    }
}
pub(super) fn preset_field(p: &Preferences) -> Field {
    let mut items = vec!["form.custom".to_owned()];
    items.extend(p.presets.iter().map(|v| v.name.clone()));
    Field::choice("preset", "form.preset", items, 0)
}
fn advanced() -> Vec<Field> {
    vec![
        Field::choice("dict", "form.dict", DICT, 0),
        Field::choice("split", "form.split", SPLITS, 0),
        Field::text("volume", "form.volume", ""),
        Field::choice("unit", "form.unit", UNITS, 1),
        Field::password("pass", "form.setpass"),
        Field::password("again", "form.again"),
        Field::check("show", "form.seconds", false),
        Field::check("headers", "form.headers", false),
        Field::check("solid", "form.solid", false),
        Field::text("recovery", "form.recovery", ""),
        Field::text("cache", "form.cache", ""),
        Field::link("cache_browse", Button::Browse),
        Field::check("encrypted", "form.password_required", false),
        algorithm_field(Format::Zip, Level::Normal, Algorithm::Auto),
        Field::text("threads", "form.threads", ""),
        Field::text("rev", "form.rev", ""),
        Field::text("include", "form.include", ""),
        Field::text("exclude", "form.exclude", ""),
        Field::check("test_after", "form.test_after", false),
        Field::check("sfx", "form.sfx", false),
    ]
}
pub(super) fn advanced_from_prefs(p: &Preferences) -> Vec<Field> {
    let mut f = advanced();
    apply_options(
        &mut f,
        &Preset {
            format: p.format,
            level: p.level,
            dictionary: p.dictionary,
            volume: p.volume,
            encrypt_names: p.encrypt_names,
            solid: p.solid,
            recovery_percent: p.recovery_percent,
            cache_dir: p.cache_dir.clone(),
            ..Preset::default()
        },
    );
    f
}

fn set_choice(fields: &mut [Field], id: &str, index: usize) {
    if let Some(Field {
        value: Value::Option(_, n),
        ..
    }) = fields.iter_mut().find(|f| f.id == id)
    {
        *n = index;
    }
}
fn set_text(fields: &mut [Field], id: &str, value: impl Into<String>) {
    if let Some(Field {
        value: Value::Edit(e),
        ..
    }) = fields.iter_mut().find(|f| f.id == id)
    {
        e.set(value);
    }
}
fn set_check(fields: &mut [Field], id: &str, value: bool) {
    if let Some(Field {
        value: Value::Check(v),
        ..
    }) = fields.iter_mut().find(|f| f.id == id)
    {
        *v = value;
    }
}
pub(super) fn apply_preset(d: &mut Dialog, preset: &Preset) {
    set_choice(
        &mut d.fields,
        "format",
        FORMATS
            .iter()
            .position(|&f| f == preset.format)
            .unwrap_or(0),
    );
    set_level(d, preset.format, preset.level);
    set_check(&mut d.fields, "background", preset.background);
    if let Some(path) = &preset.directory {
        d.set("path", path.display().to_string())
    }
    // 口令不会随预设切换。如果预设要求加密，必须重新输入。
    d.writer_drafts.clear();
    d.active_writer = Some(format_and_level(d));
    d.advanced = advanced();
    apply_options(&mut d.advanced, preset);
}
fn apply_options(f: &mut [Field], preset: &Preset) {
    if !f.is_empty() {
        if let Some(method) = f.iter_mut().find(|field| field.id == "algorithm") {
            *method = algorithm_field(preset.format, preset.level, preset.algorithm);
        }
        set_text(
            f,
            "threads",
            preset.threads.map(|n| n.to_string()).unwrap_or_default(),
        );
        set_text(
            f,
            "rev",
            preset
                .recovery_volumes
                .map(|n| n.to_string())
                .unwrap_or_default(),
        );
        set_text(f, "include", preset.include.join("; "));
        set_text(f, "exclude", preset.exclude.join("; "));
        set_check(f, "test_after", preset.test_after);
        set_check(f, "solid", preset.solid);
        if let Some(v) = preset.dictionary {
            let idx = DICT
                .iter()
                .skip(1)
                .position(|x| parse_size(x).ok() == Some(v))
                .map(|i| i + 1)
                .unwrap_or(0);
            set_choice(f, "dict", idx);
        } else {
            set_choice(f, "dict", 0);
        }
        if let Some(v) = preset.volume {
            let mut matched = false;
            for (i, label) in SPLITS.iter().enumerate().skip(1).take(3) {
                if parse_size(label).ok() == Some(v) {
                    set_choice(f, "split", i);
                    matched = true;
                    break;
                }
            }
            if !matched {
                set_choice(f, "split", 4);
                let (num, unit) = if v % (1 << 30) == 0 {
                    ((v / (1 << 30)).to_string(), 2)
                } else if v % (1 << 20) == 0 {
                    ((v / (1 << 20)).to_string(), 1)
                } else if v % 1024 == 0 {
                    ((v / 1024).to_string(), 0)
                } else {
                    (v.to_string(), 3)
                };
                set_text(f, "volume", num);
                set_choice(f, "unit", unit);
            }
        } else {
            set_choice(f, "split", 0);
            set_text(f, "volume", "");
        }
        set_check(f, "headers", preset.encrypt_names);
        set_check(f, "encrypted", preset.encrypted || preset.encrypt_names);
        set_text(
            f,
            "recovery",
            preset
                .recovery_percent
                .map(|v| v.to_string())
                .unwrap_or_default(),
        );
        set_text(
            f,
            "cache",
            preset
                .cache_dir
                .as_ref()
                .map(|v| v.display().to_string())
                .unwrap_or_default(),
        );
    }
}
pub(super) fn advanced_options(
    fields: &[Field],
    format: Format,
    level: Level,
    base: &Path,
) -> Result<CreateOptions> {
    let index = |id| {
        fields
            .iter()
            .find(|f| f.id == id)
            .map(Field::index)
            .unwrap_or_default()
    };
    let get = |id| {
        fields
            .iter()
            .find_map(|f| {
                if f.id == id
                    && let Value::Edit(v) = &f.value
                {
                    Some(v.text.as_str())
                } else {
                    None
                }
            })
            .unwrap_or("")
    };
    let pass = get("pass");
    if pass != get("again") {
        return Err(Error::option("form.password_mismatch"));
    }
    if pass.is_empty() && index("encrypted") == 1 {
        return Err(Error::option("form.password_preset"));
    }
    // A format change can leave non-default fields from a previous writer.
    // Keep them editable and reject the combination instead of losing options.
    if format != Format::Rar
        && ["recovery", "rev", "cache"]
            .iter()
            .any(|id| !get(id).trim().is_empty())
    {
        return Err(Error::option("model.rar_settings"));
    }
    let volume = match index("split") {
        0 => None,
        4 => Some(parse_size(&format!(
            "{}{}",
            get("volume"),
            UNITS[index("unit")]
        ))?),
        i => Some(parse_size(SPLITS[i])?),
    };
    let dictionary = if index("dict") != 0 {
        Some(parse_size(DICT[index("dict")])?)
    } else {
        None
    };
    let recovery_text = get("recovery").trim();
    let (recovery_percent, cache_dir) = if format == Format::Rar {
        let recovery = if recovery_text.is_empty() {
            None
        } else {
            let n: u8 = recovery_text
                .parse()
                .map_err(|_| Error::option("settings.number"))?;
            if !(1..=100).contains(&n) {
                return Err(Error::option("settings.number"));
            }
            Some(n)
        };
        let cache_text = get("cache").trim();
        let cache = if cache_text.is_empty() {
            None
        } else {
            Some(normal(&resolve_input(base, cache_text))?)
        };
        (recovery, cache)
    } else {
        (None, None)
    };
    let include = pack_patterns(get("include"));
    let exclude = pack_patterns(get("exclude"));
    let rev = get("rev").trim();
    let threads = get("threads").trim();
    let opts = CreateOptions {
        format,
        level,
        dictionary,
        volume,
        password: (!pass.is_empty()).then(|| Secret::new(pass.into())),
        encrypt_names: index("headers") == 1,
        solid: index("solid") == 1,
        recovery_percent,
        cache_dir,
        algorithm: *format
            .algorithms(level)
            .get(index("algorithm"))
            .ok_or_else(|| Error::option("model.algorithm"))?,
        threads: if threads.is_empty() {
            None
        } else {
            Some(
                threads
                    .parse()
                    .map_err(|_| Error::option("model.threads"))?,
            )
        },
        recovery_volumes: if format != Format::Rar || rev.is_empty() {
            None
        } else {
            Some(rev.parse().map_err(|_| Error::option("model.rev"))?)
        },
        include,
        exclude,
        test_after: index("test_after") == 1,
        sfx: index("sfx") == 1,
    };
    opts.validate(Path::new("archive"))?;
    Ok(opts)
}
pub(super) fn format_and_level(d: &Dialog) -> (Format, Level) {
    let format = FORMATS
        .get(d.index("format"))
        .copied()
        .unwrap_or(Format::Zip);
    (
        format,
        levels(format)
            .get(d.index("level"))
            .copied()
            .unwrap_or_default(),
    )
}
fn exact_capacity(bytes: u64) -> String {
    for (unit, name) in [
        (1u64 << 30, "GiB"),
        (1 << 20, "MiB"),
        (1 << 10, "KiB"),
        (1, "B"),
    ] {
        if bytes.is_multiple_of(unit) {
            return format!("{} {}", bytes / unit, name);
        }
    }
    unreachable!()
}
pub(super) fn options_message(opts: &CreateOptions) -> Message {
    use Argument::*;
    let mut extra = Vec::new();
    if opts.solid {
        extra.push(Message::text("display.extra_solid"));
    }
    if let Some(n) = opts.threads {
        extra.push(Message::new(
            "display.extra_threads",
            [("value", Raw(n.to_string()))],
        ));
    }
    if let Some(n) = opts.recovery_volumes {
        extra.push(Message::new(
            "display.extra_rev",
            [("value", Raw(n.to_string()))],
        ));
    }
    if opts.format == Format::Rar {
        if let Some(value) = opts.recovery_percent {
            extra.push(Message::new(
                "display.extra_recovery",
                [("value", Raw(value.to_string()))],
            ));
        }
        if let Some(path) = &opts.cache_dir {
            extra.push(Message::new(
                "display.extra_cache",
                [("path", Raw(path.display().to_string()))],
            ));
        }
    }
    Message::new(
        "display.options",
        [
            (
                "method",
                Raw(if opts.algorithm == Algorithm::Auto {
                    method_label(opts.format, opts.level)
                } else {
                    opts.algorithm.name()
                }
                .into()),
            ),
            (
                "dict",
                opts.dictionary.map_or_else(
                    || {
                        if opts.format == Format::Seven && opts.level != Level::Store {
                            Text("hint.auto")
                        } else {
                            Raw("–".into())
                        }
                    },
                    |v| Raw(size(v)),
                ),
            ),
            (
                "split",
                opts.volume
                    .map_or(Text("compact.pack.off"), |v| Raw(exact_capacity(v))),
            ),
            (
                "encryption",
                Text(if opts.encrypt_names {
                    "hint.header"
                } else if opts.password.is_some() {
                    "hint.encrypt"
                } else {
                    "hint.none"
                }),
            ),
            ("extra", Series(extra, "")),
        ],
    )
}
impl Ui {
    pub(crate) fn extended(&mut self, cmd: Cmd, prepared: Option<(Vec<PathBuf>, bool)>) {
        let b = &self.browser;
        match cmd {
            Cmd::Add => {
                let dir = self.current_dir();
                let (sources, directories) = prepared.unwrap_or_else(|| {
                    let ids = b.current_ids(true);
                    let dir_selected = ids.len() == 1
                        && b.view
                            .pos(&ids[0])
                            .and_then(|i| b.view.at(i))
                            .is_some_and(|r| r.dir);
                    (ids.into_iter().map(|s| dir.join(s)).collect(), dir_selected)
                });
                let single_directory = sources.len() == 1 && directories;
                let preferred = self.prefs.preferred();
                let format = preferred.map_or(self.prefs.format, |(_, p)| p.format);
                let name = suggested_name(&sources, single_directory, format);
                let mut d = Dialog::named(
                    Sheet::Add { sources },
                    "form.add",
                    &[Button::Ok, Button::Close, Button::SavePreset],
                );
                d.fields = vec![
                    Field::text("name", "form.name", name),
                    Field::text("path", "form.dir", dir.display().to_string()),
                    Field::link("browse", Button::Browse),
                    format_field(self.prefs.format),
                    level_field(self.prefs.format, self.prefs.level),
                    Field::line("method", "form.method", ""),
                    Field::link("advanced", Button::Advanced),
                    preset_field(&self.prefs),
                    Field::link("set_password", Button::SetPassword),
                    #[cfg(any(windows, target_os = "linux"))]
                    Field::check("background", "form.bg", false),
                ];
                d.binding.source = b.snapshot(false);
                d.fields
                    .push(Field::check("delete_sources", "form.delete_sources", false));
                d.automatic_name = d.get("name").to_owned();
                d.active_writer = Some(format_and_level(&d));
                d.advanced = advanced_from_prefs(&self.prefs);
                d.fields.extend([
                    Field::link("import_preset", Button::ImportPreset),
                    Field::link("export_preset", Button::ExportPreset),
                ]);
                if let Some((index, preset)) = preferred {
                    // An automatic default never chooses another folder or starts a background job.
                    let mut params = preset.clone();
                    params.directory = None;
                    params.background = false;
                    params.cache_dir = None;
                    apply_preset(&mut d, &params);
                    set_choice(&mut d.fields, "preset", index + 1);
                }
                self.push(d);
                self.changed();
            }
            Cmd::Preview => self.open_viewer(),
            Cmd::Delete => {
                let Some(a) = b.archive().cloned() else {
                    return;
                };
                match b.selection(Scope::Selected) {
                    Ok(selection) => self.run(Operation::InspectDeletion(a, selection)),
                    Err(e) => self.fail(e),
                }
            }
            Cmd::Settings => {
                let base = self
                    .saves
                    .conflicting
                    .take()
                    .unwrap_or_else(|| Arc::new(self.prefs.clone()));
                let mut d = Dialog::named(
                    Sheet::Settings,
                    "settings.title",
                    &[Button::Ok, Button::Close],
                );
                d.message(Message::text("settings.note"));
                d.lines.push(Preferences::path().display().to_string());
                d.message(Message::new(
                    "display.cache",
                    [(
                        "path",
                        Argument::Raw(default_cache_dir().display().to_string()),
                    )],
                ));
                d.message(self.rar_status());
                d.rar_pending = self.rar_pending.is_some();
                let mut policy = conflict_choice(base.conflict);
                if let Value::Option(choices, selected) = &mut policy.value {
                    // Neither explicit nor conditional overwrites are safe defaults.
                    choices.truncate(4);
                    if *selected >= choices.len() {
                        *selected = 0;
                    }
                }
                d.fields = vec![
                    format_field(base.format),
                    level_field(base.format, base.level),
                    policy,
                    preset_field(base.as_ref()),
                    Field::text("preset_name", "settings.rename", ""),
                    Field::check("delete_preset", "settings.delete", false),
                    Field::choice(
                        "default_preset",
                        "preset.default",
                        std::iter::once("form.custom")
                            .chain(base.presets.iter().map(|p| p.name.as_str())),
                        base.preferred().map_or(0, |(index, _)| index + 1),
                    ),
                    Field::text(
                        "recovery",
                        "settings.recovery",
                        base.recovery_percent
                            .map(|v| v.to_string())
                            .unwrap_or_default(),
                    ),
                    Field::text(
                        "cache",
                        "settings.cache",
                        base.cache_dir
                            .as_ref()
                            .map(|v| v.display().to_string())
                            .unwrap_or_default(),
                    ),
                    Field::text(
                        "rar",
                        "settings.engine",
                        base.rar_engine
                            .as_ref()
                            .map(|v| v.display().to_string())
                            .unwrap_or_default(),
                    ),
                    Field::check("solid", "settings.solid", base.solid),
                    base.theme_field(self.terminal),
                    base.language_field(),
                    Field::check(
                        "remember_directory",
                        "settings.remember",
                        base.remember_directory,
                    ),
                    Field::check("start_tree", "settings.tree", base.start_tree),
                    Field::check("viewer_wrap", "viewer.wrap", base.viewer_wrap),
                    Field::text("external_editor", "edit.app", base.editor.clone()),
                    Field::choice(
                        "task_order",
                        "settings.tasks",
                        ["queue.sort_time", "queue.sort_status", "queue.sort_size"],
                        base.task_order as usize,
                    ),
                    Field::check("reduce_motion", "layout.motion", base.reduce_motion),
                    Field::check("show_toolbar", "layout.tools", base.show_toolbar),
                    Field::check("status_counts", "layout.counts", base.status_counts),
                    Field::check("status_size", "layout.size", base.status_size),
                    Field::check("status_position", "layout.position", base.status_position),
                    Field::text("settings_query", "settings.search", ""),
                    Field::text("settings_file", "settings.file", ""),
                    Field::choice(
                        "binding_cmd",
                        "key.command",
                        COMMANDS
                            .iter()
                            .filter(|c| c.configurable())
                            .map(|c| c.message_id()),
                        0,
                    ),
                    Field::text("binding_key", "key.input", ""),
                    Field::choice(
                        "binding_op",
                        "key.op",
                        [
                            "key.keep",
                            "key.assign",
                            "key.clear",
                            "key.restore",
                            "key.defaults",
                        ],
                        0,
                    ),
                    Field::choice(
                        "settings_action",
                        "settings.operation",
                        [
                            "action.save",
                            "settings.export",
                            "settings.import",
                            "settings.reset_appearance",
                            "settings.reset_archive",
                            "settings.reset_layout",
                            "settings.reset_all",
                            "theme.preview_file",
                            "settings.probe",
                            "cmd.Integration",
                            "settings.reset_session",
                        ],
                        0,
                    ),
                ];
                d.settings_base = Some(base);
                self.push(d)
            }
            Cmd::Layout => {
                let mut d = Dialog::named(
                    Sheet::Layout,
                    "settings.layout",
                    &[Button::Ok, Button::Close],
                );
                let names = COLUMNS.map(Column::label_id);
                d.fields = vec![
                    Field::choice(
                        "sort",
                        "settings.sort",
                        names,
                        self.prefs.sort.column as usize,
                    ),
                    Field::check("reverse", "settings.reverse", self.prefs.sort.reverse),
                    Field::choice("column", "settings.column", names, 0),
                    Field::text("width", "settings.width", self.prefs.widths[0].to_string()),
                    Field::text("offset", "settings.offset", self.horizontal.to_string()),
                ];
                for (i, name) in names.iter().enumerate().skip(1) {
                    d.fields
                        .push(Field::check("visible", name, self.prefs.visible[i]))
                }
                self.push(d);
            }
            _ => (),
        }
    }
    pub(super) fn refresh_form(&mut self) {
        let lang = self.language();
        let is_rar = {
            let Some(d) = self.dialogs.last() else {
                return;
            };
            matches!(d.sheet, Sheet::Add { .. })
                && FORMATS.get(d.index("format")) == Some(&Format::Rar)
        };
        let rar_note = if is_rar {
            Some(self.rar_status())
        } else {
            None
        };
        let writer = self
            .dialogs
            .iter()
            .rev()
            .nth(1)
            .filter(|parent| matches!(parent.sheet, Sheet::Add { .. }))
            .map(format_and_level);
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        if d.show {
            d.reveal_until
                .get_or_insert_with(|| Instant::now() + Duration::from_secs(10));
        } else {
            d.reveal_until = None;
        }
        d.invalid_field = None;
        let focus = d.fields.get(d.focus).map(|v| v.id);
        if focus == Some("format") && matches!(d.sheet, Sheet::Add { .. } | Sheet::Settings) {
            let old = d
                .fields
                .iter()
                .find(|f| f.id == "level")
                .and_then(|f| match &f.value {
                    Value::Option(options, index) => options.get(*index),
                    _ => None,
                });
            let format = FORMATS[d.index("format")];
            let level = levels(format)
                .iter()
                .copied()
                .find(|v| old.is_some_and(|label| label == v.label_id()))
                .unwrap_or_default();
            set_level(d, format, level);
        }
        match &d.sheet {
            Sheet::Layout if focus == Some("column") => {
                d.set("width", self.prefs.widths[d.index("column")].to_string());
            }
            Sheet::BatchEdit if focus == Some("member") => self.populate_batch_edit(),
            Sheet::Add { .. } => {
                if let Some(f) = d.fields.get(d.focus)
                    && let Some(target) = d.advanced.iter_mut().find(|a| a.id == f.id)
                {
                    target.value = f.value.clone();
                    if f.id == "volume" && !d.get("volume").is_empty() {
                        set_choice(&mut d.advanced, "split", 4);
                    }
                    set_choice(&mut d.fields, "preset", 0);
                }
                let preset_index = d.index("preset");
                if focus == Some("preset") && preset_index > 0 {
                    if let Some(preset) = self.prefs.presets.get(preset_index - 1).cloned() {
                        apply_preset(d, &preset);
                    }
                } else if matches!(focus, Some("format" | "level")) && preset_index != 0 {
                    set_choice(&mut d.fields, "preset", 0);
                }
                let (format, level) = format_and_level(d);
                if focus == Some("format")
                    && let Some((previous, previous_level)) = d.active_writer
                    && previous != format
                {
                    let (next_level, fields) = d
                        .writer_drafts
                        .iter()
                        .position(|(writer, ..)| *writer == format)
                        .map(|i| {
                            let (_, level, fields) = d.writer_drafts.swap_remove(i);
                            (level, fields)
                        })
                        .unwrap_or_else(|| {
                            let mut fields = advanced();
                            if let Some(method) = fields.iter_mut().find(|f| f.id == "algorithm") {
                                *method = algorithm_field(format, level, Algorithm::Auto);
                            }
                            (level, fields)
                        });
                    d.writer_drafts.push((
                        previous,
                        previous_level,
                        std::mem::replace(&mut d.advanced, fields),
                    ));
                    set_level(d, format, next_level);
                } else if focus == Some("level")
                    && d.active_writer != Some((format, level))
                    && let Some(method) =
                        d.advanced.iter_mut().find(|field| field.id == "algorithm")
                {
                    *method = algorithm_field(format, level, Algorithm::Auto);
                }
                let (format, level) = format_and_level(d);
                d.active_writer = Some((format, level));
                if let Some(link) = d.fields.iter_mut().find(|f| f.id == "set_password") {
                    link.disabled = if format == Format::Tar || format.tar_stream() {
                        Some("model.tar_password")
                    } else if format == Format::Rar
                        && self
                            .rar_probe
                            .as_ref()
                            .is_some_and(|p| p["password"] == false)
                    {
                        Some("rar.encryption_disabled")
                    } else {
                        None
                    };
                }
                if matches!(focus, Some("format" | "preset" | "sfx"))
                    && d.get("name") == d.automatic_name
                {
                    let extension = CreateOptions {
                        format,
                        sfx: d.advanced.iter().any(|f| f.id == "sfx" && f.index() == 1),
                        ..Default::default()
                    }
                    .output_extension();
                    let mut name = PathBuf::from(d.get("name"));
                    if Format::for_path(&name).is_some_and(Format::tar_stream)
                        && name.file_stem().is_some_and(|stem| {
                            Path::new(stem)
                                .extension()
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("tar"))
                        })
                    {
                        name.set_extension("");
                    }
                    if name.extension().is_some()
                        && Format::for_path(&name).is_none()
                        && !name.extension().is_some_and(|e| e == "sfx" || e == "exe")
                    {
                        name.as_mut_os_string().push(format!(".{}", extension));
                    } else {
                        name.set_extension(extension);
                    }
                    d.automatic_name = name.display().to_string();
                    d.set("name", d.automatic_name.clone())
                }
                sync_writer_fields(d, format, level, self.rar_probe.as_ref());
                let method = selected_method(&d.advanced, format, level);
                if let Some(f) = d.fields.iter_mut().find(|v| v.id == "method") {
                    f.value = Value::Line(if format == Format::Zip && method == "Deflate" {
                        "form.deflate".into()
                    } else {
                        method.into()
                    });
                }
                let Sheet::Add { sources } = &d.sheet else {
                    unreachable!()
                };
                let mut names = sources
                    .iter()
                    .take(3)
                    .filter_map(|p| p.file_name())
                    .map(|v| v.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("、");
                if let Some(input) = &d.binding.external {
                    names = input
                        .names()
                        .iter()
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("、");
                }
                if sources.len() > 3 {
                    names.push('…')
                }
                let opts = advanced_options(&d.advanced, format, level, &d.directory);
                let split = opts.as_ref().is_ok_and(|v| v.volume.is_some());
                let target = crate::request::create_destination(d, format);
                let validation = match (&target, &opts) {
                    (Ok(p), Ok(o)) => o.validate(p).err(),
                    (Err(e), _) | (_, Err(e)) => Some(e.clone()),
                };
                let source_count = sources.len();
                // The listing is already indexed. Warn without probing the
                // filesystem on every keystroke. The core always checks again.
                let occupied = !split
                    && target.as_ref().is_ok_and(|path| {
                        path.parent() == Some(self.browser.place().source.as_path())
                            && path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .is_some_and(|s| self.browser.view.pos(s).is_some())
                    });
                let split_suffix = if split {
                    if format == Format::Rar {
                        ".part1.rar、.part2.rar…"
                    } else {
                        ".001、.002…"
                    }
                } else {
                    ""
                };
                d.lines.clear();
                d.messages.clear();
                d.message(Message::new(
                    "display.create_sources",
                    [
                        ("count", Argument::Count("sources", source_count)),
                        ("names", Argument::Raw(names)),
                    ],
                ));
                if d.binding.external.as_ref().is_some_and(|i| i.grouped()) {
                    d.message(Message::text("transfer.parents"));
                }
                match &target {
                    Ok(p)
                        if split
                            || validation.is_some()
                            || p.file_name() != Path::new(d.get("name")).file_name() =>
                    {
                        d.lines.push(format!("{}{}", p.display(), split_suffix))
                    }
                    Ok(_) => (),
                    Err(_) => d.message(Message::text("hint.invalid")),
                }
                if split && let Ok(options) = &opts {
                    d.message(options_message(options));
                }
                d.rar_pending = false;
                if let Some(note) = rar_note {
                    d.rar_pending = self.rar_pending.is_some();
                    d.message(note);
                }
                d.invalid_field = if d.get("name").is_empty() {
                    Some("name")
                } else if d.get("path").is_empty() {
                    Some("path")
                } else if occupied || target.is_err() || (validation.is_some() && opts.is_ok()) {
                    Some("name")
                } else {
                    None
                };
                if let Some(e) = validation {
                    d.set_problem(lang, Message::error(e));
                } else if occupied {
                    d.set_problem(lang, Message::text("form.exists"));
                } else {
                    d.clear_problem();
                }
            }
            Sheet::Advanced => {
                if let Some((format, level)) = writer
                    && !d.lines.is_empty()
                {
                    d.set_message(0, advanced_summary(&d.fields, format, level));
                }
                if focus == Some("volume")
                    && !d.get("volume").is_empty()
                    && let Some(Field {
                        value: Value::Option(_, n),
                        ..
                    }) = d.fields.iter_mut().find(|f| f.id == "split")
                {
                    *n = 4;
                }
            }
            _ => (),
        }
    }
    pub(super) fn business(&mut self, b: Button) -> Result<bool> {
        if self.packing_button(b)? {
            return Ok(true);
        }
        let Some(d) = self.dialogs.last() else {
            return Ok(false);
        };
        match (&d.sheet, b) {
            (Sheet::Add { .. }, Button::ImportPreset | Button::ExportPreset) => {
                let export = if b == Button::ExportPreset {
                    let preset = d
                        .index("preset")
                        .checked_sub(1)
                        .and_then(|n| self.prefs.presets.get(n))
                        .ok_or_else(|| Error::option("settings.preset_required"))?;
                    Some(Box::new(preset.clone()))
                } else {
                    None
                };
                let title = if export.is_some() {
                    "preset.export"
                } else {
                    "preset.import"
                };
                let mut file = Dialog::named(
                    Sheet::PresetFile { export },
                    title,
                    &[Button::Ok, Button::Close],
                );
                file.message(Message::text("preset.portable"));
                file.fields.push(Field::text("path", "preset.file", ""));
                self.push(file);
            }
            (Sheet::PresetFile { export }, Button::Ok) => {
                let name = d.get("path");
                if name.trim().is_empty() {
                    return Err(Error::option("preset.invalid"));
                }
                let path = normal(&resolve_input(&d.directory, name))?;
                let mode = match export {
                    Some(preset) => SaveGroup::ExportPreset(path, preset.clone()),
                    None => SaveGroup::ImportPreset(path),
                };
                self.persist(self.prefs.clone(), mode)?;
            }
            (Sheet::Add { .. }, Button::SavePreset) => {
                let mut dialog = Dialog::named(
                    Sheet::SavePreset,
                    "settings.preset_save",
                    &[Button::Ok, Button::Close],
                );
                dialog.message(Message::text("settings.preset_explain"));
                dialog.fields = vec![
                    Field::text("name", "settings.preset_title", ""),
                    Field::check("include_path", "settings.preset_path", false),
                ];
                if d.fields
                    .iter()
                    .any(|f| f.id == "set_password" && f.disabled.is_none())
                {
                    let required = d.advanced.iter().any(|f| {
                        matches!(f.id, "encrypted" | "headers") && f.index() == 1
                            || f.id == "pass"
                                && matches!(&f.value,Value::Edit(ed) if !ed.text.is_empty())
                    });
                    dialog.fields.push(Field::check(
                        "encrypted",
                        "form.password_required",
                        required,
                    ));
                }
                self.push(dialog)
            }
            (Sheet::SavePreset, Button::Ok) => {
                let name = preset_name(d.get("name"))?;
                let parent = &self.dialogs[self.dialogs.len() - 2];
                let (format, level) = format_and_level(parent);
                let options = advanced_options(&parent.advanced, format, level, &parent.directory)?;
                if options.sfx {
                    return Err(Error::option("form.sfx_preset"));
                }
                let directory = if d.index("include_path") == 1 {
                    Some(normal(&resolve_input(
                        &parent.directory,
                        parent.get("path"),
                    ))?)
                } else {
                    None
                };
                let mut prefs = self.prefs.clone();
                prefs.add_preset(Preset {
                    directory,
                    background: parent.index("background") == 1,
                    encrypted: d.index("encrypted") == 1 || options.encrypt_names,
                    cache_dir: options.cache_dir.clone(),
                    ..Preset::from_options(name, &options)
                })?;
                self.persist(prefs, SaveGroup::Presets(self.prefs.presets.clone()))?;
            }
            (Sheet::Add { .. }, Button::Advanced | Button::SetPassword) => {
                let password = b == Button::SetPassword;
                let (format, level) = format_and_level(d);
                let mut adv = Dialog::named(
                    if password {
                        Sheet::SetPassword
                    } else {
                        Sheet::Advanced
                    },
                    if password {
                        "form.setpass"
                    } else {
                        "form.advanced"
                    },
                    &[Button::Ok, Button::Close],
                );
                adv.directory = d.directory.clone();
                adv.fields = d.advanced.clone();
                adv.browse_key = "cache";
                let caps = format.capabilities(level);
                writer_controls(&mut adv.fields, format, level, self.rar_probe.as_ref());
                if password {
                    adv.fields.retain(|field| {
                        matches!(field.id, "pass" | "again" | "show")
                            || field.id == "headers" && field.disabled.is_none()
                    });
                }
                if adv.fields[0].disabled.is_some() {
                    adv.tab(1);
                }
                if !password {
                    adv.message(advanced_summary(&adv.fields, format, level));
                }
                adv.message(Message::text(
                    if format == Format::Tar || format.tar_stream() {
                        "form.advanced_tar"
                    } else if format == Format::Rar {
                        "form.advanced_rar"
                    } else if caps.volumes {
                        "form.advanced_7z"
                    } else {
                        "form.advanced_zip"
                    },
                ));
                adv.message(Message::text("form.password_note"));
                if !password {
                    adv.message(Message::text("form.pattern_hint"));
                }
                if format == Format::Rar {
                    adv.message(self.rar_status());
                    adv.rar_pending = self.rar_pending.is_some();
                }
                self.push(adv)
            }
            (Sheet::SetPassword, Button::Ok) => {
                let parent = &self.dialogs[self.dialogs.len() - 2];
                let (format, level) = format_and_level(parent);
                let mut fields = parent.advanced.clone();
                for field in &mut fields {
                    if field.id != "show"
                        && let Some(updated) = d.fields.iter().find(|f| f.id == field.id)
                    {
                        *field = updated.clone();
                    }
                }
                advanced_options(&fields, format, level, &parent.directory)?;
                self.pop();
                let parent = self.dialogs.last_mut().unwrap();
                parent.advanced = fields;
                set_choice(&mut parent.fields, "preset", 0);
                parent.focus_button(Button::Ok);
                self.changed()
            }
            (Sheet::Advanced, Button::Ok) => {
                let parent = &self.dialogs[self.dialogs.len() - 2];
                let (format, level) = format_and_level(parent);
                let opts = advanced_options(&d.fields, format, level, &d.directory)?;
                let was_sfx = parent
                    .advanced
                    .iter()
                    .any(|f| f.id == "sfx" && f.index() == 1);
                let mut advanced = self.pop().unwrap();
                advanced
                    .fields
                    .iter_mut()
                    .filter(|f| f.id == "show")
                    .for_each(|f| f.value = Value::Check(false));
                let parent = self.dialogs.last_mut().unwrap();
                parent.advanced = advanced.fields;
                if was_sfx != opts.sfx && parent.get("name") == parent.automatic_name {
                    let mut path = PathBuf::from(parent.get("name"));
                    path.set_extension(opts.output_extension());
                    parent.automatic_name = path.display().to_string();
                    parent.set("name", parent.automatic_name.clone());
                }
                if let Some(Field {
                    value: Value::Option(_, n),
                    ..
                }) = parent.fields.iter_mut().find(|v| v.id == "preset")
                {
                    *n = 0;
                }
                parent.focus_button(Button::Ok);
                self.changed()
            }
            (Sheet::QueuePassword { job, request }, Button::Ok) => {
                let job = job.clone();
                let request = request.clone();
                let pass = Secret::new(d.get("pass").to_owned());
                validate_password(&pass)?;
                self.queue_do("password", &job, &request, "", Some(pass.as_str()))?;
                self.pop();
                self.queue_sync_dialog();
                return Ok(true);
            }
            (
                Sheet::QueueResolve { job, request },
                b @ (Button::Skip | Button::Rename | Button::Overwrite | Button::Newer),
            ) => {
                let job = job.clone();
                let request = request.clone();
                let answer = match b {
                    Button::Skip => "skip",
                    Button::Rename => "rename",
                    Button::Newer => "newer",
                    _ => "overwrite",
                };
                let answer = if b == Button::Rename
                    && let Some(name) = d.manual_name()?
                {
                    format!("rename:{name}")
                } else if d.index("all") == 1 {
                    format!("{answer}-all")
                } else {
                    answer.to_owned()
                };
                self.queue_do("resolve", &job, &request, &answer, None)?;
                self.pop();
                self.queue_sync_dialog();
                return Ok(true);
            }
            (Sheet::QueueDetails { job }, Button::ClearRecord) => {
                let mut confirm = Dialog::named(
                    Sheet::QueueClear { job: job.clone() },
                    "queue.clear",
                    &[Button::Close, Button::Confirm],
                );
                confirm.message(Message::pair("queue.id", job));
                confirm.message(Message::text("queue.clear_explain"));
                self.push(confirm);
                return Ok(true);
            }
            (Sheet::QueueClear { job }, Button::Confirm) => {
                let job = job.clone();
                self.queue_do("clear", &job, "", "", None)?;
                self.pop();
                self.pop();
                self.queue_sync_dialog();
                return Ok(true);
            }
            (Sheet::QueueRetry { job, child }, Button::Confirm) => {
                let job = job.clone();
                let child = child.clone();
                self.queue_do("retry", &job, "confirm", &child, None)?;
                self.pop();
                self.queue_sync_dialog();
                return Ok(true);
            }
            #[cfg(any(windows, target_os = "linux"))]
            (Sheet::Test { source }, Button::Ok) => {
                let source = source.clone();
                if d.index("background") == 1 {
                    self.enqueue(Operation::Read(source, Cmd::Test), None);
                } else {
                    let sheet = self.pop().unwrap();
                    self.start_bound(
                        Operation::Read(source, Cmd::Test),
                        Control::default(),
                        None,
                        sheet.binding,
                    );
                }
                return Ok(true);
            }
            (Sheet::Batch { .. }, Button::Details) => {
                self.batch_edit()?;
                return Ok(true);
            }
            (Sheet::BatchEdit, Button::Ok) => {
                self.apply_batch_edit()?;
                return Ok(true);
            }
            (Sheet::Batch { .. }, Button::Ok)
                if matches!(
                    POLICIES.get(d.index("conflict")),
                    Some(Conflict::Overwrite | Conflict::Newer)
                ) =>
            {
                if !self.batch_ready() {
                    return Err(Error::option("form.wait_preview"));
                }
                let mut dialog = Dialog::named(
                    Sheet::BatchOverwrite,
                    "form.confirm_batch",
                    &[Button::Close, Button::Overwrite],
                );
                dialog.message(Message::text("form.overwrite_batch"));
                dialog.message(Message::text("form.overwrite_back"));
                self.push(dialog);
                return Ok(true);
            }
            (Sheet::Batch { .. }, Button::Ok) | (Sheet::BatchOverwrite, Button::Overwrite) => {
                if matches!(d.sheet, Sheet::BatchOverwrite) {
                    self.pop();
                }
                let d = self.dialogs.last().unwrap();
                if !self.batch_ready() {
                    return Err(Error::option("batch.not_ready"));
                }
                let plans = self
                    .batch_plans()
                    .ok_or_else(|| Error::option("batch.unavailable"))?;
                if plans.infos().is_empty() {
                    return Err(Error::option("batch.mark"));
                }
                let pass_text = d.get("pass");
                let pass = if pass_text.is_empty() {
                    None
                } else {
                    let secret = Secret::new(pass_text.to_owned());
                    validate_password(&secret)?;
                    Some(secret)
                };
                let background = d.index("background") == 1;
                if background {
                    self.enqueue(Operation::Batch(plans), pass);
                } else {
                    let sheet = self.pop().unwrap();
                    self.stop_batch();
                    self.start_bound(
                        Operation::Batch(plans),
                        Control::default(),
                        pass,
                        sheet.binding,
                    );
                }
                return Ok(true);
            }
            (Sheet::Add { .. } | Sheet::Extract { .. }, Button::Ok)
            | (Sheet::ConfirmOverwrite, Button::Overwrite) => {
                let op = self.form_operation()?;
                // 此处只看快照，工作线程在写入前复核引擎身份。
                #[cfg(any(windows, target_os = "linux"))]
                if let Operation::Create(_, _, options) = &op
                    && options.format == Format::Rar
                    && !self.rar_probe.as_ref().is_some_and(|p| p["create"] == true)
                {
                    return Err(Error::invalid(self.rar_status().render(self.language())));
                }
                let background = self
                    .dialogs
                    .iter()
                    .rev()
                    .find(|d| matches!(d.sheet, Sheet::Add { .. } | Sheet::Extract { .. }))
                    .is_some_and(|d| d.index("background") == 1);
                let extract_pass = self.dialogs.iter().rev().find_map(|d| {
                    if matches!(d.sheet, Sheet::Extract { .. }) {
                        d.continuation
                            .as_ref()
                            .and_then(|(_, p)| p.as_ref())
                            .cloned()
                    } else {
                        None
                    }
                });
                if (d.index("smart") == 1 && matches!(op, Operation::Extract(..)))
                    || (d.index("delete_sources") == 1 && matches!(op, Operation::Create(..)))
                {
                    if background && matches!(op, Operation::Create(..)) {
                        return Err(Error::option("task.background_unsupported"));
                    }
                    if background
                        && matches!(&op, Operation::Extract(a,..) if a.header_encrypted || !a.chain.is_empty())
                    {
                        return Err(Error::option("plan.smart_private"));
                    }
                    return self.inspect_packing(op);
                }
                if let Operation::Extract(archive, request, _) = &op
                    && matches!(request.conflict, Conflict::Overwrite | Conflict::Newer)
                {
                    if !matches!(d.sheet, Sheet::ConfirmOverwrite) {
                        let mut confirm = Dialog::named(
                            Sheet::ConfirmOverwrite,
                            "form.confirm_replace",
                            &[Button::Close, Button::Overwrite],
                        );
                        confirm.lines.push(archive.path.display().to_string());
                        confirm.message(Message::new(
                            "archive.destination",
                            [("path", Argument::Raw(request.dest.display().to_string()))],
                        ));
                        confirm.message(Message::text("form.overwrite_impact"));
                        confirm.message(Message::text("form.overwrite_warn"));
                        self.push(confirm);
                        return Ok(true);
                    }
                    self.pop();
                }
                if background {
                    self.enqueue(op, extract_pass);
                    return Ok(true);
                }
                let sheet = self.pop().unwrap();
                if matches!(sheet.sheet, Sheet::Add { .. }) {
                    let mut binding = sheet.binding.clone();
                    if matches!(&op, Operation::Create(_, _, opts) if opts.format == Format::Rar) {
                        binding.engine = self.rar_identity.clone();
                    }
                    self.start_bound(op, Control::default(), None, binding);
                    if let Some(j) = self.job.as_mut() {
                        j.retry_form = Some(sheet);
                    }
                } else if let Some((control, pass)) = sheet.continuation {
                    control.resume();
                    self.start(op, control, pass)
                } else {
                    self.run(op)
                }
            }
            (Sheet::Delete { arc, req, .. }, Button::Confirm) => {
                let mut confirm = Dialog::named(
                    Sheet::Confirm,
                    "form.confirm_delete",
                    &[Button::Close, Button::Confirm],
                );
                confirm.message(Message::new(
                    if req.indices.len() == 1 {
                        "archive.confirm_delete.one"
                    } else {
                        "archive.confirm_delete.other"
                    },
                    [("count", Argument::Raw(req.indices.len().to_string()))],
                ));
                confirm.lines.push(arc.logical_name());
                self.push(confirm)
            }
            (Sheet::Confirm, Button::Confirm) => {
                if !self
                    .dialogs
                    .iter()
                    .rev()
                    .nth(1)
                    .is_some_and(|parent| matches!(parent.sheet, Sheet::Delete { .. }))
                {
                    return Err(Error::option("form.delete_stale"));
                }
                let operation = self.form_operation()?;
                self.pop();
                let sheet = self.pop().unwrap();
                if let Some((c, _)) = sheet.continuation {
                    c.resume();
                    self.start(operation, c, None)
                } else {
                    self.run(operation)
                }
            }
            (Sheet::Settings, Button::Ok) => {
                let base = d.settings_base.as_deref().unwrap_or(&self.prefs);
                let operation = d.index("settings_action");
                let query = d.get("settings_query").trim().to_lowercase();
                if !query.is_empty() && operation == 0 {
                    let lang = self.language();
                    let index = d
                        .fields
                        .iter()
                        .position(|f| {
                            f.id != "settings_query"
                                && f.disabled.is_none()
                                && (lang.text(&f.label).to_lowercase().contains(&query)
                                    || f.id.contains(&query))
                        })
                        .ok_or_else(|| Error::option("settings.not_found"))?;
                    let d = self.dialogs.last_mut().unwrap();
                    d.set("settings_query", "");
                    d.focus = index;
                    self.invalidate_input();
                    return Ok(true);
                }
                if operation == 8 {
                    self.reset_rar();
                    self.spawn_rar(|c| rar::probe_info(c, true));
                    let d = self.dialogs.last_mut().unwrap();
                    d.rar_pending = true;
                    if let Some(Field {
                        value: Value::Option(_, n),
                        ..
                    }) = d.fields.iter_mut().find(|f| f.id == "settings_action")
                    {
                        *n = 0;
                    }
                    return Ok(true);
                }
                if operation == 9 {
                    if let Some(reason) = self.reason(Cmd::Integration) {
                        self.dialogs.last_mut().unwrap().error = reason;
                        return Ok(true);
                    }
                    self.execute(Cmd::Integration);
                    return Ok(true);
                }
                if operation != 0 {
                    let mut draft = base.clone();
                    let defaults = Preferences::default();
                    if matches!(operation, 1 | 2 | 7) {
                        let input = d.get("settings_file").trim();
                        if input.is_empty() {
                            return Err(Error::option("settings.file"));
                        }
                        let path = normal(&resolve_input(&d.directory, input))?;
                        let group = if operation == 7 {
                            SaveGroup::PreviewTheme(path, self.terminal)
                        } else if operation == 1 {
                            SaveGroup::ExportSettings(path)
                        } else {
                            SaveGroup::ImportSettings(path, Box::new(draft.clone()))
                        };
                        self.persist(draft, group)?;
                        return Ok(true);
                    }
                    if matches!(operation, 3 | 6) {
                        draft.theme = defaults.theme;
                        draft.terminal_theme = defaults.terminal_theme;
                        draft.language = defaults.language;
                    }
                    if matches!(operation, 4 | 6) {
                        draft.format = defaults.format;
                        draft.level = defaults.level;
                        draft.conflict = defaults.conflict;
                        draft.solid = defaults.solid;
                        draft.recovery_percent = None;
                        draft.default_preset = None;
                    }
                    if matches!(operation, 5 | 6) {
                        draft.reduce_motion = false;
                        draft.show_toolbar = true;
                        draft.tool_order = defaults.tool_order;
                        draft.status_counts = true;
                        draft.status_size = true;
                        draft.status_position = true;
                        draft.widths = defaults.widths;
                        draft.resized = defaults.resized;
                        draft.visible = defaults.visible;
                        draft.sort = defaults.sort;
                    }
                    if matches!(operation, 6 | 10) {
                        draft.start_tree = false;
                        draft.task_order = 0;
                        draft.editor.clear();
                        draft.viewer_wrap = true;
                    }
                    if operation == 6 {
                        draft.bindings = Bindings::default();
                        draft.rar_engine = None;
                        draft.cache_dir = None;
                    }
                    self.persist(draft, SaveGroup::Settings(Box::new(base.clone())))?;
                    return Ok(true);
                }
                let mut prefs = base.clone();
                prefs.reduce_motion = d.index("reduce_motion") == 1;
                prefs.show_toolbar = d.index("show_toolbar") == 1;
                prefs.status_counts = d.index("status_counts") == 1;
                prefs.status_size = d.index("status_size") == 1;
                prefs.status_position = d.index("status_position") == 1;
                prefs.remember_directory = d.index("remember_directory") == 1;
                prefs.start_tree = d.index("start_tree") == 1;
                prefs.viewer_wrap = d.index("viewer_wrap") == 1;
                prefs.editor = d.get("external_editor").trim().to_owned();
                prefs.task_order = d.index("task_order") as u8;
                let cmd = *COMMANDS
                    .iter()
                    .filter(|c| c.configurable())
                    .nth(d.index("binding_cmd"))
                    .ok_or_else(|| Error::option("key.conflict"))?;
                match d.index("binding_op") {
                    1 if d.get("binding_key").trim().is_empty() => {
                        return Err(Error::option("key.conflict"));
                    }
                    1 => prefs.bindings.change(cmd, d.get("binding_key"))?,
                    2 => prefs.bindings.change(cmd, "")?,
                    3 => prefs.bindings.restore(cmd)?,
                    4 => prefs.bindings = Bindings::default(),
                    _ => {}
                }
                let selected_preset = d.index("preset");
                prefs.default_preset = d
                    .index("default_preset")
                    .checked_sub(1)
                    .and_then(|n| base.presets.get(n))
                    .map(|p| p.name.clone());
                let new_name = d.get("preset_name").trim();
                let delete = d.index("delete_preset") == 1;
                if delete || !new_name.is_empty() {
                    if delete && !new_name.is_empty() {
                        return Err(Error::option("settings.preset_conflict"));
                    }
                    prefs.manage_preset(selected_preset, (!delete).then_some(new_name))?;
                }
                (prefs.format, prefs.level) = format_and_level(d);
                prefs.conflict = POLICIES[d.index("conflict")];
                if prefs.format == Format::Rar {
                    let rec_text = d.get("recovery").trim();
                    prefs.recovery_percent = if rec_text.is_empty() {
                        None
                    } else {
                        let Some(n) = rec_text
                            .parse::<u8>()
                            .ok()
                            .filter(|n| (1..=100).contains(n))
                        else {
                            self.dialogs.last_mut().unwrap().invalid_field = Some("recovery");
                            return Err(Error::option("settings.number"));
                        };
                        Some(n)
                    };
                    let cache_text = d.get("cache").trim();
                    prefs.cache_dir = if cache_text.is_empty() {
                        None
                    } else {
                        Some(normal(&resolve_input(&d.directory, cache_text))?)
                    };
                    prefs.solid = d.index("solid") == 1;
                }
                let rar_text = d.get("rar").trim();
                prefs.rar_engine = if rar_text.is_empty() {
                    None
                } else {
                    let raw = PathBuf::from(expand_path_text(rar_text));
                    if !raw.is_absolute() {
                        self.dialogs.last_mut().unwrap().invalid_field = Some("rar");
                        return Err(Error::option("settings.rar_path"));
                    }
                    Some(normal(&raw)?)
                };
                let theme = self.theme();
                let language = Language::ALL[d.index("language")];
                prefs.language = language;
                *prefs.theme_mut(self.terminal) = theme;
                self.persist(prefs, SaveGroup::Settings(Box::new(base.clone())))?;
            }
            (Sheet::Layout, Button::Ok) => {
                let mut prefs = self.prefs.clone();
                prefs.resized[d.index("column")] = true;
                prefs.widths[d.index("column")] = d
                    .get("width")
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (6..=128).contains(n))
                    .ok_or_else(|| Error::option("error.width"))?;
                let offset = d
                    .get("offset")
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n <= 768)
                    .ok_or_else(|| Error::option("error.offset"))?;
                prefs.sort = Sort {
                    column: COLUMNS[d.index("sort")],
                    reverse: d.index("reverse") == 1,
                };
                for (i, field) in d.fields.iter().skip(5).enumerate() {
                    prefs.visible[i + 1] = field.index() == 1;
                }
                self.persist(prefs, SaveGroup::Layout(offset))?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl Ui {
    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn show_submitted(&mut self, value: &serde_json::Value) {
        let id = batch::job_id(value).unwrap_or_default();
        self.queue_started = true;
        self.queue_open_tasks();
        self.message = self.language().format("task.submitted", &[("id", &id)]);
    }
    pub(crate) fn reset_rar(&mut self) {
        if let Some((control, _)) = self.rar_pending.take() {
            control.cancel();
        }
        self.rar_identity = None;
        self.rar_probe = None;
        self.rar_message = None;
        self.rar_checked = None;
    }
    pub(crate) fn request_rar(&mut self) {
        if self.rar_pending.is_some() {
            return;
        }
        if let Some(value) = &self.rar_probe {
            let ttl = if value["available"] == true { 60 } else { 10 };
            if self
                .rar_checked
                .is_none_or(|t| t.elapsed() < Duration::from_secs(ttl))
            {
                return;
            }
        }
        self.spawn_rar(|c| rar::probe_info(c, false));
    }
    pub(crate) fn spawn_rar<R: Into<RarReply>>(
        &mut self,
        probe: impl FnOnce(&Control) -> R + Send + 'static,
    ) {
        let control = Control::default();
        let worker = control.clone();
        let (tx, rx) = mpsc::channel();
        self.rar_identity = None;
        self.rar_probe = None;
        self.rar_message = None;
        self.rar_pending = Some((control, rx));
        self.readers.latest(ReadKind::Engine, move || {
            if worker.check().is_err() {
                return;
            }
            let _ = tx.send(probe(&worker).into());
        });
    }
    pub(crate) fn poll_rar(&mut self) {
        let Some((_, rx)) = &self.rar_pending else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => rar::ProbeInfo {
                value: serde_json::json!({"available":false}),
                identity: None,
                source_id: None,
                error: Some(Error::msg(Code::Internal, "rar.thread")),
            },
        };
        self.rar_pending = None;
        self.rar_checked = Some(Instant::now());
        let message = engine_probe_message(&result);
        self.rar_identity = result.identity;
        self.rar_probe = Some(result.value);
        self.rar_message = Some(message.clone());
        self.dirty = true;

        for d in &mut self.dialogs {
            if std::mem::take(&mut d.rar_pending) && d.lines.pop().is_some() {
                if matches!(d.sheet, Sheet::Add { .. }) {
                    let (format, level) = format_and_level(d);
                    sync_writer_fields(d, format, level, self.rar_probe.as_ref());
                }
                if matches!(d.sheet, Sheet::Advanced)
                    && let Some(f) = d
                        .fields
                        .iter_mut()
                        .find(|f| f.id == "sfx" && f.index() == 0)
                {
                    f.disabled = sfx_disabled(self.rar_probe.as_ref());
                }
                d.messages.retain(|(i, _)| *i < d.lines.len());
                d.message(message.clone());
            }
        }
    }
    pub(crate) fn rar_status(&mut self) -> Message {
        self.request_rar();
        self.rar_message
            .clone()
            .unwrap_or_else(|| Message::text("rar.detect"))
    }
}

fn engine_probe_message(result: &rar::ProbeInfo) -> Message {
    let value = &result.value;
    let mut parts = vec![Message::text(if value["available"] == true {
        "rar.ok"
    } else {
        "rar.fail"
    })];
    if let Some(id) = result.source_id {
        parts.push(Message::text(id));
    }
    for field in ["version", "path"] {
        if let Some(v) = value[field].as_str() {
            parts.push(Message::raw(v));
        }
    }
    if let Some(error) = &result.error {
        parts.push(Message::error(error.clone()));
    } else if result.identity.is_some() {
        parts.push(Message::text("rar.message"));
    } else if let Some(raw) = value["message"].as_str() {
        parts.push(Message::raw(raw));
    }
    Message::value(Argument::Series(parts, "  ·  "))
}
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        let mut start = 0;
        let mut n = 0;
        for (i, g) in line.grapheme_indices(true) {
            if n + g.width() > width {
                out.push(line[start..i].into());
                start = i;
                n = 0;
            }
            n += g.width()
        }
        out.push(line[start..].into())
    }
    out
}

/// Produce the full review off the event loop. Expanding it later does not
/// read the package, rerun selection, or populate anything from live focus.
pub(super) fn delete_plan(
    arc: Arc<Archive>,
    req: DeleteRequest,
    terminal: bool,
    c: &Control,
) -> Result<Dialog> {
    let n = req.indices.len();
    let width = if terminal { 66 } else { 75 };
    let mut lines = wrap(&arc.logical_name(), width);
    let mut messages = vec![(
        lines.len(),
        Message::new(
            "archive.check_delete",
            [
                (
                    "marked",
                    Argument::Raw(req.selection.entries.len().to_string()),
                ),
                ("entries", Argument::Raw(n.to_string())),
            ],
        ),
    )];
    lines.push(String::new());
    if n > 5 {
        messages.push((
            lines.len(),
            Message::new(
                "archive.first_five",
                [("count", Argument::Raw(n.to_string()))],
            ),
        ));
        lines.push(String::new());
    }
    let mut buttons = vec![Button::Close, Button::Confirm];
    let mut hidden = vec![];
    c.begin("form.create_delete", Some(n as u64))?;
    for (i, &index) in req.indices.iter().enumerate() {
        if i % 256 == 0 {
            c.update(|p| {
                p.items = i as u64;
                p.done = p.items;
            })?;
        }
        let name = &arc.entries[index as usize].path;
        let rows = if i < 5 { &mut lines } else { &mut hidden };
        rows.extend(wrap(&format!("− {name}"), width));
    }
    if !hidden.is_empty() {
        buttons.push(Button::Expand);
    }
    c.check()?;
    let mut d = Dialog::named(
        Sheet::Delete {
            arc,
            req,
            summary: lines.len(),
            hidden,
        },
        "form.delete_title",
        &buttons,
    );
    d.lines = lines;
    for (row, message) in messages {
        d.set_message(row, message);
    }
    Ok(d)
}

fn writer_controls(
    fields: &mut [Field],
    format: Format,
    level: Level,
    probe: Option<&serde_json::Value>,
) {
    let caps = format.capabilities(level);
    let get = |id: &str| {
        fields
            .iter()
            .find_map(|f| match &f.value {
                Value::Edit(e) if f.id == id => Some(e.text.as_str()),
                _ => None,
            })
            .unwrap_or("")
    };
    let has_recovery = !get("recovery").is_empty();
    let has_password = !get("pass").is_empty();
    let adv_no_encryption = fields
        .iter()
        .find(|f| f.id == "encrypted")
        .map_or(0, Field::index)
        == 0
        && get("again").is_empty();
    let unsupported = |name: &str| format == Format::Rar && probe.is_some_and(|p| p[name] == false);
    let sfx_reason = if format != Format::Rar {
        Some("model.sfx")
    } else if probe.is_none() {
        Some("rar.detect")
    } else {
        sfx_disabled(probe)
    };
    for field in fields {
        let empty = !matches!(&field.value, Value::Edit(edit) if !edit.text.is_empty());
        field.disabled = match field.id {
            "sfx" if field.index() == 0 => sfx_reason,
            "dict" if unsupported("dictionary") && field.index() == 0 => Some("rar.dictionary"),
            "threads"
                if unsupported("threads")
                    && !matches!(&field.value, Value::Edit(e) if !e.text.is_empty()) =>
            {
                Some("rar.threads")
            }
            "threads"
                if (format == Format::Tar || level == Level::Store)
                    && field.index() == 0
                    && !matches!(&field.value, Value::Edit(edit) if !edit.text.is_empty()) =>
            {
                Some("model.threads")
            }
            "algorithm" if format.algorithms(level).len() == 1 => Some("model.algorithm"),
            "pass" | "again" | "show" | "encrypted"
                if (format == Format::Tar || format.tar_stream())
                    && !has_password
                    && adv_no_encryption =>
            {
                Some("model.tar_password")
            }
            "rev" if unsupported("recovery_volumes") && empty => Some("form.rev_unavailable"),
            "pass" if unsupported("password") && !has_password => Some("rar.encryption_disabled"),
            "solid" if unsupported("solid") && field.index() == 0 => Some("rar.solid_disabled"),
            "headers" if unsupported("encrypt_names") && field.index() == 0 => {
                Some("rar.headers_disabled")
            }
            "recovery" if unsupported("recovery_record") && !has_recovery => {
                Some("rar.recovery_disabled")
            }
            "split" | "volume" | "unit" if unsupported("volumes") && field.index() == 0 => {
                Some("rar.split_disabled")
            }
            "dict" if !caps.dictionary && field.index() == 0 => Some(if format == Format::Rar {
                "form.dictionary_rar"
            } else {
                "form.dictionary_7z"
            }),
            "split" if !caps.volumes && field.index() == 0 => Some("form.split_format"),
            "volume" | "unit" if !caps.volumes => Some("form.split_format"),
            "headers" if !caps.header_encryption && field.index() == 0 => {
                Some("form.header_format")
            }
            "solid" if !matches!(format, Format::Rar | Format::Seven) && field.index() == 0 => {
                Some("form.solid_format")
            }
            "recovery" | "cache" | "cache_browse" | "rev" if format != Format::Rar && empty => {
                Some("form.recovery_format")
            }
            _ => None,
        };
    }
}

pub(super) fn pack_patterns(value: &str) -> Vec<String> {
    value
        .split("; ")
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn sync_writer_fields(
    d: &mut Dialog,
    format: Format,
    level: Level,
    probe: Option<&serde_json::Value>,
) {
    writer_controls(&mut d.advanced, format, level, probe);
    for field in &d.advanced {
        if matches!(
            field.id,
            "pass" | "again" | "show" | "headers" | "encrypted" | "cache_browse"
        ) {
            continue;
        }
        if let Some(f) = d.fields.iter_mut().find(|f| f.id == field.id) {
            *f = field.clone();
        } else {
            d.fields.push(field.clone());
        }
    }
}
