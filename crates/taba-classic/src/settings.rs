//! The settings dialog edits an in-memory draft. All writers use the same
//! lock and conditionally replace one complete, freshly merged JSON document.
use crate::*;
use std::sync::mpsc::{Receiver, SyncSender};

pub(super) enum SaveGroup {
    Appearance {
        terminal: bool,
        theme: bool,
        language: bool,
    },
    Settings(Box<Preferences>),
    ExportSettings(PathBuf),
    PreviewTheme(PathBuf, bool),
    ImportSettings(PathBuf, Box<Preferences>),
    Presets(Vec<Preset>),
    ImportPreset(PathBuf),
    ExportPreset(PathBuf, Box<Preset>),
    Layout(usize),
    Reset,
    Recent,
    Navigation(Box<NavigationSettings>),
}

// Explicit allowlist. New preferences stay local until reviewed for portability.
macro_rules! transferable {
    ($($name:ident: $ty:ty),+ $(,)?) => {
        #[derive(serde::Serialize, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Portable {
            version: u32,
            $($name: $ty,)+
        }
        impl Portable {
            fn from_settings(p: &Preferences) -> Self {
                Self { version: 1, $($name: p.$name.clone(),)+ }
            }
            fn apply(self, base: &Preferences) -> Result<Preferences> {
                if self.version != 1 {
                    return Err(Error::option("error.settings_invalid"));
                }
                Ok(Preferences { $($name: self.$name,)+ ..base.clone() })
            }
        }
    };
}

transferable! {
    start_tree:bool, viewer_wrap:bool, task_order:u8, bindings:Bindings, language: Language, theme: ThemeChoice, terminal_theme: ThemeChoice,
    format: Format, level: Level, conflict: Conflict, solid: bool,
    recovery_percent: Option<u8>, widths: [usize; 6], visible: [bool; 6],
    resized: [bool; 6], sort: Sort,
}

impl Preferences {
    #[cfg(test)]
    pub(super) fn save_at(&self, path: &Path, group: SaveGroup) -> Result<()> {
        self.commit_at(path, &group, &Control::default(), save_sidecar)
            .map(drop)
    }

    fn commit_at(
        &self,
        path: &Path,
        group: &SaveGroup,
        c: &Control,
        publish: impl FnOnce(&Path, Option<&Stamp>, &[u8]) -> Result<()>,
    ) -> Result<Self> {
        if let SaveGroup::PreviewTheme(input, terminal) = group {
            use std::io::Read;
            let before = stamp(input)?;
            let mut bytes = Vec::new();
            open_snapshot(input, &before)?
                .take(16385)
                .read_to_end(&mut bytes)
                .map_err(|e| Error::io(e, input))?;
            if bytes.len() > 16384 || stamp(input)? != before {
                return Err(Error::option("theme.invalid").at(input));
            }
            let palette = serde_json::from_slice(&bytes)
                .map_err(|_| Error::option("theme.invalid").at(input))?;
            let mut preview = self.clone();
            *preview.theme_mut(*terminal) = ThemeChoice::Custom(palette);
            c.commit()?;
            return Ok(preview);
        }
        if let SaveGroup::ExportSettings(output) = group {
            let bytes = serde_json::to_vec_pretty(&Portable::from_settings(self))
                .map_err(|_| Error::option("settings.encode"))?;
            if bytes.len() > 256 * 1024 {
                return Err(Error::msg(Code::Limit, "settings.limit"));
            }
            c.commit()?;
            save_sidecar(output, None, &bytes)?;
            return Ok(self.clone());
        }
        if let SaveGroup::ImportSettings(input, base) = group {
            use std::io::Read;
            let before = stamp(input)?;
            let mut bytes = Vec::new();
            open_snapshot(input, &before)?
                .take(256 * 1024 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| Error::io(e, input))?;
            if bytes.len() > 256 * 1024 || stamp(input)? != before {
                return Err(Error::option("error.settings_invalid").at(input));
            }
            let file: Portable = serde_json::from_slice(&bytes)
                .map_err(|_| Error::option("error.settings_invalid").at(input))?;
            return file.apply(base)?.commit_at(
                path,
                &SaveGroup::Settings(base.clone()),
                c,
                publish,
            );
        }
        if let SaveGroup::ExportPreset(output, preset) = group {
            c.commit()?;
            preset.export(output)?;
            return Ok(self.clone());
        }
        // Read and validate the portable file before locking the shared settings.
        let imported = if let SaveGroup::ImportPreset(input) = group {
            Some(Preset::import(input)?)
        } else {
            None
        };
        let _lock = lock_sidecar(path, c)?;
        let (mut latest, before) = Self::read(path)?;
        if before.as_ref().is_some_and(|s| s.readonly) {
            return Err(Error::msg(Code::ReadOnly, "error.settings_readonly").at(path));
        }
        match group {
            SaveGroup::PreviewTheme(..)
            | SaveGroup::ImportSettings(..)
            | SaveGroup::ExportSettings(_) => unreachable!(),
            SaveGroup::Settings(base) => {
                macro_rules! merge {
                    ($($field:ident),+) => { $(
                        if self.$field != base.$field {
                            if before.is_some() && latest.$field != base.$field && latest.$field != self.$field {
                                return Err(Error::msg(Code::Conflict, "settings.changed").at(path));
                            }
                            latest.$field.clone_from(&self.$field);
                        }
                    )+ };
                }
                merge!(
                    reduce_motion,
                    show_toolbar,
                    tool_order,
                    status_counts,
                    status_size,
                    status_position,
                    remember_directory,
                    start_tree,
                    tree_width,
                    viewer_wrap,
                    task_order,
                    editor,
                    bindings,
                    column_order,
                    widths,
                    visible,
                    resized,
                    sort,
                    format,
                    level,
                    conflict,
                    solid,
                    recovery_percent,
                    cache_dir,
                    rar_engine,
                    presets,
                    default_preset,
                    theme,
                    terminal_theme,
                    language
                );
            }
            SaveGroup::Appearance {
                terminal,
                theme,
                language,
            } => {
                if *theme {
                    *latest.theme_mut(*terminal) = self.theme_for(*terminal);
                }
                if *language {
                    latest.language = self.language;
                }
            }
            SaveGroup::Presets(base) => {
                if &latest.presets != base {
                    return Err(Error::msg(Code::Conflict, "settings.changed").at(path));
                }
                latest.presets.clone_from(&self.presets);
            }
            SaveGroup::ImportPreset(_) => latest.add_preset(imported.unwrap())?,
            SaveGroup::ExportPreset(..) => unreachable!(),
            SaveGroup::Layout(_) | SaveGroup::Reset => {
                latest.column_order = self.column_order;
                latest.tree_width = self.tree_width;
                latest.widths = self.widths;
                latest.resized = self.resized;
                latest.visible = self.visible;
                latest.sort = self.sort;
            }
            SaveGroup::Recent => {
                if latest.remember_directory {
                    latest.last.clone_from(&self.last)
                }
            }
            SaveGroup::Navigation(base) => {
                if before.is_some()
                    && latest.navigation != **base
                    && self.navigation != latest.navigation
                {
                    return Err(Error::msg(Code::Conflict, "settings.changed").at(path));
                }
                latest.navigation.clone_from(&self.navigation);
            }
        }
        if !latest.valid_toolbar()
            || latest.task_order > 2
            || !latest.bindings.valid()
            || !actions::levels(latest.format).contains(&latest.level)
            || !latest.format.writable()
            || latest
                .recovery_percent
                .is_some_and(|v| !(1..=100).contains(&v))
            || latest.rar_engine.as_ref().is_some_and(|p| !p.is_absolute())
            || !latest.navigation.valid()
            || !latest.valid_presets()
            || matches!(latest.conflict, Conflict::Overwrite | Conflict::Newer)
            || !latest.visible[0]
            || !latest.widths.iter().all(|n| (6..=128).contains(n))
        {
            return Err(Error::option("settings.invalid_pair"));
        }
        let bytes =
            serde_json::to_vec_pretty(&latest).map_err(|_| Error::option("settings.encode"))?;
        if bytes.len() > 256 * 1024 {
            return Err(Error::msg(Code::Limit, "settings.limit"));
        }
        c.commit()?;
        publish(path, before.as_ref(), &bytes)?;
        Ok(latest)
    }
}

struct Save {
    path: PathBuf,
    draft: Preferences,
    mode: SaveGroup,
    control: Control,
}

type Saved = (SaveGroup, Result<Preferences>, Option<Arc<Preferences>>);

struct Writer {
    sender: Option<SyncSender<Save>>,
    receiver: Receiver<Saved>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Default for Writer {
    fn default() -> Self {
        let (sender, requests) = mpsc::sync_channel::<Save>(16);
        let (tx, receiver) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            for save in requests {
                let result =
                    save.draft
                        .commit_at(&save.path, &save.mode, &save.control, save_sidecar);
                let conflicting = if matches!(&save.mode, SaveGroup::Settings(_))
                    && matches!(&result, Err(e) if e.code == Code::Conflict)
                {
                    Preferences::read(&save.path).ok().map(|(p, _)| Arc::new(p))
                } else {
                    None
                };
                let _ = tx.send((save.mode, result, conflicting));
            }
        });
        Self {
            sender: Some(sender),
            receiver,
            handle: Some(handle),
        }
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[derive(Default)]
pub(super) struct Saves {
    writer: Option<Writer>,
    pub(super) conflicting: Option<Arc<Preferences>>,
    confirming: Option<(Option<u64>, Control)>,
}
impl Saves {
    pub fn blocked(&self) -> bool {
        self.confirming.is_some()
    }
    pub fn cancel(&self) {
        if let Some((_, c)) = &self.confirming {
            c.cancel();
        }
    }
}

impl Ui {
    pub(super) fn persist(&mut self, draft: Preferences, mode: SaveGroup) -> Result<()> {
        if self.saves.blocked() {
            return Err(Error::option("settings.wait"));
        }
        let c = Control::default();
        let confirming = !matches!(mode, SaveGroup::Appearance { .. });

        let save = Save {
            path: Preferences::write_path(),
            draft,
            mode,
            control: c.clone(),
        };
        let writer = self.saves.writer.get_or_insert_with(Writer::default);
        writer
            .sender
            .as_ref()
            .unwrap()
            .try_send(save)
            .map_err(|_| Error::msg(Code::Limit, "settings.wait"))?;
        if confirming {
            self.saves.confirming = Some((self.dialogs.last().map(|d| d.token), c));

            let lang = self.language();
            if let Some(d) = self.dialogs.last_mut() {
                d.set_problem(lang, Message::text("settings.saving"));
            } else {
                self.message = lang.text("settings.saving").into();
            }
            self.invalidate_input();
        }
        Ok(())
    }

    pub(super) fn poll_saves(&mut self) {
        while let Some(writer) = &self.saves.writer {
            let (mode, result, conflicting) = match writer.receiver.try_recv() {
                Ok(v) => v,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => {
                    self.saves = Saves::default();
                    self.fail(Error::msg(Code::Internal, "task.worker_error"));
                    return;
                }
            };
            self.dirty = true;
            let lang = self.language();
            if matches!(mode, SaveGroup::Appearance { .. }) {
                if let Err(e) = result {
                    self.message =
                        format!("{} · {}", lang.text("session_only"), lang.diagnostic(&e));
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
                continue;
            }
            if matches!(&mode, SaveGroup::Settings(_)) {
                self.saves.conflicting = conflicting;
            }
            let token = self.saves.confirming.take().and_then(|(token, _)| token);
            let index = token.and_then(|t| self.dialogs.iter().position(|d| d.token == t));

            match result {
                Err(e) if matches!(mode, SaveGroup::Recent) => {
                    self.tell(
                        lang.text("settings.no_recent"),
                        vec![lang.diagnostic(&e), lang.text("settings.retry_exit").into()],
                    );
                }
                Err(e) if e.code == Code::Cancelled => {
                    if let Some(i) = index {
                        self.dialogs.remove(i);
                    }
                    self.message = self.language().text("error.cancelled").into();
                    self.invalidate_input();
                }
                Err(e) => {
                    // Put the reason ahead of the retry hint and raw path,
                    // so it remains visible in short or narrow forms.
                    let mut e = e;
                    let path = e.path.take();
                    let mut parts = vec![Message::error(e), Message::text("settings.draft")];
                    if let Some(path) = path {
                        parts.push(Message::raw(path));
                    }
                    let message = Message::value(Argument::Series(parts, " · "));
                    if let Some(i) = index {
                        self.dialogs[i].set_problem(lang, message);
                    } else {
                        self.message = message.render(lang);
                    }
                    self.invalidate_input();
                }
                Ok(merged) if matches!(mode, SaveGroup::PreviewTheme(..)) => {
                    if let Some(i) = index {
                        let d = &mut self.dialogs[i];
                        d.preview_theme = Some(merged.theme_for(self.terminal));
                        for (n, field) in d.fields.iter_mut().enumerate() {
                            if field.id == "theme" {
                                *field = merged.theme_field(self.terminal);
                                d.focus = n;
                            } else if field.id == "settings_action"
                                && let Value::Option(_, choice) = &mut field.value
                            {
                                *choice = 0;
                            }
                        }
                        d.set_problem(lang, Message::text("theme.confirm"));
                    }
                    self.invalidate_input();
                }
                Ok(merged) => {
                    if let Some(i) = index {
                        self.dialogs.remove(i);
                    }
                    self.invalidate_input();
                    match mode {
                        SaveGroup::PreviewTheme(..) | SaveGroup::Appearance { .. } => {
                            unreachable!()
                        }
                        SaveGroup::Settings(_) | SaveGroup::ImportSettings(..) => {
                            let changed = self.prefs.rar_engine != merged.rar_engine;
                            if self.prefs.task_order != merged.task_order {
                                self.queue_sort = merged.task_sort();
                            }
                            if self.prefs.start_tree != merged.start_tree
                                && self.sidebar.visible != merged.start_tree
                            {
                                self.toggle_tree();
                            }
                            self.prefs = merged;
                            if !self.terminal
                                && !self.prefs.show_toolbar
                                && self.focus == Focus::Tools
                            {
                                self.focus = Focus::List;
                            }
                            self.queue_sync_dialog();
                            if changed {
                                self.reset_rar();
                                self.spawn_rar(|c| rar::probe_info(c, true));
                            }
                            self.message = self.language().text("settings.saved").into();
                        }
                        SaveGroup::ExportPreset(..) => {
                            self.message = lang.text("preset.exported").into();
                        }
                        SaveGroup::ExportSettings(_) => {
                            self.message = lang.text("settings.saved").into();
                        }
                        SaveGroup::Presets(_) | SaveGroup::ImportPreset(_) => {
                            self.prefs.presets = merged.presets;
                            self.prefs.default_preset = merged.default_preset;
                            if let Some(parent) = self.dialogs.last_mut()
                                && let Some(field) =
                                    parent.fields.iter_mut().find(|f| f.id == "preset")
                            {
                                *field = actions::preset_field(&self.prefs);
                            }
                            self.message = lang.text("settings.preset_saved").into();
                        }
                        SaveGroup::Reset | SaveGroup::Layout(_) => {
                            self.prefs.column_order = merged.column_order;
                            self.prefs.tree_width = merged.tree_width;
                            self.prefs.widths = merged.widths;
                            self.prefs.resized = merged.resized;
                            self.prefs.visible = merged.visible;
                            self.prefs.sort = merged.sort;
                            self.horizontal = if let SaveGroup::Layout(offset) = mode {
                                offset
                            } else {
                                0
                            };
                            self.navigate(
                                self.browser.view.location.clone(),
                                Travel::Refresh,
                                None,
                            );
                        }
                        SaveGroup::Recent => self.exit = true,
                        SaveGroup::Navigation(_) => {
                            self.prefs.navigation = merged.navigation;
                            self.message = lang.text("settings.saved").into();
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Barrier;

    #[test]
    fn transferable_settings_exclude_private_paths_and_reject_overwrite() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.json");
        let output = root.path().join("export.json");
        let private = root.path().join("private-engine");
        let base = Preferences {
            language: Language::English,
            last: Some(private.clone()),
            rar_engine: Some(private.clone()),
            cache_dir: Some(private.clone()),
            ..Preferences::default()
        };
        let export = || base.save_at(&path, SaveGroup::ExportSettings(output.clone()));
        export().unwrap();
        let data = fs::read_to_string(&output).unwrap();
        assert!(!data.contains("private-engine"));
        assert!(export().is_err());
        assert_eq!(fs::read_to_string(&output).unwrap(), data);
        assert!(!path.exists());
        let import = || {
            base.save_at(
                &path,
                SaveGroup::ImportSettings(output.clone(), Box::new(base.clone())),
            )
        };
        base.save_at(&path, SaveGroup::Settings(Box::default()))
            .unwrap();
        fs::write(&output, r#"{"version":1,"rar_engine":"/untrusted"}"#).unwrap();
        assert!(import().is_err());
        fs::write(&output, data.replace("\"en\"", "\"zh-TW\"")).unwrap();
        import().unwrap();
        let saved = Preferences::read(&path).unwrap().0;
        assert_eq!(saved.language, Language::Traditional);
        assert_eq!(saved.rar_engine, Some(private));
    }

    #[test]
    fn one_replace_or_none_for_mixed_edits() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.json");
        let original = br#"{"language":"zh-CN","version":1}"#;
        fs::write(&path, original).unwrap();
        let base = Preferences::read(&path).unwrap().0;
        let mut draft = base.clone();
        draft.language = Language::English;
        draft.theme = ThemeChoice::Dark;
        draft.format = Format::Seven;
        let edit = SaveGroup::Settings(Box::new(base));
        let mut replaces = 0;
        let failed = draft.commit_at(&path, &edit, &Control::default(), |p, _, _| {
            assert_eq!(fs::read(p).unwrap(), original);
            Err(Error::new(Code::Space, "space"))
        });
        assert_eq!(failed.unwrap_err().code, Code::Space);
        assert_eq!(fs::read(&path).unwrap(), original);
        draft
            .commit_at(&path, &edit, &Control::default(), |p, b, data| {
                replaces += 1;
                let value: Preferences = serde_json::from_slice(data).unwrap();
                assert_eq!(
                    (value.format, value.theme, value.language),
                    (Format::Seven, ThemeChoice::Dark, Language::English)
                );
                save_sidecar(p, b, data)
            })
            .unwrap();
        assert_eq!(replaces, 1);
        let saved = Preferences::read(&path).unwrap().0;
        assert_eq!(
            (saved.format, saved.theme, saved.language),
            (Format::Seven, ThemeChoice::Dark, Language::English)
        );
    }

    #[test]
    fn simultaneous_field_merges_and_stale_conflicts() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let base = Preferences::default();
        let mut desktop = base.clone();
        let mut terminal = base.clone();
        desktop.language = Language::English;
        desktop.theme = ThemeChoice::Dark;
        desktop.format = Format::Seven;
        terminal.level = Level::Fast;
        terminal.terminal_theme = ThemeChoice::Light;
        let barrier = Barrier::new(2);
        std::thread::scope(|scope| {
            for form in [&desktop, &terminal] {
                let barrier = &barrier;
                let path = &path;
                let base = &base;
                scope.spawn(move || {
                    barrier.wait();
                    form.save_at(path, SaveGroup::Settings(Box::new(base.clone())))
                        .unwrap();
                });
            }
        });
        let read = || Preferences::read(&path).unwrap().0;
        let p = read();
        assert_eq!(
            (p.language, p.theme, p.format),
            (Language::English, ThemeChoice::Dark, Format::Seven)
        );
        assert_eq!(
            (p.level, p.terminal_theme),
            (Level::Fast, ThemeChoice::Light)
        );
        let mut stale = base.clone();
        stale.language = Language::Chinese;
        stale.theme = ThemeChoice::Light;
        let conflict = stale
            .save_at(&path, SaveGroup::Settings(Box::new(base)))
            .unwrap_err();
        assert_eq!(conflict.code, Code::Conflict);
        assert_eq!(read().language, Language::English);
        let mut next = p.clone();
        next.theme = ThemeChoice::Light;
        let changed = next.commit_at(
            &path,
            &SaveGroup::Settings(Box::new(p)),
            &Control::default(),
            |path, stamp, data| {
                fs::rename(path, path.with_extension("saved")).unwrap();
                fs::write(path, b"independent").unwrap();
                save_sidecar(path, stamp, data)
            },
        );
        assert_eq!(changed.unwrap_err().code, Code::Conflict);
        assert_eq!(fs::read(&path).unwrap(), b"independent");
    }
}
