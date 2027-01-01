use crate::*;
use std::sync::LazyLock;

macro_rules! themes {
    ($($variant:ident => ($tag:literal, $label:literal, $dark:literal)),+ $(,)?) => {
        #[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
        pub enum ThemeChoice {
            #[serde(rename = "custom")]
            Custom(Palette),
            $(#[serde(rename = $tag)] $variant,)+
            #[default]
            #[serde(other, rename = "system")]
            System,
        }
        impl ThemeChoice {
            pub const ALL: &'static [Self] = &[Self::System, $(Self::$variant),+];

            pub fn resolved(self, system_dark: bool) -> Self {
                match self {
                    Self::System if system_dark => Self::Dark,
                    Self::System => Self::Light,
                    explicit => explicit,
                }
            }
            pub fn dark(self, system_dark: bool) -> bool {
                match self {
                    Self::System => system_dark,
                    Self::Custom(p) => p.is_dark(),
                    $(Self::$variant => $dark,)+
                }
            }
            fn label(self, terminal: bool) -> &'static str {
                match self {
                    Self::System if terminal => "theme.default",
                    Self::System => "theme.auto",
                    Self::Custom(_) => "theme.custom",
                    $(Self::$variant => $label,)+
                }
            }
            pub fn palette(&self, system_dark: bool) -> &Palette {
                if let Self::Custom(p) = self { return p; }
                match self.resolved(system_dark) {
                    Self::System | Self::Custom(_) => unreachable!(),
                    $(Self::$variant => {
                        static PALETTE: LazyLock<Palette> = LazyLock::new(|| {
                            Palette::parse(include_str!(concat!("../resources/themes/", $tag, ".json")))
                        });
                        &PALETTE
                    },)+
                }
            }
        }
    };
}
themes! {
    Light => ("light", "theme.light", false),
    Dark => ("dark", "theme.dark", true),
}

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
        let current = self.theme_for(terminal);
        let mut choices = ThemeChoice::ALL.to_vec();
        if matches!(current, ThemeChoice::Custom(_)) {
            choices.push(current);
        }
        Field::choice(
            "theme",
            "theme.label",
            choices.iter().map(|choice| choice.label(terminal)),
            index(&choices, current),
        )
    }
    pub(crate) fn language_field(&self) -> Field {
        Field::choice(
            "language",
            "language.label",
            Language::ALL.iter().map(|l| {
                if *l == Language::System {
                    "theme.auto"
                } else {
                    l.name()
                }
            }),
            index(Language::ALL, self.language),
        )
    }
}
impl Ui {
    fn settings_preview(&self) -> Option<&Dialog> {
        self.dialogs
            .iter()
            .rev()
            .find(|d| matches!(d.sheet, Sheet::Settings))
    }
    /// A settings draft is visible on every surface until Save or Cancel.
    /// It never overwrites a concurrent writer just by moving the focus.
    pub fn theme(&self) -> ThemeChoice {
        self.settings_preview().map_or_else(
            || self.prefs.theme_for(self.terminal),
            |d| {
                ThemeChoice::ALL
                    .get(d.index("theme"))
                    .copied()
                    .or(d.preview_theme)
                    .unwrap_or_else(|| {
                        d.settings_base
                            .as_deref()
                            .unwrap_or(&self.prefs)
                            .theme_for(self.terminal)
                    })
            },
        )
    }
    pub fn language(&self) -> Language {
        self.settings_preview()
            .map_or(self.prefs.language, |d| Language::ALL[d.index("language")])
            .current()
    }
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
        if change_language {
            self.queue_sync_dialog();
        }
        self.persist(
            self.prefs.clone(),
            SaveGroup::Appearance {
                terminal,
                theme: change_theme,
                language: change_language,
            },
        )
    }
    pub(crate) fn cycle_appearance(&mut self, theme_key: bool) {
        if let Some(d) = self
            .dialogs
            .iter_mut()
            .rev()
            .find(|d| matches!(d.sheet, Sheet::Settings))
        {
            let field = if theme_key { "theme" } else { "language" };
            if let Some(Field {
                value: Value::Option(choices, selected),
                ..
            }) = d.fields.iter_mut().find(|f| f.id == field)
            {
                *selected = (*selected + 1) % choices.len();
                d.options = None;
                self.dirty = true;
                self.capture = None;
                self.last_click = None;
            }
            return;
        }
        let mut theme = self.prefs.theme_for(self.terminal);
        let mut language = self.prefs.language;
        if theme_key {
            theme = ThemeChoice::ALL[(index(ThemeChoice::ALL, theme) + 1) % ThemeChoice::ALL.len()];
        } else {
            language = Language::ALL[(index(Language::ALL, language) + 1) % Language::ALL.len()];
        }
        if let Err(e) = self.apply_appearance(theme, language) {
            let lang = self.prefs.language.current();
            self.message = format!("{} · {}", lang.text("session_only"), lang.diagnostic(&e));
            if let Some(d) = self.dialogs.last_mut() {
                d.set_problem(
                    lang,
                    Message::value(Argument::Series(
                        vec![Message::text("session_only"), Message::error(e)],
                        " · ",
                    )),
                );
            }
        }
    }
}
