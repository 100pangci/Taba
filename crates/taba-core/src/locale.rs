//! Presentation only. Never pass a localized value to the engine or JSON writer.
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::LazyLock};

type Catalog = HashMap<String, String>;
static ZH: LazyLock<Catalog> =
    LazyLock::new(|| serde_json::from_str(include_str!("../resources/i18n/zh-CN.json")).unwrap());

/// Keep serialized names, the settings list and the included assets together.
/// The original catalog also supplies the fallback for partial translations.
macro_rules! languages {
    ($($variant:ident => ($tag:literal, $native:literal)),+ $(,)?) => {
        #[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Language {
            #[serde(rename = "zh-CN", alias = "zh-Hans")]
            Chinese,
            $(#[serde(rename = $tag)] $variant,)+
            #[default]
            #[serde(other, rename = "system")]
            System,
        }
        impl Language {
            pub const ALL: &'static [Self] = &[Self::System, Self::Chinese, $(Self::$variant),+];
            pub fn name(self) -> &'static str {
                match self {
                    Self::System => "跟随系统",
                    Self::Chinese => "简体中文",
                    $(Self::$variant => $native,)+
                }
            }
            pub fn tag(self) -> &'static str {
                match self {
                    Self::System => self.current().tag(),
                    Self::Chinese => "zh-CN",
                    $(Self::$variant => $tag,)+
                }
            }
            fn catalog(self) -> &'static Catalog {
                match self {
                    Self::System => self.current().catalog(),
                    Self::Chinese => &ZH,
                    $(Self::$variant => {
                        static CATALOG: LazyLock<Catalog> = LazyLock::new(||
                            serde_json::from_str(include_str!(concat!("../resources/i18n/", $tag, ".json"))).unwrap()
                        );
                        &CATALOG
                    },)+
                }
            }
        }
    };
}
languages! {
    English => ("en", "English"),
}

fn lookup<'a>(catalog: &'a Catalog, id: &'a str) -> &'a str {
    catalog
        .get(id)
        .or_else(|| ZH.get(id))
        .map_or(id, String::as_str)
}

#[cfg(windows)]
fn platform_locale() -> String {
    let mut name = [0u16; 85];
    // SAFETY: the buffer contains the indicated number of UTF-16 units. The
    // reported length includes the trailing NUL on success and is zero on error.
    let n = unsafe {
        windows_sys::Win32::Globalization::GetUserDefaultLocaleName(
            name.as_mut_ptr(),
            name.len() as i32,
        )
    };
    String::from_utf16_lossy(&name[..(n as usize).saturating_sub(1)])
}
#[cfg(not(windows))]
fn platform_locale() -> String {
    String::new()
}
static LEGACY: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    ZH.iter()
        .filter(|(id, text)| {
            !id.starts_with("cli.") && !id.starts_with("compact.") && !text.contains('{')
        })
        .map(|(id, value)| (value.as_str(), id.as_str()))
        .collect()
});
impl Language {
    pub fn resolve(self, locale: &str) -> Self {
        if self != Self::System {
            return self;
        }
        let tag = locale
            .split(['.', '@'])
            .next()
            .unwrap_or_default()
            .replace('_', "-");
        let base = tag.split('-').next().unwrap_or_default();
        let available = &Self::ALL[1..];
        available
            .iter()
            .find(|lang| lang.tag().eq_ignore_ascii_case(&tag))
            .or_else(|| {
                available
                    .iter()
                    .find(|lang| lang.tag().eq_ignore_ascii_case(base))
            })
            .copied()
            .unwrap_or(Self::Chinese)
    }
    pub fn current(self) -> Self {
        if self != Self::System {
            return self;
        }
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|k| std::env::var(k).ok().filter(|s| !s.is_empty()))
            .unwrap_or_else(platform_locale);
        self.resolve(&locale)
    }
    pub fn cli() -> Self {
        crate::rar::settings()
            .and_then(|v| serde_json::from_value::<Self>(v["language"].clone()).ok())
            .unwrap_or_default()
            .current()
    }
    pub fn text(self, id: &str) -> &str {
        lookup(self.catalog(), id)
    }
    /// Bridge for existing static labels. Never apply to editable fields or paths.
    pub fn label(self, source: &str) -> &str {
        if self != Self::Chinese
            && let Some(id) = LEGACY.get(source)
        {
            return self.text(id);
        }
        source
    }
    pub fn format(self, id: &str, args: &[(&str, &str)]) -> String {
        let mut out = String::new();
        let mut rest = self.text(id);
        while let Some((before, tail)) = rest.split_once('{')
            && let Some((key, after)) = tail.split_once('}')
        {
            out.push_str(before);
            if let Some((_, value)) = args.iter().find(|(k, _)| *k == key) {
                out.push_str(value);
            } else {
                out.push('{');
                out.push_str(key);
                out.push('}');
            }
            rest = after;
        }
        out.push_str(rest);
        out
    }
    /// Clap help contains only static documentation. User input and JSON
    /// diagnostics never pass through this adapter.
    pub fn help(self, mut text: String) -> String {
        if self != Self::Chinese {
            let mut entries = ZH
                .iter()
                .filter(|(id, _)| id.starts_with("cli."))
                .collect::<Vec<_>>();
            entries.sort_by_key(|(_, s)| std::cmp::Reverse(s.len()));
            for (id, source) in entries {
                text = text.replace(source, self.text(id));
            }
        }
        text
    }
    /// Read the fixed portions of pre-existing diagnostics at presentation
    /// time. Preserve paths, engine output, JSON and stored job records.
    pub fn detail(self, message: &str) -> String {
        if self == Self::Chinese {
            return message.to_owned();
        }
        if let Some(&id) = LEGACY.get(message) {
            return self.text(id).to_owned();
        }
        for id in [
            "error.extension",
            "error.format",
            "error.save_as",
            "error.space",
            "error.compound",
            "error.duplicate",
            "error.create_format",
            "error.read_format",
            "error.invalid_name",
            "error.pending",
            "error.record",
            "error.stopped",
            "error.retained",
            "batch.limit_archives",
            "batch.limit_volumes",
            "batch.limit_input",
            "batch.limit_entries",
            "batch.limit_size",
            "batch.limit_targets",
        ] {
            if let Some(value) = self.legacy_template(id, message) {
                return value;
            }
        }
        if let Some((error, index)) = message
            .strip_suffix(')')
            .and_then(|s| s.rsplit_once(" (条目 #"))
            && index.parse::<u32>().is_ok()
            && LEGACY.contains_key(error)
        {
            return self.format(
                "error.indexed",
                &[("error", self.label(error)), ("index", index)],
            );
        }
        if let Some(option) = message
            .strip_prefix("当前 rar 未提供")
            .and_then(|s| s.strip_suffix("选项"))
        {
            return self.format("rar.missing_option", &[("option", self.label(option))]);
        }
        if let Some((source, rest)) = message.split_once(" 指定路径不可用（")
            && matches!(source, "设置" | "TABA_RAR")
            && let Some((path, error)) = rest
                .strip_suffix("。清空设置或移除 TABA_RAR 恢复自动探测")
                .and_then(|s| s.rsplit_once("）。"))
        {
            return self.format(
                "rar.path_invalid",
                &[
                    ("source", self.label(source)),
                    ("path", path),
                    ("error", self.label(error).trim_end_matches('.')),
                ],
            );
        }
        if let Some((path, rest)) = message
            .strip_suffix("，请检查安装或清空路径恢复自动探测")
            .and_then(|s| s.rsplit_once(" ("))
            && let Some((source, error)) = rest.split_once(")：")
            && matches!(source, "设置" | "TABA_RAR" | "PATH" | "系统目录")
        {
            return self.format(
                "rar.path_issue",
                &[
                    ("source", self.label(source)),
                    ("path", path),
                    ("error", self.label(error).trim_end_matches('.')),
                ],
            );
        }
        message.to_string()
    }
    // Only for known legacy forms with a literal prefix and one or two
    // opaque fields. Never substitute into an already interpolated string.
    fn legacy_template(self, id: &str, message: &str) -> Option<String> {
        let (prefix, rest) = Self::Chinese.text(id).split_once('{')?;
        let body = message.strip_prefix(prefix)?;
        let (first, end) = rest.split_once('}')?;
        if let Some((separator, tail)) = end.split_once('{') {
            let (second, suffix) = tail.split_once('}')?;
            let (a, b) = body.strip_suffix(suffix)?.split_once(separator)?;
            Some(self.format(id, &[(first, a), (second, b)]))
        } else {
            Some(self.format(id, &[(first, body.strip_suffix(end)?)]))
        }
    }

    pub fn diagnostic(self, e: &crate::Error) -> String {
        if self == Self::Chinese {
            return e.to_string();
        }
        let description = self.detail(&e.message);
        let mut text = if description == e.message
            && description.chars().any(|c| ('一'..='鿿').contains(&c))
        {
            format!(
                "{} · {}",
                self.text(&format!("code.{:?}", e.code)),
                description
            )
        } else {
            description
        };
        if let Some(path) = &e.path {
            text.push_str(" · ");
            text.push_str(path);
        }
        text
    }
    pub fn count(self, id: &str, n: usize) -> String {
        let form = if n == 1 { "one" } else { "other" };
        self.format(&format!("{id}.{form}"), &[("count", &n.to_string())])
    }
}

#[test]
fn resolves_locales_and_preserves_parameters() {
    use Language::*;
    for s in ["zh_CN.UTF-8", "zh-Hans", "xx"] {
        assert_eq!(System.resolve(s), Chinese);
    }
    for s in ["en_US", "en-GB"] {
        assert_eq!(System.resolve(s), English);
        assert_eq!(Chinese.resolve(s), Chinese);
    }
    assert_eq!(English.count("files", 1), "1 file");
    assert_eq!(English.count("files", 3), "3 files");
    assert_eq!(
        English.format("scope", &[("name", "{count}"), ("count", "2")]),
        "{count} (2)"
    );
}

#[test]
fn registration_round_trips_and_partial_catalog_falls_back_per_message() {
    for &lang in Language::ALL {
        let saved = serde_json::to_string(&lang).unwrap();
        assert_eq!(serde_json::from_str::<Language>(&saved).unwrap(), lang);
        if lang != Language::System {
            assert_eq!(Language::System.resolve(lang.tag()), lang);
        }
    }
    let fixture: Catalog = serde_json::from_str(r#"{"cmd.Add":"Ajouter"}"#).unwrap();
    assert_eq!(lookup(&fixture, "cmd.Add"), "Ajouter");
    assert_eq!(
        lookup(&fixture, "cmd.Test"),
        Language::Chinese.text("cmd.Test")
    );
    assert_eq!(lookup(&fixture, "unknown.key"), "unknown.key");
}

#[test]
fn diagnostic_templates_keep_opaque_data_and_protocol_values() {
    use Language::*;
    let cases = [
        (
            "扩展名应为 .zip，请修改文件名",
            "Change the file name to end in .zip.",
        ),
        (
            "请使用缺卷原名 {path}设置.part02.rar 另存",
            "Save another copy under the original missing volume name {path}设置.part02.rar.",
        ),
        (
            "空间不足，至少需要 500 MiB，可用 2 B",
            "Not enough space. At least 500 MiB needed, 2 B available.",
        ),
        (
            "批次总条目 4 超过上限 3",
            "Entry count 4 exceeds the batch limit of 3.",
        ),
        ("origin · 设置", "origin · 设置"),
    ];
    for (base, translated) in cases {
        let error = crate::Error::invalid(base).at("设置.zip");
        let protocol = serde_json::to_value(&error).unwrap();
        assert_eq!(English.detail(base), translated);
        assert_eq!(Chinese.diagnostic(&error), format!("{base} · 设置.zip"));
        assert_eq!(serde_json::to_value(error).unwrap(), protocol);
    }
    let indexed = English.detail("目标空间不足 (条目 #41)");
    assert!(indexed.ends_with("(entry #41)"));
    let probe = English.detail(
        "设置 指定路径不可用（/设置/rar）。RAR 探测超时。清空设置或移除 TABA_RAR 恢复自动探测",
    );
    assert!(probe.contains("(/设置/rar)") && probe.contains("detection timed out"));
}
