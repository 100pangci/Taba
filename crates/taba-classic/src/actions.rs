use crate::interaction::{POLICIES, conflict_choice};
use crate::*;
use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const FORMATS: [Format; 2] = [Format::Zip, Format::Seven];
const LEVELS: [Level; 4] = [Level::Store, Level::Fast, Level::Normal, Level::Max];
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
        usize::from(v == Format::Seven),
    )
}
fn level_field(v: Level) -> Field {
    Field::choice(
        "level",
        "压缩等级",
        LEVELS.map(Level::label),
        LEVELS.iter().position(|&l| l == v).unwrap_or(2),
    )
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
    ]
}
pub(super) fn advanced_options(
    fields: &[Field],
    format: Format,
    level: Level,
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
    let volume = match index("split") {
        0 => None,
        4 => Some(parse_size(&format!(
            "{}{}",
            get("volume"),
            UNITS[index("unit")]
        ))?),
        i => Some(parse_size(SPLITS[i])?),
    };
    let dictionary = match index("dict") {
        0 => None,
        i => Some(parse_size(DICT[i])?),
    };
    let opts = CreateOptions {
        format,
        level,
        dictionary,
        volume,
        password: (!pass.is_empty()).then(|| Secret::new(pass.into())),
        encrypt_names: index("headers") == 1,
    };
    opts.validate(Path::new(&format!("archive.{}", format.extension())))?;
    Ok(opts)
}
pub(super) fn format_and_level(d: &Dialog) -> (Format, Level) {
    (FORMATS[d.index("format")], LEVELS[d.index("level")])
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
pub(super) fn options_text(opts: &CreateOptions) -> String {
    format!(
        "{}  ·  字典上限 {}  ·  分卷 {}  ·  {}",
        opts.level.method(opts.format),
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
    )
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
                let mut d = Dialog::new(
                    Sheet::Add { sources },
                    "添加到新压缩包",
                    &[Button::Ok, Button::Close],
                );
                d.fields = vec![
                    Field::text("name", "文件名", name),
                    Field::text("path", "保存位置", dir.display().to_string()),
                    Field::link("browse", Button::Browse),
                    format_field(self.prefs.format),
                    level_field(self.prefs.level),
                    Field::line("method", "压缩方法", ""),
                    Field::link("advanced", Button::Advanced),
                ];
                d.advanced = advanced();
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
                let mut d = Dialog::new(
                    Sheet::Settings,
                    "设置 · 便携偏好",
                    &[Button::Ok, Button::Close],
                );
                d.lines = vec![
                    "默认压缩格式、等级与冲突处理在两个界面间共享。".into(),
                    Preferences::path().display().to_string(),
                ];
                let mut policy = conflict_choice(self.prefs.conflict);
                if let Value::Option(choices, selected) = &mut policy.value {
                    choices.pop();
                    if *selected >= choices.len() {
                        *selected = 0;
                    }
                }
                d.fields = vec![
                    format_field(self.prefs.format),
                    level_field(self.prefs.level),
                    policy,
                ];
                self.push(d)
            }
            Cmd::Layout => {
                let mut d = Dialog::new(Sheet::Layout, "显示与排序", &[Button::Ok, Button::Close]);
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
        let mut d = Dialog::new(
            Sheet::Preview,
            format!(
                "纯文本 · {}   {}{}",
                p.name,
                p.encoding,
                if p.truncated {
                    "（仅前 256 KiB）"
                } else {
                    ""
                }
            ),
            &[Button::Ok, Button::Copy],
        );
        d.lines = wrap(&p.text, if self.terminal { 65 } else { 74 });
        d.copy_text = Some(p.text);
        if d.lines.is_empty() {
            d.lines.push("（空文件）".into())
        }
        self.push(d);
    }
    pub(super) fn refresh_form(&mut self) {
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        if d.show {
            d.reveal_until
                .get_or_insert_with(|| Instant::now() + Duration::from_secs(10));
        } else {
            d.reveal_until = None;
        }
        let focus = d.fields.get(d.focus).map(|v| v.id);
        match &d.sheet {
            Sheet::Layout if focus == Some("column") => {
                d.set("width", self.prefs.widths[d.index("column")].to_string());
            }
            Sheet::Add { .. } => {
                let (format, level) = format_and_level(d);
                if focus == Some("format") {
                    let mut name = PathBuf::from(d.get("name"));
                    name.set_extension(format.extension());
                    d.set("name", name.display().to_string())
                }
                if let Some(f) = d.fields.iter_mut().find(|v| v.id == "method") {
                    f.value = Value::Line(if format == Format::Zip && level != Level::Store {
                        "Deflate（未压小的条目可直接存储）".into()
                    } else {
                        level.method(format).into()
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
                let opts = advanced_options(&d.advanced, format, level);
                let split = opts.as_ref().is_ok_and(|v| v.volume.is_some());
                let target = crate::request::create_destination(d, format);
                let validation = match (&target, &opts) {
                    (Ok(p), Ok(o)) => o.validate(p).err().map(|e| e.message),
                    (Err(e), _) | (_, Err(e)) => Some(e.message.clone()),
                };
                d.lines = vec![
                    format!("{} 个来源   {}", sources.len(), names),
                    match target {
                        Ok(p) => {
                            format!("{}{}", p.display(), if split { ".001、.002…" } else { "" })
                        }
                        Err(_) => "尚未确定输出路径".into(),
                    },
                    opts.as_ref()
                        .map(options_text)
                        .unwrap_or_else(|e| e.message.clone()),
                ];
                d.error = validation.unwrap_or_default();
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
        let Some(d) = self.dialogs.last() else {
            return Ok(false);
        };
        match (&d.sheet, b) {
            (Sheet::Add { .. }, Button::Advanced) => {
                let (format, level) = format_and_level(d);
                let mut adv = Dialog::new(
                    Sheet::Advanced,
                    "字典、分卷与密码",
                    &[Button::Ok, Button::Close],
                );
                adv.fields = d.advanced.clone();
                let caps = format.capabilities(level);
                for field in &mut adv.fields {
                    field.disabled = match field.id {
                        "dict" if !caps.dictionary && field.index() == 0 => {
                            Some("仅 7z LZMA2 可自选字典")
                        }
                        "split" if !caps.volumes && field.index() == 0 => Some("分卷需要 7z 格式"),
                        "volume" | "unit" if !caps.volumes => Some("分卷需要 7z 格式"),
                        "headers" if !caps.header_encryption && field.index() == 0 => {
                            Some("加密文件名需要 7z 格式")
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
                adv.lines = vec![
                    format!(
                        "{}  ·  {}  ·  {dictionary}",
                        format.name(),
                        level.method(format)
                    ),
                    if caps.volumes {
                        "分卷 1 KiB–1 TiB，首卷 .001。文件名加密后，浏览也要密码。".into()
                    } else {
                        "ZIP AES 密码限 99 个可打印 ASCII 字符。分卷和中文密码请选 7z。".into()
                    },
                    "密码留空代表不加密。密码不写入配置。".into(),
                ];
                self.push(adv)
            }
            (Sheet::Advanced, Button::Ok) => {
                let parent = &self.dialogs[self.dialogs.len() - 2];
                let (format, level) = format_and_level(parent);
                advanced_options(&d.fields, format, level)?;
                let mut advanced = self.pop().unwrap();
                advanced
                    .fields
                    .iter_mut()
                    .filter(|f| f.id == "show")
                    .for_each(|f| f.value = Value::Check(false));
                let parent = self.dialogs.last_mut().unwrap();
                parent.advanced = advanced.fields;
                parent.focus_button(Button::Ok);
                self.changed()
            }
            (Sheet::Add { .. } | Sheet::Extract { .. }, Button::Ok)
            | (Sheet::ConfirmOverwrite, Button::Overwrite) => {
                let op = self.form_operation()?;
                if let Operation::Extract(archive, request) = &op
                    && request.conflict == Conflict::Overwrite
                {
                    if !matches!(d.sheet, Sheet::ConfirmOverwrite) {
                        let mut confirm = Dialog::new(
                            Sheet::ConfirmOverwrite,
                            "确认覆盖同名文件",
                            &[Button::Close, Button::Overwrite],
                        );
                        confirm.lines = vec![
                            archive.path.display().to_string(),
                            format!("目的地  {}", request.dest.display()),
                            "同名普通文件将被替换，本次任务不再逐个询问。".into(),
                            "如需保留旧文件，请返回并改选“逐项询问”或“自动改名”。".into(),
                        ];
                        self.push(confirm);
                        return Ok(true);
                    }
                    self.pop();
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
                let mut confirm = Dialog::new(
                    Sheet::Confirm,
                    "再次确认删除",
                    &[Button::Close, Button::Confirm],
                );
                confirm.lines = vec![
                    format!(
                        "确认移除 {} 个条目？成功后将替换原压缩包。",
                        req.indices.len()
                    ),
                    arc.path.display().to_string(),
                ];
                self.push(confirm)
            }
            (Sheet::Confirm, Button::Confirm) => {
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
                (prefs.format, prefs.level) = format_and_level(d);
                prefs.conflict = POLICIES[d.index("conflict")];
                prefs.save(SaveGroup::Business)?;
                self.prefs = prefs;
                self.pop();
                self.message = "已保存便携设置".into()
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
    lines.extend(wrap(
        &format!(
            "勾选 {} 项  ·  含目录后代共 {n} 项，磁盘源文件不变。",
            req.selection.entries.len()
        ),
        width,
    ));
    if n > 5 {
        lines.push(format!("清单共 {n} 项，默认显示前 5 项。"));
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
    let mut d = Dialog::new(
        Sheet::Delete {
            arc,
            req,
            summary: lines.len(),
            hidden,
        },
        "从压缩包移除所选条目",
        &buttons,
    );
    d.lines = lines;
    Ok(d)
}
