use crate::interaction::{POLICIES, conflict_choice};
use crate::*;
use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[cfg(any(windows, target_os = "linux"))]
const FORMATS: [Format; 3] = [Format::Zip, Format::Seven, Format::Rar];
#[cfg(not(any(windows, target_os = "linux")))]
const FORMATS: [Format; 2] = [Format::Zip, Format::Seven];
pub(super) fn levels(format: Format) -> &'static [Level] {
    if format == Format::Rar {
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
const DICT: [&str; 9] = [
    "自动", "64 KiB", "1 MiB", "4 MiB", "8 MiB", "16 MiB", "32 MiB", "64 MiB", "128 MiB",
];
const SPLITS: [&str; 5] = ["关闭", "10 MiB", "100 MiB", "700 MiB", "自定义"];
const UNITS: [&str; 3] = ["KiB", "MiB", "GiB"];
fn format_field(v: Format) -> Field {
    Field::choice(
        "format",
        "压缩格式",
        FORMATS.map(Format::name),
        FORMATS.iter().position(|&f| f == v).unwrap_or(0),
    )
}
pub(super) fn method_label(format: Format, level: Level) -> &'static str {
    match format {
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
fn level_field(format: Format, v: Level) -> Field {
    let levels = levels(format);
    let index = levels
        .iter()
        .position(|&l| l == v)
        .unwrap_or_else(|| levels.iter().position(|&l| l == Level::Normal).unwrap());
    Field::choice("level", "压缩等级", levels.iter().map(|l| l.label()), index)
}
fn set_level(d: &mut Dialog, format: Format, v: Level) {
    if let Some(field) = d.fields.iter_mut().find(|f| f.id == "level") {
        *field = level_field(format, v)
    }
}
fn preset_name(text: &str) -> Result<String> {
    let name = text.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(Error::invalid("预设名称限 1–64 个字符，不能含控制字符"));
    }
    Ok(name.to_owned())
}
impl Preferences {
    pub(super) fn add_preset(&mut self, preset: Preset) -> Result<()> {
        if self.presets.iter().any(|p| p.name == preset.name) {
            return Err(Error::invalid("存在同名预设，请换一个名称"));
        }
        if self.presets.len() >= 32 {
            return Err(Error::invalid("最多保存 32 个压缩预设"));
        }
        self.presets.push(preset);
        Ok(())
    }
    pub(super) fn manage_preset(&mut self, index: usize, rename: Option<&str>) -> Result<()> {
        let Some(n) = index.checked_sub(1).filter(|&n| n < self.presets.len()) else {
            return Err(Error::invalid("请先选择一个已保存的预设"));
        };
        if let Some(name) = rename {
            let name = preset_name(name)?;
            if self
                .presets
                .iter()
                .enumerate()
                .any(|(i, p)| i != n && p.name == name)
            {
                return Err(Error::invalid("存在同名预设，请换一个名称"));
            }
            self.presets[n].name = name;
        } else {
            self.presets.remove(n);
        }
        Ok(())
    }
}
fn preset_field(p: &Preferences) -> Field {
    let mut items = vec!["自定义".to_owned()];
    items.extend(p.presets.iter().map(|v| v.name.clone()));
    Field::choice("preset", "压缩预设", items, 0)
}
fn advanced() -> Vec<Field> {
    vec![
        Field::choice("dict", "字典上限", DICT, 0),
        Field::choice("split", "分卷大小", SPLITS, 0),
        Field::text("volume", "自定义容量", ""),
        Field::choice("unit", "容量单位", UNITS, 1),
        Field::password("pass", "设置密码"),
        Field::password("again", "确认密码"),
        Field::check("show", "临时显示密码（10 秒）", false),
        Field::check("headers", "加密文件名（打开目录也需要密码）", false),
        Field::check("solid", "固实压缩（RAR）", false),
        Field::text("recovery", "恢复记录 %（RAR 1–100）", ""),
        Field::text("cache", "缓存目录（RAR）", ""),
        Field::link("cache_browse", Button::Browse),
        Field::check("encrypted", "需要密码（预设仅保存加密意图）", false),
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
    d.advanced = advanced();
    apply_options(&mut d.advanced, preset);
}
fn apply_options(f: &mut [Field], preset: &Preset) {
    if !f.is_empty() {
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
                } else {
                    ((v / 1024).to_string(), 0)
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
        return Err(Error::invalid("两次密码输入不一致，请核对"));
    }
    if pass.is_empty() && index("encrypted") == 1 {
        return Err(Error::invalid(
            "本预设要求加密，请设置密码或主动取消加密意图",
        ));
    }
    let volume = match (format, index("split")) {
        (Format::Seven | Format::Rar, 0) => None,
        (Format::Seven | Format::Rar, 4) => Some(parse_size(&format!(
            "{}{}",
            get("volume"),
            UNITS[index("unit")]
        ))?),
        (Format::Seven | Format::Rar, i) => Some(parse_size(SPLITS[i])?),
        _ => None,
    };
    let dictionary = match (format, index("dict")) {
        (Format::Seven, 0) => None,
        (Format::Seven, i) => Some(parse_size(DICT[i])?),
        _ => None,
    };
    let recovery_text = get("recovery").trim();
    let (solid, recovery_percent, cache_dir) = if format == Format::Rar {
        let recovery = if recovery_text.is_empty() {
            None
        } else {
            let n: u8 = recovery_text
                .parse()
                .map_err(|_| Error::invalid("恢复记录应为 1 至 100 的整数"))?;
            if !(1..=100).contains(&n) {
                return Err(Error::invalid("恢复记录应为 1 至 100 的整数"));
            }
            Some(n)
        };
        let cache_text = get("cache").trim();
        let cache = if cache_text.is_empty() {
            None
        } else {
            Some(normal(&resolve_input(base, cache_text))?)
        };
        (index("solid") == 1, recovery, cache)
    } else {
        (false, None, None)
    };
    let opts = CreateOptions {
        format,
        level,
        dictionary,
        volume,
        password: (!pass.is_empty()).then(|| Secret::new(pass.into())),
        encrypt_names: index("headers") == 1,
        solid,
        recovery_percent,
        cache_dir,
    };
    opts.validate(Path::new(&format!("archive.{}", format.extension())))?;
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
/// Preserve the cache path even if a directory contains a separator or
/// happens to have the same name as an option.
pub(super) fn localized_options(lang: Language, line: &str) -> String {
    if lang == Language::Chinese {
        return line.into();
    }
    let (options, path) = line
        .split_once("  ·  缓存 ")
        .map_or((line, None), |(a, b)| (a, Some(b)));
    let mut text = options
        .split("  ·  ")
        .map(|part| {
            if let Some((key, value)) = part.split_once(' ')
                && matches!(key, "字典上限" | "分卷" | "恢复记录")
            {
                let value = if value == "关闭" {
                    lang.text("hint.disabled")
                } else {
                    lang.label(value)
                };
                format!("{} {value}", lang.label(key))
            } else {
                lang.label(part).to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("  ·  ");
    if let Some(path) = path {
        text.push_str(&format!("  ·  {} {path}", lang.text("rar.cache_label")));
    }
    text
}

pub(super) fn options_text(opts: &CreateOptions) -> String {
    let mut s = format!(
        "{}  ·  字典上限 {}  ·  分卷 {}  ·  {}",
        method_label(opts.format, opts.level),
        opts.dictionary.map(size).unwrap_or_else(|| {
            if opts.format == Format::Seven && opts.level != Level::Store {
                "自动".into()
            } else {
                "–".into()
            }
        }),
        opts.volume.map(exact_capacity).unwrap_or("关闭".into()),
        if opts.encrypt_names {
            "内容与文件名加密"
        } else if opts.password.is_some() {
            "内容加密"
        } else {
            "未设置密码"
        }
    );
    if opts.format == Format::Rar {
        if opts.solid {
            s.push_str("  ·  固实压缩");
        }
        if let Some(v) = opts.recovery_percent {
            s.push_str(&format!("  ·  恢复记录 {v}%"));
        }
        if let Some(v) = &opts.cache_dir {
            s.push_str(&format!("  ·  缓存 {}", v.display()));
        }
    }
    s
}
impl Ui {
    pub(crate) fn extended(&mut self, cmd: Cmd) {
        let b = &self.browser;
        match cmd {
            Cmd::Add => {
                let dir = self.current_dir();
                let ids = b.current_ids(true);
                let single_directory = ids.len() == 1
                    && b.view
                        .pos(&ids[0])
                        .and_then(|i| b.view.at(i))
                        .is_some_and(|r| r.dir);
                let sources = ids.into_iter().map(|s| dir.join(s)).collect::<Vec<_>>();
                let name = suggested_name(&sources, single_directory, self.prefs.format);
                let mut d = Dialog::named(
                    Sheet::Add { sources },
                    "form.add",
                    &[Button::Ok, Button::Close, Button::SavePreset],
                );
                d.fields = vec![
                    Field::text("name", "文件名", name),
                    Field::text("path", "保存位置", dir.display().to_string()),
                    Field::link("browse", Button::Browse),
                    format_field(self.prefs.format),
                    level_field(self.prefs.format, self.prefs.level),
                    Field::line("method", "压缩方法", ""),
                    Field::link("advanced", Button::Advanced),
                    preset_field(&self.prefs),
                    #[cfg(target_os = "linux")]
                    Field::check("background", "后台提交（F8 管理）", false),
                ];
                d.advanced = advanced_from_prefs(&self.prefs);
                self.push(d);
                self.changed();
            }
            Cmd::Preview => {
                if let Some(row) = b.row() {
                    let op = if let Some(a) = b.archive() {
                        Operation::PreviewEntry(a.clone(), row.id.clone())
                    } else {
                        Operation::PreviewDisk(self.current_dir().join(&row.id))
                    };
                    self.run(op)
                }
            }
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
                let mut d = Dialog::named(
                    Sheet::Settings,
                    "settings.title",
                    &[Button::Ok, Button::Close],
                );
                d.lines = vec![
                    "默认压缩格式、等级、冲突处理与预设在两个界面间共享。".into(),
                    Preferences::path().display().to_string(),
                ];

                d.lines
                    .push(format!("默认缓存目录 {}", default_cache_dir().display()));
                d.lines.push(self.rar_status());
                d.rar_pending = self.rar_pending.is_some();
                let mut policy = conflict_choice(self.prefs.conflict);
                if let Value::Option(choices, selected) = &mut policy.value {
                    choices.pop();
                    if *selected >= choices.len() {
                        *selected = 0;
                    }
                }
                d.fields = vec![
                    format_field(self.prefs.format),
                    level_field(self.prefs.format, self.prefs.level),
                    policy,
                    preset_field(&self.prefs),
                    Field::text("preset_name", "选中预设改名为", ""),
                    Field::check("delete_preset", "删除所选预设", false),
                    Field::text(
                        "recovery",
                        "默认恢复记录 %（RAR）",
                        self.prefs
                            .recovery_percent
                            .map(|v| v.to_string())
                            .unwrap_or_default(),
                    ),
                    Field::text(
                        "cache",
                        "默认缓存目录",
                        self.prefs
                            .cache_dir
                            .as_ref()
                            .map(|v| v.display().to_string())
                            .unwrap_or_default(),
                    ),
                    Field::text(
                        "rar",
                        "RAR 绝对路径（清空恢复自动，保存后重开复检）",
                        self.prefs
                            .rar_engine
                            .as_ref()
                            .map(|v| v.display().to_string())
                            .unwrap_or_default(),
                    ),
                    Field::check("solid", "默认固实压缩（RAR）", self.prefs.solid),
                    self.prefs.theme_field(self.terminal),
                    self.prefs.language_field(),
                ];
                self.push(d)
            }
            Cmd::Layout => {
                let mut d = Dialog::named(
                    Sheet::Layout,
                    "settings.layout",
                    &[Button::Ok, Button::Close],
                );
                let names = COLUMNS.map(Column::name);
                d.fields = vec![
                    Field::choice("sort", "排序列", names, self.prefs.sort.column as usize),
                    Field::check(
                        "reverse",
                        "降序排列（目录始终在前）",
                        self.prefs.sort.reverse,
                    ),
                    Field::choice("column", "要调整的列", names, 0),
                    Field::text("width", "宽度 6–128", self.prefs.widths[0].to_string()),
                    Field::text("offset", "水平偏移", self.horizontal.to_string()),
                ];
                for (i, name) in names.iter().enumerate().skip(1) {
                    d.fields.push(Field::check(
                        "visible",
                        &format!("显示 {name}"),
                        self.prefs.visible[i],
                    ))
                }
                self.push(d);
            }
            _ => (),
        }
    }
    pub(super) fn display_preview(&mut self, p: Preview) {
        let mut d = Dialog::new(Sheet::Preview, "纯文本", &[Button::Ok, Button::Copy]);
        d.title_message = Some(Message::new(
            "archive.preview",
            [
                ("name", Argument::Raw(p.name.to_string())),
                ("encoding", Argument::Raw(p.encoding.to_string())),
                (
                    "limit",
                    if p.truncated {
                        Argument::Text("nav.preview_part")
                    } else {
                        Argument::Raw(String::new())
                    },
                ),
            ],
        ));
        d.lines = wrap(&p.text, if self.terminal { 65 } else { 74 });
        d.copy_text = Some(p.text);
        if d.lines.is_empty() {
            d.lines.push("（空文件）".into())
        }
        self.push(d);
    }
    pub(super) fn refresh_form(&mut self) {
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
                .find(|v| old.is_some_and(|label| label == v.label()))
                .unwrap_or_default();
            set_level(d, format, level);
        }
        match &d.sheet {
            Sheet::Layout if focus == Some("column") => {
                d.set("width", self.prefs.widths[d.index("column")].to_string());
            }
            Sheet::BatchEdit if focus == Some("member") => self.populate_batch_edit(),
            Sheet::Add { .. } => {
                let preset_index = d.index("preset");
                if focus == Some("preset") && preset_index > 0 {
                    if let Some(preset) = self.prefs.presets.get(preset_index - 1).cloned() {
                        apply_preset(d, &preset);
                    }
                } else if matches!(focus, Some("format" | "level")) && preset_index != 0 {
                    set_choice(&mut d.fields, "preset", 0);
                }
                let (format, level) = format_and_level(d);
                if matches!(focus, Some("format" | "preset")) {
                    let mut name = PathBuf::from(d.get("name"));
                    if name.extension().is_some() && Format::for_path(&name).is_none() {
                        name.as_mut_os_string()
                            .push(format!(".{}", format.extension()));
                    } else {
                        name.set_extension(format.extension());
                    }
                    d.set("name", name.display().to_string())
                }
                if let Some(f) = d.fields.iter_mut().find(|v| v.id == "method") {
                    f.value = Value::Line(if format == Format::Zip && level != Level::Store {
                        "Deflate（未压小的条目可直接存储）".into()
                    } else {
                        method_label(format, level).into()
                    })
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
                if sources.len() > 3 {
                    names.push('…')
                }
                let opts = advanced_options(&d.advanced, format, level, &d.directory);
                let split = opts.as_ref().is_ok_and(|v| v.volume.is_some());
                let target = crate::request::create_destination(d, format);
                let validation = match (&target, &opts) {
                    (Ok(p), Ok(o)) => o.validate(p).err().map(|e| e.message),
                    (Err(e), _) | (_, Err(e)) => Some(e.message.clone()),
                };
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
                d.lines = vec![
                    format!("{} 个来源   {}", sources.len(), names),
                    match &target {
                        Ok(p) => format!("{}{}", p.display(), split_suffix),
                        Err(_) => "尚未确定输出路径".into(),
                    },
                    opts.as_ref()
                        .map(options_text)
                        .unwrap_or_else(|e| e.message.clone()),
                ];
                d.rar_pending = false;
                if let Some(note) = rar_note {
                    d.rar_pending = self.rar_pending.is_some();
                    d.lines.push(note);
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
                d.error = validation.unwrap_or_else(|| {
                    if occupied {
                        Language::Chinese.text("form.exists").into()
                    } else {
                        String::new()
                    }
                });
            }
            Sheet::Advanced => {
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
        let queue_manager = self.queue_manager_open
            && self
                .dialogs
                .last()
                .is_some_and(|d| matches!(d.sheet, Sheet::Tasks));
        if queue_manager && self.queue_task_action(b)? {
            return Ok(true);
        }
        let Some(d) = self.dialogs.last() else {
            return Ok(false);
        };
        match (&d.sheet, b) {
            (Sheet::Add { .. }, Button::SavePreset) => {
                let mut dialog = Dialog::named(
                    Sheet::SavePreset,
                    "settings.preset_save",
                    &[Button::Ok, Button::Close],
                );
                dialog.lines =
                    vec!["仅保存选项和加密意图，不保存口令或来源，不改变默认设置。".into()];
                dialog.fields = vec![
                    Field::text("name", "预设名称", ""),
                    Field::check("include_path", "同时保存输出目录", false),
                ];
                self.push(dialog)
            }
            (Sheet::SavePreset, Button::Ok) => {
                let name = preset_name(d.get("name"))?;
                let parent = &self.dialogs[self.dialogs.len() - 2];
                let (format, level) = format_and_level(parent);
                let options = advanced_options(&parent.advanced, format, level, &parent.directory)?;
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
                    name,
                    format,
                    level,
                    directory,
                    background: parent.index("background") == 1,
                    encrypted: options.password.is_some(),
                    dictionary: options.dictionary,
                    volume: options.volume,
                    encrypt_names: options.encrypt_names,
                    solid: options.solid,
                    recovery_percent: options.recovery_percent,
                    cache_dir: options.cache_dir,
                })?;
                prefs.save(SaveGroup::Presets)?;
                self.prefs = prefs;
                self.pop();
                let parent = self.dialogs.last_mut().unwrap();
                if let Some(field) = parent.fields.iter_mut().find(|f| f.id == "preset") {
                    *field = preset_field(&self.prefs);
                }
                self.message = "已另存预设，本次参数保持不变".into();
            }
            (Sheet::Add { .. }, Button::Advanced) => {
                let (format, level) = format_and_level(d);
                let mut adv = Dialog::named(
                    Sheet::Advanced,
                    "form.advanced",
                    &[Button::Ok, Button::Close],
                );
                adv.directory = d.directory.clone();
                adv.fields = d.advanced.clone();
                adv.browse_key = "cache";
                let caps = format.capabilities(level);
                let has_recovery = !adv.get("recovery").is_empty();
                let has_password = !adv.get("pass").is_empty();
                let unsupported = |name: &str| {
                    format == Format::Rar
                        && self.rar_probe.as_ref().is_some_and(|p| p[name] == false)
                };
                for field in &mut adv.fields {
                    field.disabled = match field.id {
                        "pass" if unsupported("password") && !has_password => {
                            Some("系统 rar 不支持加密内容")
                        }
                        "solid" if unsupported("solid") && field.index() == 0 => {
                            Some("系统 rar 不支持固实压缩")
                        }
                        "headers" if unsupported("encrypt_names") && field.index() == 0 => {
                            Some("系统 rar 不支持加密文件名")
                        }
                        "recovery" if unsupported("recovery_record") && !has_recovery => {
                            Some("系统 rar 不支持恢复记录")
                        }
                        "split" | "volume" | "unit"
                            if unsupported("volumes") && field.index() == 0 =>
                        {
                            Some("系统 rar 不支持分卷")
                        }
                        "dict" if !caps.dictionary && field.index() == 0 => {
                            Some(if format == Format::Rar {
                                "RAR 不支持自选字典"
                            } else {
                                "仅 7z LZMA2 可自选字典"
                            })
                        }
                        "split" if !caps.volumes && field.index() == 0 => {
                            Some("分卷需要 7z 或 RAR 格式")
                        }
                        "volume" | "unit" if !caps.volumes => Some("分卷需要 7z 或 RAR 格式"),
                        "headers" if !caps.header_encryption && field.index() == 0 => {
                            Some("加密文件名需要 7z 或 RAR 格式")
                        }
                        "solid" | "recovery" | "cache" | "cache_browse"
                            if format != Format::Rar =>
                        {
                            Some(match field.id {
                                "solid" => "固实压缩仅用于 RAR",
                                _ => "恢复记录与缓存仅用于 RAR",
                            })
                        }
                        _ => None,
                    };
                }
                if adv.fields[0].disabled.is_some() {
                    adv.tab(1);
                }
                let dictionary = if caps.dictionary {
                    "字典上限 4 KiB–128 MiB，实际字典可能缩小"
                } else {
                    "此方法不可自选字典"
                };
                let mut lines = vec![
                    format!(
                        "{}  ·  {}  ·  {dictionary}",
                        format.name(),
                        method_label(format, level)
                    ),
                    if format == Format::Rar {
                        "RAR：单卷至少 64 KiB，恢复记录留空关闭。固实压缩可能使单项提取变慢。"
                            .into()
                    } else if caps.volumes {
                        "分卷 1 KiB–1 TiB，首卷 .001。文件名加密后，浏览也要密码。".into()
                    } else {
                        "ZIP AES 密码限 99 个可打印 ASCII 字符。分卷和中文密码请选 7z。".into()
                    },
                    "密码留空代表不加密。密码不写入配置。".into(),
                ];
                if format == Format::Rar {
                    lines.push(self.rar_status());
                    adv.rar_pending = self.rar_pending.is_some();
                }
                adv.lines = lines;
                self.push(adv)
            }
            (Sheet::Advanced, Button::Ok) => {
                let parent = &self.dialogs[self.dialogs.len() - 2];
                let (format, level) = format_and_level(parent);
                advanced_options(&d.fields, format, level, &d.directory)?;
                let mut advanced = self.pop().unwrap();
                advanced
                    .fields
                    .iter_mut()
                    .filter(|f| f.id == "show")
                    .for_each(|f| f.value = Value::Check(false));
                let parent = self.dialogs.last_mut().unwrap();
                parent.advanced = advanced.fields;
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
                b @ (Button::Skip | Button::Rename | Button::Overwrite),
            ) => {
                let job = job.clone();
                let request = request.clone();
                let answer = match b {
                    Button::Skip => "skip",
                    Button::Rename => "rename",
                    _ => "overwrite",
                };
                self.queue_do("resolve", &job, &request, answer, None)?;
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
                confirm.lines = vec![
                    format!("任务 ID  {job}"),
                    "清除本任务及全部子项的记录和交付清单，保留源文件与成品。".into(),
                ];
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
            #[cfg(target_os = "linux")]
            (Sheet::Test { source }, Button::Ok) => {
                let source = source.clone();
                if d.index("background") == 1 {
                    let plan = queue::Plan::read(source, None)?;
                    let v = queue::submit(vec![plan], None, None)?;
                    self.pop();
                    self.show_submitted(&v);
                } else {
                    self.pop();
                    if let Some(arc) = self.browser.archive().cloned() {
                        self.run(Operation::Test(arc))
                    } else {
                        self.run(Operation::Read(source, Cmd::Test))
                    }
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
                if POLICIES.get(d.index("conflict")) == Some(&Conflict::Overwrite) =>
            {
                if !self.batch_ready() {
                    return Err(Error::invalid("请等待预览完成"));
                }
                let mut dialog = Dialog::named(
                    Sheet::BatchOverwrite,
                    "form.confirm_batch",
                    &[Button::Close, Button::Overwrite],
                );
                dialog.lines = vec![
                    "已勾选压缩包中的同名普通文件将被覆盖，不再逐个询问。".into(),
                    "不希望修改原件时，请返回改选自动改名或跳过。".into(),
                ];
                self.push(dialog);
                return Ok(true);
            }
            (Sheet::Batch { .. }, Button::Ok) | (Sheet::BatchOverwrite, Button::Overwrite) => {
                if matches!(d.sheet, Sheet::BatchOverwrite) {
                    self.pop();
                }
                let d = self.dialogs.last().unwrap();
                if !self.batch_ready() {
                    return Err(Error::invalid("批处理计划尚未生成完成，请稍候"));
                }
                let plans = self
                    .batch_plans()
                    .ok_or_else(|| Error::invalid("批处理计划不可用"))?;
                if plans.infos().is_empty() {
                    return Err(Error::invalid("请至少勾选一个压缩包"));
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
                    let value =
                        batch::submit_plans(&plans, None, pass.as_ref().map(|p| p.as_str()))?;
                    self.pop();
                    self.stop_batch();
                    self.show_submitted(&value);
                } else {
                    self.pop();
                    self.stop_batch();
                    self.start(Operation::Batch(plans), Control::default(), pass);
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
                    return Err(Error::invalid(self.rar_status()));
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
                if let Operation::Extract(archive, request) = &op
                    && request.conflict == Conflict::Overwrite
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
                        confirm.lines.extend([
                            "同名普通文件将被替换，本次任务不再逐个询问。".into(),
                            "如需保留旧文件，请返回并改选“逐项询问”或“自动改名”。".to_owned(),
                        ]);
                        self.push(confirm);
                        return Ok(true);
                    }
                    self.pop();
                }
                if background {
                    let value = match &op {
                        Operation::Create(output, sources, options) => batch::submit_create(
                            output.clone(),
                            sources.clone(),
                            options,
                            options.password.as_ref().map(|p| p.as_str()),
                        )?,
                        Operation::Extract(archive, request) => batch::submit_read(
                            archive.path.clone(),
                            request,
                            extract_pass.as_ref().map(|p| p.as_str()),
                        )?,
                        _ => return Err(Error::invalid("该操作不支持后台提交")),
                    };
                    let sheet = self.pop().unwrap();
                    if let Some((control, _)) = sheet.continuation {
                        control.finish(Phase::Completed);
                    }
                    self.show_submitted(&value);
                    return Ok(true);
                }
                let sheet = self.pop().unwrap();
                if matches!(sheet.sheet, Sheet::Add { .. }) {
                    self.run(op);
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
                confirm.lines.push(arc.path.display().to_string());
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
                    return Err(Error::invalid("删除请求已失效，请重新选择条目"));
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
                let mut prefs = self.prefs.clone();
                let selected_preset = d.index("preset");
                let new_name = d.get("preset_name").trim();
                let delete = d.index("delete_preset") == 1;
                if delete || !new_name.is_empty() {
                    if delete && !new_name.is_empty() {
                        return Err(Error::invalid("不能同时改名和删除预设"));
                    }
                    prefs.manage_preset(selected_preset, (!delete).then_some(new_name))?;
                    prefs.save(SaveGroup::Presets)?;
                    self.prefs = prefs;
                    self.pop();
                    self.message = "预设已更新，默认设置不变".into();
                    return Ok(true);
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
                            return Err(Error::invalid("恢复记录应为 1 至 100 的整数"));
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
                } else {
                    prefs.recovery_percent = None;
                    prefs.cache_dir = None;
                    prefs.solid = false;
                }
                let rar_text = d.get("rar").trim();
                prefs.rar_engine = if rar_text.is_empty() {
                    None
                } else {
                    let raw = PathBuf::from(expand_path_text(rar_text));
                    if !raw.is_absolute() {
                        self.dialogs.last_mut().unwrap().invalid_field = Some("rar");
                        return Err(Error::invalid("请选择官方 rar 的绝对路径"));
                    }
                    Some(normal(&raw)?)
                };
                let theme = ThemeChoice::ALL[d.index("theme")];
                let language = Language::ALL[d.index("language")];
                self.apply_appearance(theme, language).map_err(|e| {
                    let lang = language.current();
                    Error::new(
                        e.code,
                        format!("{} · {}", lang.text("session_only"), lang.diagnostic(&e)),
                    )
                })?;
                prefs.language = language;
                *prefs.theme_mut(self.terminal) = theme;
                prefs.save(SaveGroup::Business)?;
                let changed = self.prefs.rar_engine != prefs.rar_engine;
                self.prefs = prefs;
                if changed {
                    self.reset_rar();
                }
                if self.rar_pending.is_none() {
                    self.spawn_rar(|c| rar::probe_snapshot(c, true));
                }
                self.pop();
                self.message = "已保存设置".into()
            }
            (Sheet::Layout, Button::Ok) => {
                let mut prefs = self.prefs.clone();
                prefs.resized[d.index("column")] = true;
                prefs.widths[d.index("column")] = d
                    .get("width")
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (6..=128).contains(n))
                    .ok_or_else(|| Error::invalid("列宽应为 6 至 128 的整数"))?;
                let offset = d
                    .get("offset")
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n <= 768)
                    .ok_or_else(|| Error::invalid("水平偏移应为 0 至 768 的整数"))?;
                prefs.sort = Sort {
                    column: COLUMNS[d.index("sort")],
                    reverse: d.index("reverse") == 1,
                };
                for (i, field) in d.fields.iter().skip(5).enumerate() {
                    prefs.visible[i + 1] = field.index() == 1;
                }
                prefs.save(SaveGroup::Layout)?;
                self.prefs = prefs;
                self.pop();
                self.navigate(self.browser.view.location.clone(), Travel::Refresh, None);
                self.horizontal = offset;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl Ui {
    fn show_submitted(&mut self, value: &serde_json::Value) {
        let id = batch::job_id(value).unwrap_or_default();
        self.queue_started = true;
        self.queue_open_tasks();
        self.message = format!("已提交后台任务 #{id}  ·  F8 管理");
    }
    pub(crate) fn reset_rar(&mut self) {
        if let Some((control, _)) = self.rar_pending.take() {
            control.cancel();
        }
        self.rar_identity = None;
        self.rar_probe = None;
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
        self.spawn_rar(|c| rar::probe_snapshot(c, false));
    }
    pub(crate) fn spawn_rar(&mut self, probe: impl FnOnce(&Control) -> RarReply + Send + 'static) {
        let control = Control::default();
        let worker = control.clone();
        let (tx, rx) = mpsc::channel();
        self.rar_identity = None;
        self.rar_probe = None;
        self.rar_pending = Some((control, rx));
        self.readers.push(std::thread::spawn(move || {
            let _ = tx.send(probe(&worker));
        }));
    }
    pub(crate) fn poll_rar(&mut self) {
        let Some((_, rx)) = &self.rar_pending else {
            return;
        };
        let (result, identity) = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => (
                serde_json::json!({"available":false,"message":"RAR 检测线程异常退出"}),
                None,
            ),
        };
        self.rar_pending = None;
        self.rar_checked = Some(Instant::now());
        let text = engine_probe_text(&result);
        self.rar_identity = identity;
        self.rar_probe = Some(result);
        self.dirty = true;

        for d in &mut self.dialogs {
            if std::mem::take(&mut d.rar_pending)
                && let Some(line) = d.lines.last_mut()
            {
                line.clone_from(&text);
            }
        }
    }
    pub(crate) fn rar_status(&mut self) -> String {
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.request_rar();
            let Some(value) = &self.rar_probe else {
                return "RAR 引擎检测中…".into();
            };
            engine_probe_text(value)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            "RAR 建包仅支持在 Linux / Windows 上使用已安装的 rar 引擎。".into()
        }
    }
}
#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn engine_probe_text(value: &serde_json::Value) -> String {
    if let Some(s) = value.as_str() {
        return format!("RAR 引擎：{s}");
    }
    if let Some(obj) = value.as_object() {
        let path = obj
            .get("path")
            .or_else(|| obj.get("exe"))
            .or_else(|| obj.get("binary"))
            .and_then(|v| v.as_str());
        let version = obj
            .get("version")
            .or_else(|| obj.get("detail"))
            .and_then(|v| v.as_str());
        let available = obj
            .get("available")
            .or_else(|| obj.get("ok"))
            .and_then(|v| v.as_bool());
        let message = obj
            .get("message")
            .or_else(|| obj.get("error"))
            .or_else(|| obj.get("reason"))
            .and_then(|v| v.as_str());

        let mut parts = Vec::new();
        match available {
            Some(true) => parts.push("RAR 引擎可用".to_owned()),
            Some(false) => parts.push("RAR 引擎不可用".to_owned()),
            None => {}
        }
        if let Some(source) = obj.get("source").and_then(serde_json::Value::as_str) {
            parts.push(source.to_owned());
        }
        if let Some(v) = version {
            parts.push(v.to_owned());
        }
        if let Some(p) = path {
            parts.push(p.to_owned());
        }
        if let Some(m) = message {
            parts.push(m.to_owned());
        }
        if !parts.is_empty() {
            return parts.join("  ·  ");
        }
    }
    format!("RAR 引擎：{}", value)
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
    let mut lines = wrap(&arc.path.display().to_string(), width);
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
    c.stage("生成删除清单", Some(n as u64))?;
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
    for (row, message) in &messages {
        d.lines[*row] = message.render(Language::Chinese);
    }
    d.messages = messages;
    Ok(d)
}
