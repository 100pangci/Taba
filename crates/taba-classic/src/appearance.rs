use crate::*;

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    Light,
    Dark,
    #[default]
    #[serde(other)]
    System,
}
impl ThemeChoice {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];
    pub fn dark(self, system_dark: bool) -> bool {
        match self {
            Self::Dark => true,
            Self::Light => false,
            Self::System => system_dark,
        }
    }
}
pub(crate) const LANGUAGES: [Language; 3] =
    [Language::System, Language::Chinese, Language::English];
fn index<T: PartialEq>(values: &[T], value: T) -> usize {
    values.iter().position(|v| *v == value).unwrap_or(0)
}
impl Preferences {
    pub fn theme_for(&self, terminal: bool) -> ThemeChoice {
        if terminal {
            self.terminal_theme
        } else {
            self.theme
        }
    }
    pub(crate) fn theme_mut(&mut self, terminal: bool) -> &mut ThemeChoice {
        if terminal {
            &mut self.terminal_theme
        } else {
            &mut self.theme
        }
    }
    pub(crate) fn theme_field(&self, terminal: bool) -> Field {
        Field::choice(
            "theme",
            "外观 · F11",
            [
                if terminal {
                    "终端默认"
                } else {
                    "跟随系统"
                },
                "浅色",
                "深色",
            ],
            index(&ThemeChoice::ALL, self.theme_for(terminal)),
        )
    }
    pub(crate) fn language_field(&self) -> Field {
        Field::choice(
            "language",
            "语言 · F12",
            ["跟随系统", "简体中文", "English"],
            index(&LANGUAGES, self.language),
        )
    }
}
impl Ui {
    pub(crate) fn apply_appearance(
        &mut self,
        theme: ThemeChoice,
        language: Language,
    ) -> Result<()> {
        let terminal = self.terminal;
        let change_theme = theme != self.prefs.theme_for(terminal);
        let change_language = language != self.prefs.language;
        if !change_theme && !change_language {
            return Ok(());
        }
        *self.prefs.theme_mut(terminal) = theme;
        self.prefs.language = language;
        self.dirty = true;
        self.capture = None;
        self.last_click = None;
        for d in &mut self.dialogs {
            if matches!(d.sheet, Sheet::Settings) {
                for f in &mut d.fields {
                    match f.id {
                        "theme" => *f = self.prefs.theme_field(terminal),
                        "language" => *f = self.prefs.language_field(),
                        _ => (),
                    }
                }
            }
        }
        if change_language {
            self.queue_sync_dialog();
        }
        self.prefs.save(SaveGroup::Appearance {
            terminal,
            theme: change_theme,
            language: change_language,
        })
    }
    pub(crate) fn cycle_appearance(&mut self, theme_key: bool) {
        let mut theme = self.prefs.theme_for(self.terminal);
        let mut language = self.prefs.language;
        if theme_key {
            theme =
                ThemeChoice::ALL[(index(&ThemeChoice::ALL, theme) + 1) % ThemeChoice::ALL.len()];
        } else {
            language = LANGUAGES[(index(&LANGUAGES, language) + 1) % LANGUAGES.len()];
        }
        if let Err(e) = self.apply_appearance(theme, language) {
            let lang = self.prefs.language.current();
            self.message = format!("{} · {}", lang.text("session_only"), lang.diagnostic(&e));
            if let Some(d) = self.dialogs.last_mut() {
                d.error.clone_from(&self.message);
            }
        }
    }
}
