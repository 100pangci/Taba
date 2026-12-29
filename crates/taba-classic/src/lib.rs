//! Shared Classic controller. Each front end owns one instance and its own rendered frame.
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Instant,
};
pub use taba_core::*;
mod appearance;
mod palette;
pub use appearance::ThemeChoice;
pub use palette::Palette;
mod batch;
mod command;
mod queue_ui;
mod request;
pub use request::Review;
mod actions;
mod form;
mod interaction;
mod jobs;
mod picker;
mod preflight;
use preflight::Binding;
mod range;
mod scene;
mod stats;
#[cfg(test)]
mod tests;
pub use command::*;
pub use form::*;
pub use interaction::{Capture, Mods, Pointer, Target};
use jobs::*;
pub use scene::*;
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Focus {
    #[default]
    List,
    Menu,
    Tools,
    Address,
    Header,
    Status,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Preset {
    pub name: String,
    pub encrypted: bool,
    pub background: bool,
    pub directory: Option<PathBuf>,
    pub format: Format,
    pub level: Level,
    pub dictionary: Option<u64>,
    pub volume: Option<u64>,
    pub encrypt_names: bool,
    pub solid: bool,
    pub recovery_percent: Option<u8>,
    pub cache_dir: Option<PathBuf>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub theme: ThemeChoice,
    pub terminal_theme: ThemeChoice,
    pub language: Language,
    pub version: u32,
    pub format: Format,
    pub level: Level,
    pub conflict: Conflict,
    pub widths: [usize; 6],
    pub visible: [bool; 6],
    pub sort: Sort,
    pub last: Option<PathBuf>,
    pub resized: [bool; 6],
    pub dictionary: Option<u64>,
    pub volume: Option<u64>,
    pub encrypt_names: bool,
    pub solid: bool,
    pub recovery_percent: Option<u8>,
    pub cache_dir: Option<PathBuf>,
    pub rar_engine: Option<PathBuf>,
    pub presets: Vec<Preset>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            version: 1,
            theme: ThemeChoice::System,
            terminal_theme: ThemeChoice::System,
            language: Language::System,
            format: Format::Zip,
            level: Level::Normal,
            conflict: Conflict::Ask,
            widths: [36, 14, 16, 21, 14, 11],
            visible: [true; 6],
            sort: Sort::default(),
            last: None,
            resized: [false; 6],
            dictionary: None,
            volume: None,
            encrypt_names: false,
            solid: false,
            recovery_percent: None,
            cache_dir: None,
            rar_engine: None,
            presets: Vec::new(),
        }
    }
}
#[derive(Copy, Clone)]
enum SaveGroup {
    Appearance {
        terminal: bool,
        theme: bool,
        language: bool,
    },
    Presets,
    Business,
    Layout,
    Recent,
}
impl Preferences {
    pub fn path() -> PathBuf {
        #[cfg(target_os = "linux")]
        {
            if let Some(dir) = xdg_config_home() {
                return dir.join("taba").join("settings.json");
            }
        }
        std::env::current_exe()
            .unwrap_or_default()
            .with_file_name("taba.settings.json")
    }
    fn read(path: &Path) -> Result<(Self, Option<Stamp>)> {
        use std::io::Read;
        let Some(meta) = existing(path)? else {
            return Ok((Self::default(), None));
        };
        let invalid = || Error::invalid("设置文件无法识别。请先备份并改名，再保存设置").at(path);
        const MAX: u64 = 256 * 1024;
        if !meta.is_file() || meta.len() > MAX {
            return Err(invalid());
        }
        let before = stamp(path)?;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(MAX + 1).read_to_end(&mut bytes))
            .map_err(|e| Error::io(e, path))?;
        if bytes.len() > MAX as usize {
            return Err(invalid());
        }
        let v = serde_json::from_slice::<Self>(&bytes).map_err(|_| invalid())?;
        if v.version == 1
            && v.presets.len() <= 32
            && v.widths.iter().all(|&n| (6..=128).contains(&n))
            && v.visible[0]
            && v.format.writable()
            && v.conflict != Conflict::Overwrite
        {
            Ok((v, Some(before)))
        } else {
            Err(invalid())
        }
    }
    pub fn load() -> Self {
        Self::read(&Self::path())
            .map(|(v, _)| v)
            .unwrap_or_default()
    }
    fn save(&self, group: SaveGroup) -> Result<()> {
        // Menu activation tests must never commit preferences to a developer's
        // real home directory. Tests of concurrent saves use save_at directly.
        #[cfg(test)]
        {
            thread_local! {
                static DIR: tempfile::TempDir = tempfile::tempdir().unwrap();
            }
            DIR.with(|dir| self.save_at(&dir.path().join("settings.json"), group))
        }
        #[cfg(not(test))]
        self.save_at(&Self::path(), group)
    }
    fn save_at(&self, path: &Path, group: SaveGroup) -> Result<()> {
        // A still-open desktop or terminal may have a stale copy of the other
        // preferences. Re-read them, merge only this form, and compare on commit.
        let (mut v, before) = Self::read(path)?;
        if before.as_ref().is_some_and(|s| s.readonly) {
            return Err(Error::new(Code::ReadOnly, "设置文件为只读，未替换原件").at(path));
        }
        match group {
            SaveGroup::Appearance {
                terminal,
                theme,
                language,
            } => {
                if theme {
                    *v.theme_mut(terminal) = self.theme_for(terminal);
                }
                if language {
                    v.language = self.language;
                }
            }
            SaveGroup::Presets => v.presets.clone_from(&self.presets),
            SaveGroup::Business => {
                v.format = self.format;
                v.level = self.level;
                v.conflict = self.conflict;
                v.dictionary = self.dictionary;
                v.volume = self.volume;
                v.encrypt_names = self.encrypt_names;
                v.solid = self.solid;
                v.recovery_percent = self.recovery_percent;
                v.cache_dir.clone_from(&self.cache_dir);
                v.rar_engine.clone_from(&self.rar_engine);
            }
            SaveGroup::Layout => {
                v.widths = self.widths;
                v.resized = self.resized;
                v.visible = self.visible;
                v.sort = self.sort;
            }
            SaveGroup::Recent => v.last.clone_from(&self.last),
        }
        let data = serde_json::to_vec_pretty(&v).map_err(|_| Error::invalid("设置无法编码"))?;
        #[cfg(target_os = "linux")]
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(parent)
                .map_err(|e| Error::io(e, parent))?;
        }
        save_sidecar(path, before.as_ref(), &data)
    }
}
pub fn home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::home_dir()
    }
}
#[cfg(target_os = "linux")]
pub fn xdg_config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home_dir().map(|h| h.join(".config")))
}
#[cfg(not(target_os = "linux"))]
pub fn xdg_config_home() -> Option<PathBuf> {
    None
}
pub fn default_cache_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        if let Some(p) = std::env::var_os("XDG_CACHE_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return p.join("taba");
        }
        if let Some(home) = home_dir() {
            return home.join(".cache").join("taba");
        }
    }
    std::env::temp_dir().join("taba-cache")
}
/// Expand a leading `~` for path inputs on Unix. The result is only syntactic;
/// core validation and existence checks still apply at submission.
pub fn expand_path_text(text: &str) -> String {
    let s = text.trim();
    if s == "~" {
        if let Some(home) = home_dir() {
            return home.display().to_string();
        }
    } else if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = home_dir()
    {
        return home.join(rest).display().to_string();
    }
    s.to_owned()
}
pub fn resolve_input(base: &Path, text: &str) -> PathBuf {
    let expanded = expand_path_text(text);
    base.join(expanded)
}
/// Extra places offered by the directory picker's Roots/位置 button.
/// Linux includes the XDG user directories and common mount points.
pub fn navigation_roots() -> Vec<(String, PathBuf)> {
    #[cfg(target_os = "linux")]
    {
        let mut roots = Vec::new();
        let mut push = |label: &str, path: PathBuf| {
            if path.is_dir() && !roots.iter().any(|(_, p)| p == &path) {
                roots.push((label.to_owned(), path));
            }
        };
        if let Some(home) = home_dir() {
            push("主目录", home.clone());
            let mut user_dirs = Vec::new();
            let dirs_file = xdg_config_home()
                .map(|d| d.join("user-dirs.dirs"))
                .unwrap_or_default();
            if let Ok(text) = std::fs::read_to_string(&dirs_file) {
                for line in text.lines() {
                    let line = line.trim();
                    if line.starts_with('#') || line.is_empty() {
                        continue;
                    }
                    let Some((key, value)) = line.split_once('=') else {
                        continue;
                    };
                    let value = value.trim().trim_matches('"');
                    let path = if value == "$HOME" {
                        home.clone()
                    } else if let Some(rest) = value.strip_prefix("$HOME/") {
                        home.join(rest)
                    } else if Path::new(value).is_absolute() {
                        PathBuf::from(value)
                    } else {
                        continue;
                    };
                    let label = match key {
                        "XDG_DESKTOP_DIR" => "桌面",
                        "XDG_DOWNLOAD_DIR" => "下载",
                        "XDG_DOCUMENTS_DIR" => "文档",
                        "XDG_PICTURES_DIR" => "图片",
                        "XDG_MUSIC_DIR" => "音乐",
                        "XDG_VIDEOS_DIR" => "视频",
                        "XDG_TEMPLATES_DIR" => "模板",
                        "XDG_PUBLICSHARE_DIR" => "公共",
                        _ => continue,
                    };
                    user_dirs.push((label, path));
                }
            }
            for label in ["桌面", "下载", "文档", "图片", "音乐", "视频"] {
                if !user_dirs.iter().any(|(l, _)| *l == label)
                    && let Some(found) = [
                        ("Desktop", "桌面"),
                        ("Downloads", "下载"),
                        ("Documents", "文档"),
                        ("Pictures", "图片"),
                        ("Music", "音乐"),
                        ("Videos", "视频"),
                    ]
                    .into_iter()
                    .find(|(en, zh)| *zh == label && home.join(en).is_dir())
                {
                    user_dirs.push((label, home.join(found.0)));
                }
            }
            for (label, path) in user_dirs {
                push(label, path);
            }
        }
        push("根目录", PathBuf::from("/"));
        for (label, path) in [("挂载", "/mnt"), ("媒体", "/media")] {
            push(label, PathBuf::from(path));
        }
        roots
    }
    #[cfg(not(target_os = "linux"))]
    {
        logical_roots()
            .into_iter()
            .map(|p| (p.display().to_string(), p))
            .collect()
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlatformRequest {
    Folder,
    File,
}
/// Volatile counts only. No keyboard input, pointer positions, targets or text.
#[derive(Default)]
struct InputCounts {
    surface: Option<(i32, i32)>,
    resizes: u64,
    left: u64,
    left_up: u64,
    right: u64,
    right_up: u64,
    wheels: u64,
    drags: u64,
    doubles: u64,
}
impl InputCounts {
    /// Built from each current surface so help can stay open across resizes.
    fn header(&self, terminal: bool, mouse: bool, lang: Language) -> [String; 4] {
        let size = match self.surface {
            Some((w, h)) if w > 0 && h > 0 => format!("{w} × {h}"),
            _ => "尺寸更新中".to_owned(),
        };
        [
            format!(
                "Taba {VERSION}  •  {} {}",
                match std::env::consts::OS {
                    "linux" => "Linux",
                    "windows" => "Windows",
                    os => os,
                },
                match std::env::consts::ARCH {
                    "x86_64" => "x64",
                    arch => arch,
                }
            ),
            if terminal {
                lang.format(
                    "help.terminal",
                    &[
                        ("size", &size),
                        ("state", lang.label(if mouse { "开启" } else { "关闭" })),
                    ],
                )
            } else {
                lang.format("help.window", &[("size", &size)])
            },
            lang.format(
                "help.clicks",
                &[
                    ("left", &self.left.to_string()),
                    ("up", &self.left_up.to_string()),
                    ("right", &self.right.to_string()),
                    ("release", &self.right_up.to_string()),
                ],
            ),
            lang.format(
                "help.counts",
                &[
                    ("double", &self.doubles.to_string()),
                    ("drag", &self.drags.to_string()),
                    ("wheel", &self.wheels.to_string()),
                    ("resize", &self.resizes.to_string()),
                ],
            ),
        ]
    }
}
type RarReply = (serde_json::Value, Option<rar::ProbeIdentity>);

pub struct Ui {
    pub browser: Browser,
    pub focus: Focus,
    pub terminal: bool,
    pub mouse: bool,
    pub exit: bool,
    pub address: Editor,
    pub menu: Option<Menu>,
    pub menu_at: (i32, i32),
    pub active: usize,
    pub menu_item: usize,
    visible_tools: usize,
    menu_snapshot: Vec<Cmd>,
    menu_reasons: Vec<Option<String>>,
    menu_context: (u64, u64, usize),
    menu_engine: Option<rar::ProbeIdentity>,
    preflight: Option<preflight::Pending>,
    source_readers: Vec<std::thread::JoinHandle<()>>,
    #[cfg(test)]
    source_gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    pub dialogs: Vec<Dialog>,
    pub message: String,
    pub page: usize,
    pub dialog_page: usize,
    pub horizontal: usize,
    pub prefs: Preferences,
    pub native: Option<PlatformRequest>,
    pub clipboard: Option<String>,
    pub capture: Option<Capture>,
    pub last_click: Option<(Target, Instant, u64)>,
    pub dirty: bool,
    pub serial: u64,
    events: InputCounts,
    nav: Option<Navigation>,
    picker_job: Option<picker::Picker>,
    stats: stats::SelectionStats,
    readers: Vec<std::thread::JoinHandle<()>>,
    job: Option<Job>,
    history: Vec<Vec<String>>,
    pending_exit: bool,
    return_focus: Focus,
    last_open: Option<PathBuf>,
    rar_pending: Option<(Control, mpsc::Receiver<RarReply>)>,
    rar_identity: Option<rar::ProbeIdentity>,
    rar_checked: Option<Instant>,
    pub(crate) rar_probe: Option<serde_json::Value>,
    pub(crate) queue_jobs: Vec<queue_ui::QueueJob>,
    pub(crate) queue_rows: Vec<queue_ui::QueueRow>,
    pub(crate) queue_error: Option<String>,
    pub(crate) queue_started: bool,
    queue_read: Option<queue_ui::QueueRead>,
    queue_write: Option<queue_ui::QueueRead>,
    pub(crate) queue_manager_open: bool,
    pub(crate) queue_tick: Option<Instant>,
    pub(crate) batch: Option<batch::BatchState>,
}
impl Ui {
    pub fn new(path: &Path, terminal: bool, prefs: Preferences) -> Self {
        let mut s = Self {
            browser: Browser::default(),
            focus: Focus::List,
            terminal,
            mouse: true,
            exit: false,
            address: Editor::default(),
            menu: None,
            menu_at: (0, 0),
            active: 0,
            menu_item: 0,
            visible_tools: TOOLBAR.len(),
            menu_snapshot: Vec::new(),
            menu_reasons: vec![],
            menu_context: (0, 0, 0),
            menu_engine: None,
            preflight: None,
            source_readers: vec![],
            #[cfg(test)]
            source_gate: None,
            dialogs: vec![],
            message: String::new(),
            page: 12,
            dialog_page: 8,
            horizontal: 0,
            prefs,
            native: None,
            clipboard: None,
            capture: None,
            last_click: None,
            dirty: true,
            serial: 0,
            events: InputCounts::default(),
            nav: None,
            picker_job: None,
            stats: stats::SelectionStats::default(),
            readers: vec![],
            job: None,
            history: vec![],
            pending_exit: false,
            return_focus: Focus::List,
            last_open: None,
            rar_pending: None,
            rar_checked: None,
            rar_identity: None,
            rar_probe: None,
            queue_jobs: Vec::new(),
            queue_rows: Vec::new(),
            queue_error: None,
            queue_started: false,
            queue_read: None,
            queue_write: None,
            queue_manager_open: false,
            queue_tick: None,
            batch: None,
        };
        s.navigate(Place::disk(path).into(), Travel::Visit, None);
        s
    }
    pub fn is_loading(&self) -> bool {
        self.nav.is_some()
            || self.preflight.is_some()
            || self.picker_job.is_some()
            || self.batch.as_ref().is_some_and(|b| b.pending)
    }
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn progress(&self) -> Option<Progress> {
        self.job
            .as_ref()
            .map(|j| j.control.snapshot())
            .or_else(|| self.nav.as_ref().map(|n| n.control.snapshot()))
            .or_else(|| self.preflight.as_ref().map(|p| p.control.snapshot()))
    }
    pub fn editor(&mut self) -> Option<&mut Editor> {
        if self.menu.is_some() {
            return None;
        }
        if let Some(d) = self.dialogs.last_mut() {
            return d.edit();
        }
        if self.focus == Focus::Address {
            Some(&mut self.address)
        } else {
            None
        }
    }
    pub fn focus_lost(&mut self) {
        self.capture = None;
        self.last_click = None;
        // An open menu belongs to the window that lost the focus. Keeping it
        // on screen would leave a stale overlay above the next window.
        self.close_menu();
        self.conceal();
    }
    pub(crate) fn conceal(&mut self) {
        if let Some(d) = self.dialogs.last_mut()
            && (d.show || d.reveal_until.is_some())
        {
            d.show = false;
            d.reveal_until = None;
            if let Some(f) = d.fields.iter_mut().find(|f| f.id == "show") {
                f.value = Value::Check(false);
            }
            self.invalidate_input()
        }
    }
    pub fn push(&mut self, mut d: Dialog) {
        self.conceal();
        self.capture = None;
        self.last_click = None;
        self.serial += 1;
        d.token = self.serial;
        d.directory = match &d.sheet {
            Sheet::Add { sources } => sources
                .first()
                .and_then(|p| p.parent())
                .map(Path::to_owned)
                .unwrap_or_else(|| self.current_dir()),
            Sheet::Extract { arc, .. } => arc
                .path
                .parent()
                .map(Path::to_owned)
                .unwrap_or_else(|| self.current_dir()),
            _ => self.current_dir(),
        };
        self.dialogs.push(d);
        self.dirty = true;
    }
    pub fn pop(&mut self) -> Option<Dialog> {
        self.capture = None;
        self.last_click = None;
        self.serial += 1;
        self.dirty = true;
        self.dialogs.pop()
    }
    pub fn tell(&mut self, title: impl Into<String>, lines: Vec<String>) {
        let mut d = Dialog::new(Sheet::Message, title, &[Button::Ok]);
        d.lines = lines;
        self.push(d)
    }
    pub fn fail(&mut self, e: Error) {
        self.message = e.to_string();
        if let Some(d) = self.dialogs.last_mut() {
            d.error = self.message.clone();
            if matches!(d.sheet, Sheet::Extract { .. } | Sheet::Open) && d.get("path").is_empty() {
                d.invalid_field = Some("path");
            } else if matches!(d.sheet, Sheet::Repair(_)) && d.get("output").trim().is_empty() {
                d.invalid_field = Some("output");
            }
            self.dirty = true
        } else {
            self.tell("操作未完成", vec![self.message.clone()])
        }
    }
    pub fn current_dir(&self) -> PathBuf {
        if self.browser.place().source.as_os_str().is_empty() {
            std::env::current_dir().unwrap_or_default()
        } else {
            self.browser.view.catalog.disk_dir().into()
        }
    }
    pub fn invalidate_input(&mut self) {
        self.capture = None;
        self.last_click = None;
        self.serial += 1;
        self.dirty = true;
    }
    pub fn finish_native(&mut self, path: Option<PathBuf>) {
        self.invalidate_input();
        if let Some(p) = path
            && let Some(d) = self.dialogs.last_mut()
        {
            d.set(d.browse_key, p.display().to_string());
            d.focus_button(Button::Ok);
            self.changed()
        }
    }
}
impl Drop for Ui {
    fn drop(&mut self) {
        self.stop_preflight();
        self.reset_rar();
        self.stats.stop();
        self.stop_picker();
        self.stop_batch();
        if let Some(n) = &self.nav {
            n.control.cancel();
            n.control.finish(Phase::Cancelled);
        }
        // Wake the running task before waiting for any worker. A slow listing
        // must not keep a publishing task alive, and a paused task must not
        // wait for the readers to finish before it is released.
        if let Some(j) = &self.job {
            j.control.cancel();
        }
        for dialog in &mut self.dialogs {
            dialog.mapping_read = None;
            if let Some((c, _)) = &dialog.continuation {
                c.cancel();
                c.finish(Phase::Cancelled);
            }
        }
        for handle in self.readers.drain(..) {
            let _ = handle.join();
        }
        if let Some(j) = self.job.take() {
            j.shutdown();
        }
    }
}
