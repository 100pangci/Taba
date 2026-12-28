use crate::*;
pub const MENUS: [&str; 5] = ["文件", "命令", "工具", "选项", "帮助"];
macro_rules! commands {
    ($($id:ident,$name:literal,$menu:literal,$shortcut:literal,[$($key:literal),*];)*)=>{
        #[derive(Clone,Copy,Debug,PartialEq,Eq,Hash)]
        pub enum Cmd {$($id),*}
        pub const COMMANDS:&[Cmd]=&[$(Cmd::$id),*];
        impl Cmd {
            pub fn id(self)->&'static str {match self {$(Self::$id=>stringify!($id)),*}}
            pub fn label(self)->&'static str {match self {$(Self::$id=>$name),*}}
            pub fn menu(self)->usize {match self {$(Self::$id=>$menu),*}}
            pub fn hint(self)->&'static str {match self {$(Self::$id=>$shortcut),*}}
            pub fn keys(self)->&'static [&'static str] {match self {$(Self::$id=>&[$($key),*]),*}}
        }
    }
}
commands! {
    Open,"打开…",0,"Ctrl+O",["ctrl-o"];
    Enter,"进入或预览",0,"Enter",["enter"];
    Up,"上一级",0,"Backspace",["backspace"];
    Back,"后退",0,"Alt+←",["alt-left"];
    Next,"前进",0,"Alt+→",["alt-right"];
    Address,"编辑地址",0,"Ctrl+L",["ctrl-l"];
    History,"地址历史",0,"Alt+↓",["alt-down"];
    Refresh,"刷新",0,"F5",["f5"];
    Exit,"退出",0,"",[];
    Add,"添加",1,"Alt+A / F2",["alt-a","f2"];
    Extract,"解压到",1,"Alt+E / F6",["alt-e","f6"];
    Test,"测试",1,"Alt+T / F7",["alt-t","f7"];
    Preview,"查看",1,"Alt+V / F4",["alt-v","f4"];
    Delete,"删除",1,"Delete",["delete"];
    Find,"查找",1,"Ctrl+F / F3",["ctrl-f","f3"];
    Info,"信息",1,"Alt+Enter",["alt-enter"];
    Locate,"定位所在目录",1,"",[];
    Actions,"操作菜单",1,"Shift+F10",["shift-f10","menu","contextmenu"];
    Tasks,"任务列表",2,"F8",["f8"];
    Select,"切换标记",2,"Space",["space"];
    All,"全选",2,"Ctrl+A",["ctrl-a"];
    Clear,"取消全选",2,"",[];
    Invert,"反选",2,"",[];
    Anchor,"设置范围起点",2,"",[];
    Range,"选择至当前行",2,"",[];
    Filter,"当前目录过滤",2,"",[];
    Unfilter,"返回查找前",2,"",[];
    Settings,"设置…",3,"",[];
    Layout,"显示与排序…",3,"",[];
    Reset,"恢复默认布局",3,"",[];
    Mouse,"捕获鼠标",3,"Ctrl+G",["ctrl-g"];
    Help,"按键与帮助",4,"F1",["f1"];
    About,"关于 Taba",4,"",[];
}
impl Cmd {
    pub fn displayed_keys(self, terminal: bool) -> &'static str {
        match (self, terminal) {
            (Self::Exit, true) => "F10 / q",
            (Self::Exit, false) => "Alt+F4",
            _ => self.hint(),
        }
    }
    pub fn footer(self) -> String {
        let label = match self {
            Self::Help => "帮助",
            Self::Tasks => "任务",
            _ => self.label(),
        };
        let key = self
            .displayed_keys(true)
            .split(" / ")
            .find(|k| k.starts_with('F'))
            .unwrap_or("");
        format!("{key} {label}")
    }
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
    pub fn commands(&self, menu: Menu) -> Vec<Cmd> {
        use Cmd::*;
        match menu {
            Menu::Main(n) => COMMANDS
                .iter()
                .copied()
                .filter(|&cmd| cmd.menu() == n && (self.terminal || cmd != Mouse))
                .collect(),
            Menu::Context => vec![
                Enter, Extract, Add, Test, Preview, Delete, Find, Info, Locate, Select, Anchor,
                Range, All, Clear, Invert,
            ],
            Menu::Blank => vec![Up, Refresh, Open, Find, Layout, Tasks, Settings, Help],
            Menu::More => TOOLBAR.to_vec(),
        }
    }
    pub fn reason(&self, cmd: Cmd) -> Option<String> {
        use Cmd::*;
        let b = &self.browser;
        let marked = !b.pos.marked.is_empty();
        let archive = b.archive().is_some();
        let package = archive || b.package_row().is_some();
        let empty = b.row().is_none();
        if matches!(cmd, Extract | Delete)
            && let Some(reason) = &b.view.catalog.unsafe_reason
        {
            return Some(reason.clone());
        }
        if self.job.is_some() && matches!(cmd, Add | Extract | Delete | Test | Preview | Info) {
            return Some("请先处理进行中的任务".into());
        }
        match cmd {
            Up if !b.can_up() => Some("已在磁盘根目录"),
            History if !b.has_history() => Some("尚未访问其他位置"),
            Back if b.back.is_empty() => Some("没有更早的位置"),
            Next if b.forward.is_empty() => Some("没有后续位置"),
            Add if archive => Some("请返回磁盘选择来源"),
            Add if empty && !marked => Some("请选择来源"),
            Info if !archive && b.pos.marked.len() > 1 => Some("请只勾选一个压缩包"),
            Test | Extract
                if !archive && b.pos.marked.len() > 1 && self.batch_targets().is_none() =>
            {
                Some("请只勾选压缩包或目录进行批量处理")
            }
            Test | Extract if !archive && self.batch_targets().is_some() => None,
            Test | Info | Extract if !package => Some("请选择压缩包"),
            Extract if archive && b.count() == 0 => Some("目录为空"),
            Preview if b.row().is_none_or(|r| r.dir) => Some("请选择文本文件"),
            Delete if !archive => Some("仅删除包内条目"),
            Delete if !marked => Some("请先勾选包内条目"),
            Delete => b.view.catalog.delete_block,
            Mouse if !self.terminal => Some("鼠标捕获开关仅用于终端"),
            Locate if b.view.location.filter.is_none() || empty => Some("请选择查找结果"),
            Unfilter if b.view.location.filter.is_none() => Some("未在查找结果中"),
            Select | Anchor if empty => Some("请选择有效行"),
            Range if b.pos.anchor.is_none() || empty => Some("请先设定起点与终点"),
            _ => None,
        }
        .map(str::to_owned)
    }
}
