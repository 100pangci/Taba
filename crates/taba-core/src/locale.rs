//! Presentation only. Never pass a localized value to the engine or JSON writer.
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::LazyLock};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Language {
    #[serde(rename = "zh-CN", alias = "zh-Hans")]
    Chinese,
    #[serde(rename = "en")]
    English,
    #[default]
    #[serde(other)]
    System,
}
type Catalog = HashMap<String, String>;
static ZH: LazyLock<Catalog> =
    LazyLock::new(|| serde_json::from_str(include_str!("../resources/i18n/zh-CN.json")).unwrap());
static EN: LazyLock<Catalog> =
    LazyLock::new(|| serde_json::from_str(include_str!("../resources/i18n/en.json")).unwrap());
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
        if locale
            .split(['_', '-', '.', '@'])
            .next()
            .is_some_and(|v| v.eq_ignore_ascii_case("en"))
        {
            Self::English
        } else {
            Self::Chinese
        }
    }
    pub fn current(self) -> Self {
        if self != Self::System {
            return self;
        }
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|k| std::env::var(k).ok().filter(|s| !s.is_empty()))
            .unwrap_or_default();
        self.resolve(&locale)
    }
    pub fn cli() -> Self {
        crate::rar::settings()
            .and_then(|v| serde_json::from_value::<Self>(v["language"].clone()).ok())
            .unwrap_or_default()
            .current()
    }
    pub fn text(self, id: &str) -> &str {
        let catalog = if self == Self::English { &*EN } else { &*ZH };
        catalog
            .get(id)
            .or_else(|| ZH.get(id))
            .map_or(id, String::as_str)
    }
    /// Bridge for existing static labels. Never apply to editable fields or paths.
    pub fn label(self, source: &str) -> &str {
        if self == Self::English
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
        if self == Self::English {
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
    pub fn diagnostic(self, e: &crate::Error) -> String {
        if self != Self::English {
            return e.to_string();
        }
        let description = self.label(&e.message);
        let mut text = if description == e.message
            && description.chars().any(|c| ('一'..='鿿').contains(&c))
        {
            format!(
                "{} · {}",
                self.text(&format!("code.{:?}", e.code)),
                description
            )
        } else {
            description.to_owned()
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
