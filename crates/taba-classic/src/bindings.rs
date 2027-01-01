//! Only store overrides. An empty override explicitly clears every alias.
use crate::*;
use std::collections::BTreeMap;

#[derive(Default, Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Bindings(BTreeMap<String, String>);

impl Cmd {
    pub(crate) fn configurable(self) -> bool {
        !matches!(
            self,
            Self::Exit
                | Self::CopyFiles
                | Self::PasteFiles
                | Self::CutFiles
                | Self::Select
                | Self::Actions
        )
    }
}
impl Bindings {
    fn matches(&self, cmd: Cmd, key: &str) -> bool {
        self.0.get(cmd.id()).map_or_else(
            || cmd.keys().contains(&key),
            |value| !value.is_empty() && value == key,
        )
    }
    pub(crate) fn valid(&self) -> bool {
        self.0.iter().all(|(id, key)| {
            let Some(&cmd) = COMMANDS.iter().find(|c| c.id() == id && c.configurable()) else {
                return false;
            };
            if key.is_empty() {
                return true;
            }
            let function = matches!(
                key.as_str(),
                "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f11" | "f12"
            );
            let modified = key
                .strip_prefix("alt-")
                .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_lowercase() && s != "c");
            (function || modified)
                && (!matches!(cmd, Cmd::CycleTheme | Cmd::CycleLanguage)
                    || matches!(key.as_str(), "f11" | "f12"))
                && !COMMANDS
                    .iter()
                    .any(|&other| other != cmd && self.matches(other, key))
        })
    }
    fn update(&mut self, cmd: Cmd, key: Option<String>) -> Result<()> {
        let mut next = self.clone();
        if let Some(key) = key {
            next.0.insert(cmd.id().into(), key);
        } else {
            next.0.remove(cmd.id());
        }
        if !next.valid() {
            return Err(Error::option("key.conflict"));
        }
        *self = next;
        Ok(())
    }
    pub(crate) fn change(&mut self, cmd: Cmd, key: &str) -> Result<()> {
        self.update(cmd, Some(key.trim().to_ascii_lowercase().replace('+', "-")))
    }
    pub(crate) fn restore(&mut self, cmd: Cmd) -> Result<()> {
        self.update(cmd, None)
    }
}
impl Ui {
    pub fn shortcut(&self, cmd: Cmd) -> String {
        self.prefs.bindings.0.get(cmd.id()).map_or_else(
            || cmd.displayed_keys(self.terminal),
            |key| command::chord_label(key),
        )
    }
    pub(crate) fn bound(&self, cmd: Cmd, key: &str) -> bool {
        self.prefs.bindings.matches(cmd, key)
    }
    pub(crate) fn custom_key(&self, cmd: Cmd) -> bool {
        self.prefs.bindings.0.contains_key(cmd.id())
    }
}

impl Bindings {
    pub(crate) fn hint(&self, id: &'static str) -> Message {
        let key = |cmd: Cmd| {
            let label = self
                .0
                .get(cmd.id())
                .map_or_else(|| cmd.displayed_keys(false), |k| command::chord_label(k));
            if label.is_empty() {
                Argument::Text(cmd.message_id())
            } else {
                Argument::Raw(label)
            }
        };
        match id {
            "help.appearance" => Message::new(
                id,
                [
                    ("theme", key(Cmd::CycleTheme)),
                    ("language", key(Cmd::CycleLanguage)),
                ],
            ),
            "theme.label" | "settings.theme_hint" => {
                Message::new(id, [("theme", key(Cmd::CycleTheme))])
            }
            "language.label" | "settings.language_hint" => {
                Message::new(id, [("language", key(Cmd::CycleLanguage))])
            }
            "help.extract" | "transfer.batch_hint" => {
                Message::new(id, [("extract", key(Cmd::Extract))])
            }
            "queue.manager" | "nav.taskkey" | "form.bg" | "task.test" | "help.jobs" => {
                Message::new(id, [("tasks", key(Cmd::Tasks))])
            }
            _ => Message::text(id),
        }
    }
}
