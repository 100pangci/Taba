use crate::*;
pub const MENUS: [&str; 6] = [
    "menu.file",
    "menu.commands",
    "menu.tools",
    "menu.options",
    "menu.help",
    "menu.tabs",
];
macro_rules! commands {
    ($($id:ident,$menu:literal,$shortcut:literal,[$($key:literal),*];)*)=>{
        #[derive(Clone,Copy,Debug,PartialEq,Eq,Hash)]
        pub enum Cmd {$($id),*}
        pub const COMMANDS:&[Cmd]=&[$(Cmd::$id),*];
        impl Cmd {
            pub fn id(self)->&'static str {match self {$(Self::$id=>stringify!($id)),*}}
            pub fn label(self)->&'static str {self.localized(Language::Chinese)}
            pub fn message_id(self)->&'static str {match self {$(Self::$id=>concat!("cmd.",stringify!($id))),*}}
            pub fn localized(self,lang:Language)->&'static str {lang.text(self.message_id())}
            pub fn menu(self)->usize {match self {$(Self::$id=>$menu),*}}
            pub fn hint(self)->&'static str {match self {$(Self::$id=>$shortcut),*}}
            pub fn keys(self)->&'static [&'static str] {match self {$(Self::$id=>&[$($key),*]),*}}
        }
    }
}
commands! {
    Open,0,"Ctrl+O",["ctrl-o"];
    Enter,0,"Enter",["enter"];
    Up,0,"Backspace",["backspace"];
    Back,0,"Alt+←",["alt-left"];
    Next,0,"Alt+→",["alt-right"];
    Address,0,"Ctrl+L",["ctrl-l"];
    History,0,"Alt+↓",["alt-down"];
    Refresh,0,"F5",["f5"];
    Exit,0,"",[];
    OpenArchive,0,"Alt+O",["alt-o"];
    OpenWith,0,"Alt+W",["alt-w"];
    CopyFiles,0,"Ctrl+C",["ctrl-c"];
    PasteFiles,0,"Ctrl+V",["ctrl-v"];
    Add,1,"Alt+A / F2",["alt-a","f2"];
    Extract,1,"Alt+E / F6",["alt-e","f6"];
    Test,1,"Alt+T / F7",["alt-t","f7"];
    Preview,1,"Alt+V / F4",["alt-v","f4"];
    Delete,1,"Delete",["delete"];
    Find,1,"Ctrl+F / F3",["ctrl-f","f3"];
    Info,1,"Alt+Enter",["alt-enter"];
    Locate,1,"",[];
    Actions,1,"Shift+F10",["shift-f10","menu"];
    Append,1,"Alt+I",["alt-i"];
    Repair,2,"",[];
    Tasks,2,"F8",["f8"];
    Select,2,"Space",["space"];
    All,2,"Ctrl+A",["ctrl-a"];
    Clear,2,"",[];
    Invert,2,"",[];
    Anchor,2,"",[];
    Range,2,"",[];
    Filter,2,"",[];
    Unfilter,2,"",[];
    Salvage,2,"Alt+S",["alt-s"];
    Edits,2,"Ctrl+E",["ctrl-e"];
    Settings,3,"",[];
    Layout,3,"",[];
    Reset,3,"",[];
    Mouse,3,"Ctrl+G",["ctrl-g"];
    CycleTheme,3,"F11",["f11"];
    CycleLanguage,3,"F12",["f12"];
    Integration,3,"",[];
    Help,4,"F1",["f1"];
    About,4,"",[];
    NewTab,5,"Ctrl+T",["ctrl-t"];
    DuplicateTab,5,"Alt+Y",["alt-y"];
    CloseTab,5,"Ctrl+W",["ctrl-w"];
    ReopenTab,5,"Ctrl+Shift+T / Alt+R",["ctrl-shift-t","alt-r"];
    PrevTab,5,"Ctrl+Shift+Tab / Alt+P",["ctrl-shift-tab","alt-p"];
    NextTab,5,"Ctrl+Tab / Alt+N",["ctrl-tab","alt-n"];
    TabLeft,5,"Ctrl+Shift+←",["ctrl-shift-left"];
    TabRight,5,"Ctrl+Shift+→",["ctrl-shift-right"];
    DetachTab,5,"Ctrl+Shift+N",["ctrl-shift-n"];
    Tree,5,"Alt+D",["alt-d"];
    Favorite,5,"Ctrl+D",["ctrl-d"];
    Favorites,5,"Alt+B",["alt-b"];
    SaveSession,5,"Ctrl+Shift+S",["ctrl-shift-s"];
    RestoreSession,5,"Alt+U",["alt-u"];
    Rename,1,"Ctrl+R",["ctrl-r"];
    CutFiles,1,"Ctrl+X",["ctrl-x"];
    CopyToTab,1,"Alt+K",["alt-k"];
    MoveToTab,1,"Alt+M",["alt-m"];
}
impl Cmd {
    /// The chord the interface shows. A function key wins because it works on
    /// every carrier. The other aliases stay bound, but repeating them in the
    /// menus, the footer and the help list only adds noise.
    pub fn primary_key(self) -> Option<&'static str> {
        let keys = self.keys();
        keys.iter()
            .copied()
            .find(|k| k.len() == 2 && k.starts_with('f'))
            .or_else(|| keys.first().copied())
    }
    pub fn displayed_keys(self, terminal: bool) -> String {
        match (self, terminal) {
            (Self::Exit, true) => "F10".into(),
            (Self::Exit, false) => "Alt+F4".into(),
            _ => self.primary_key().map(chord_label).unwrap_or_default(),
        }
    }
    pub fn footer(self, lang: Language) -> String {
        let label = match self {
            Self::Help => lang.text("menu.help"),
            Self::Tasks => lang.text("nav.task"),
            _ => self.localized(lang),
        };
        let keys = self.displayed_keys(true);
        let key = keys.split(" / ").find(|k| k.starts_with('F')).unwrap_or("");
        format!("{key} {label}")
    }
}

/// Turn a stored chord into the label the user reads.
pub(crate) fn chord_label(chord: &str) -> String {
    let mut label = String::new();
    let mut key = chord;
    while let Some((modifier, rest)) = key.split_once('-') {
        let text = match modifier {
            "ctrl" => "Ctrl+",
            "alt" => "Alt+",
            "shift" => "Shift+",
            _ => break,
        };
        label.push_str(text);
        key = rest;
    }
    label.push_str(&match key {
        "left" => "←".to_owned(),
        "right" => "→".to_owned(),
        "up" => "↑".to_owned(),
        "down" => "↓".to_owned(),
        "space" => "Space".to_owned(),
        "enter" => "Enter".to_owned(),
        "delete" => "Delete".to_owned(),
        "backspace" => "Backspace".to_owned(),
        "escape" => "Esc".to_owned(),
        "tab" => "Tab".to_owned(),
        "menu" => "Menu".to_owned(),
        other if other.len() == 1 => other.to_ascii_uppercase(),
        other
            if other.len() > 1
                && other.starts_with('f')
                && other[1..].chars().all(|c| c.is_ascii_digit()) =>
        {
            other.to_ascii_uppercase()
        }
        other => other.to_owned(),
    });
    label
}

pub const FOOTER: [Cmd; 8] = [
    Cmd::Help,
    Cmd::Add,
    Cmd::Find,
    Cmd::Preview,
    Cmd::Extract,
    Cmd::Test,
    Cmd::Tasks,
    Cmd::Exit,
];
pub const TOOLBAR: [Cmd; 7] = [
    Cmd::Add,
    Cmd::Extract,
    Cmd::Test,
    Cmd::Preview,
    Cmd::Delete,
    Cmd::Find,
    Cmd::Info,
];
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Menu {
    Main(usize),
    Context,
    Blank,
    More,
}
impl Ui {
    pub(crate) fn toolbar(&self) -> [Cmd; 7] {
        if self.terminal || !self.prefs.valid_toolbar() {
            TOOLBAR
        } else {
            self.prefs.tool_order.map(|i| TOOLBAR[i as usize])
        }
    }
    pub fn commands(&self, menu: Menu) -> Vec<Cmd> {
        use Cmd::*;
        match menu {
            Menu::Main(n) => COMMANDS
                .iter()
                .copied()
                .filter(|&cmd| {
                    cmd.menu() == n
                        && (self.terminal || cmd != Mouse)
                        && (!self.terminal || cmd != DetachTab)
                })
                .collect(),
            Menu::Context => [
                Enter,
                Extract,
                Add,
                Test,
                Repair,
                Salvage,
                Preview,
                Delete,
                Find,
                Info,
                Locate,
                Select,
                Anchor,
                Range,
                All,
                Clear,
                Invert,
                OpenArchive,
                OpenWith,
                Append,
                CopyFiles,
                PasteFiles,
            ]
            .into_iter()
            .filter(|&cmd| self.reason(cmd).is_none())
            .collect(),
            Menu::Blank => [
                Up, Refresh, Open, Find, Layout, Tasks, Settings, Help, Append, PasteFiles,
            ]
            .into_iter()
            .filter(|&cmd| cmd != Append || self.reason(cmd).is_none())
            .filter(|&cmd| self.reason(cmd).is_none())
            .collect(),
            Menu::More if !self.terminal && self.visible_tools < TOOLBAR.len() => {
                self.toolbar()[self.visible_tools..].to_vec()
            }
            Menu::More => self.toolbar().to_vec(),
        }
    }
    /// A short description of what an open context menu acts on.
    pub fn context_scope(&self) -> Option<String> {
        let b = &self.browser;
        match b.pos.marked.len() {
            0 => b.row().map(|r| r.id.clone()),
            1 => b.pos.marked.iter().next().cloned(),
            n => Some(
                self.prefs
                    .language
                    .current()
                    .format("menu.scope", &[("count", &n.to_string())]),
            ),
        }
    }
    /// The label of a menu entry. The context menu states the scope of the
    /// selection based commands, so a click never touches more entries than
    /// the label admits.
    pub fn menu_label(&self, menu: Menu, cmd: Cmd) -> String {
        let b = &self.browser;
        let batch = self.batch_count();
        let scan = batch == Some(1);
        let lang = self.language();
        let name = match cmd {
            Cmd::Extract if scan => lang.text("menu.scan"),
            Cmd::Test if scan => lang.text("menu.check"),
            Cmd::Extract if batch.is_some() => lang.text("menu.batch"),
            Cmd::Test if batch.is_some() => lang.text("menu.tests"),
            _ => cmd.localized(lang),
        };
        if menu != Menu::Context {
            return name.into();
        }
        // Integrity checks always cover the open archive, even when only
        // a few entries are marked for extraction.
        if cmd == Cmd::Actions {
            return lang
                .text(if self.menu_parent.is_some() {
                    "menu.previous"
                } else {
                    "menu.selection"
                })
                .into();
        }
        if cmd == Cmd::Test && b.archive().is_some() {
            return lang.text("menu.test_archive").into();
        }
        // The context menu works on the marked entries. A single marked row
        // counts as one, an unmarked cursor row is the fallback scope.
        let n = if b.pos.marked.is_empty() {
            usize::from(b.row().is_some())
        } else {
            b.pos.marked.len()
        };
        if n == 0 {
            return name.into();
        }
        let key = match cmd {
            Cmd::Extract | Cmd::Delete if b.archive().is_some() => "scope.items",
            Cmd::Add => "scope.sources",
            Cmd::Extract | Cmd::Test if n > 1 => "scope.archives",
            Cmd::Extract => "scope",
            _ => return name.into(),
        };
        lang.format(key, &[("name", name), ("count", &n.to_string())])
    }
    pub(crate) fn repair_source(&self) -> Option<PathBuf> {
        let b = &self.browser;
        if b.archive().is_some() {
            return None;
        }
        let row = match b.pos.marked.len() {
            0 => b.row()?,
            1 => b.view.at(b.view.pos(b.pos.marked.iter().next()?)?)?,
            _ => return None,
        };
        if row.dir || row.link {
            return None;
        }
        (matches!(row.archive, Some(Format::Rar | Format::Rar5))
            || Path::new(&row.id)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("rev")))
        .then(|| b.place().source.join(&row.id))
    }
    pub fn reason(&self, cmd: Cmd) -> Option<String> {
        use Cmd::*;
        let b = &self.browser;
        let marked = !b.pos.marked.is_empty();
        let archive = b.archive().is_some();
        let package = archive || b.package_row().is_some();
        let empty = b.row().is_none();
        if let Some(reason) = self.tab_reason(cmd) {
            return Some(self.language().text(reason).into());
        }
        if (cmd == Delete
            || cmd == Extract
                && empty
                && b.archive()
                    .is_none_or(|a| MemberPolicy::choices(a.format).is_empty()))
            && let Some(reason) = &b.view.catalog.unsafe_reason
        {
            return Some(self.language().diagnostic(reason));
        }
        if self.job.is_some()
            && matches!(
                cmd,
                Add | Extract
                    | Delete
                    | Test
                    | Repair
                    | Salvage
                    | Preview
                    | Info
                    | OpenWith
                    | Edits
                    | Append
                    | CopyFiles
                    | PasteFiles
                    | CutFiles
                    | Rename
                    | CopyToTab
                    | MoveToTab
            )
        {
            return Some(self.language().text("error.busy").into());
        }
        if self.manages_command(cmd) {
            return self
                .manage_reason(cmd)
                .map(|key| self.language().text(key).into());
        }
        match cmd {
            Salvage
                if archive
                    || !b
                        .package_row()
                        .is_some_and(|r| matches!(r.archive, Some(Format::Rar | Format::Rar5))) =>
            {
                Some("salvage.rar")
            }
            Repair if self.repair_source().is_none() => Some("error.rar"),
            Repair if self.rar_pending.is_some() => Some("error.probe"),
            Repair
                if !self.rar_probe.as_ref().is_some_and(|v| {
                    let rev = self.repair_source().is_some_and(|p| {
                        p.extension().is_some_and(|e| e.eq_ignore_ascii_case("rev"))
                    });
                    if rev {
                        v["reconstruct_one"] == true || v["reconstruct_multiple"] == true
                    } else {
                        v["repair"] == true
                    }
                }) =>
            {
                Some("error.engine")
            }
            Up if !b.can_up() => Some("error.root"),
            History if !b.has_history() => Some("error.history"),
            Back if b.back.is_empty() => Some("error.back"),
            Next if b.forward.is_empty() => Some("error.forward"),
            OpenWith
                if b.view.catalog.private_stage
                    || b.row()
                        .is_none_or(|r| r.dir || r.link || !edit::candidate(&r.id)) =>
            {
                Some("edit.unsafe")
            }
            CopyFiles if !archive => Some("error.archive"),
            CopyFiles if empty && !marked => Some("error.source"),
            PasteFiles if !self.transfers.native && !self.has_session_files() => {
                Some("transfer.empty")
            }
            PasteFiles if archive && !self.transfers.native => Some("transfer.disk"),
            PasteFiles if archive && b.view.catalog.unsafe_reason.is_some() => {
                Some("extract.ambiguity")
            }
            PasteFiles if archive => b.view.catalog.update_block,
            Append if !archive => Some("error.archive"),
            Append if b.view.catalog.unsafe_reason.is_some() => Some("extract.ambiguity"),
            Append => b.view.catalog.update_block,
            Add if archive => Some("error.add"),
            Add if empty && !marked => Some("error.source"),
            Info if !archive && b.pos.marked.len() > 1 => Some("error.single"),
            Test | Extract
                if !archive && b.pos.marked.len() > 1 && self.batch_count().is_none() =>
            {
                Some("error.batch")
            }
            Test | Extract if !archive && self.batch_count().is_some() => None,
            Test | Info | Extract if !package => Some("error.archive"),
            Extract if archive && b.count() == 0 => Some("error.empty"),
            OpenArchive if b.row().is_none_or(|r| r.dir || r.link) => Some("nested.single"),
            Preview if b.row().is_none_or(|r| r.dir || r.staging || r.link) => {
                Some("error.preview")
            }
            Preview
                if archive
                    && b.row()
                        .is_some_and(|r| r.size.is_some_and(|s| s > viewer::MAX_STAGED)) =>
            {
                Some("viewer.limit")
            }
            Delete if !archive => Some("error.delete"),
            Delete if !marked => Some("error.mark"),
            Delete => b.view.catalog.delete_block,
            Mouse if !self.terminal => Some("usage.mouse"),
            Integration if !cfg!(feature = "integration") => Some("integration.full"),
            Locate if b.view.location.filter.is_none() || empty => Some("error.result"),
            Unfilter if b.view.location.filter.is_none() => Some("error.filter"),
            Select | Anchor if empty => Some("error.row"),
            Range if b.pos.anchor.is_none() || empty => Some("error.range"),
            _ => None,
        }
        .map(|id| self.language().text(id).to_owned())
    }
}
