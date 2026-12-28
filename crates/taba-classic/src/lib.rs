//! Shared Classic controller. Each front end owns one instance and its own rendered frame.
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Instant,
};
pub use taba_core::*;
mod command;
mod request;
pub use request::Review;
mod actions;
mod form;
mod interaction;
mod jobs;
mod picker;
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
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub format: Format,
    pub level: Level,
    pub conflict: Conflict,
    pub widths: [usize; 6],
    pub visible: [bool; 6],
    pub sort: Sort,
    pub last: Option<PathBuf>,
    pub resized: [bool; 6],
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            format: Format::Zip,
            level: Level::Normal,
            conflict: Conflict::Ask,
            widths: [36, 14, 16, 21, 14, 11],
            visible: [true; 6],
            sort: Sort::default(),
            last: None,
            resized: [false; 6],
        }
    }
}
#[derive(Copy, Clone)]
enum SaveGroup {
    Business,
    Layout,
    Recent,
}
impl Preferences {
    fn path() -> PathBuf {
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
        if v.widths.iter().all(|&n| (6..=128).contains(&n))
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
        self.save_at(&Self::path(), group)
    }
    fn save_at(&self, path: &Path, group: SaveGroup) -> Result<()> {
        // A still-open desktop or terminal may have a stale copy of the other
        // preferences. Re-read them, merge only this form, and compare on commit.
        let (mut v, before) = Self::read(path)?;
        match group {
            SaveGroup::Business => {
                v.format = self.format;
                v.level = self.level;
                v.conflict = self.conflict;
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
        save_sidecar(path, before.as_ref(), &data)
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
    fn header(&self, terminal: bool, mouse: bool) -> [String; 4] {
        let size = match self.surface {
            Some((w, h)) if w > 0 && h > 0 => format!("{w} × {h}"),
            _ => "尺寸更新中".to_owned(),
        };
        [
            format!("Taba {}  •  Windows x64", VERSION),
            if terminal {
                format!(
                    "终端 {size}    鼠标捕获 {}    Ctrl+G 切换",
                    if mouse { "开启" } else { "关闭" }
                )
            } else {
                format!("窗口 {size} 逻辑像素")
            },
            format!(
                "本次按下/松开    左键 {}/{}    右键 {}/{}",
                self.left, self.left_up, self.right, self.right_up
            ),
            format!(
                "双击行 {}    拖动 {}    滚轮 {}    尺寸变化 {}",
                self.doubles, self.drags, self.wheels, self.resizes
            ),
        ]
    }
}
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
        };
        s.navigate(Place::disk(path).into(), Travel::Visit, None);
        s
    }
    pub fn is_loading(&self) -> bool {
        self.nav.is_some() || self.picker_job.is_some()
    }
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn progress(&self) -> Option<Progress> {
        self.job
            .as_ref()
            .map(|j| j.control.snapshot())
            .or_else(|| self.nav.as_ref().map(|n| n.control.snapshot()))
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
        if !matches!(
            d.sheet,
            Sheet::Directory { .. }
                | Sheet::Preview
                | Sheet::Delete { .. }
                | Sheet::Tasks
                | Sheet::History
        ) {
            d.wrap_lines(self.terminal);
        }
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
        self.stats.stop();
        self.stop_picker();
        if let Some(n) = &self.nav {
            n.control.cancel();
            n.control.finish(Phase::Cancelled);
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
