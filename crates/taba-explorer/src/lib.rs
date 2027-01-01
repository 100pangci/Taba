pub mod protocol;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Action {
    Open,
    ExtractHere,
    ExtractNamed,
    Extract,
    Add,
    QuickAdd,
}

impl Action {
    pub const ALL: [Self; 6] = [
        Self::Open,
        Self::ExtractHere,
        Self::ExtractNamed,
        Self::Extract,
        Self::Add,
        Self::QuickAdd,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::ExtractHere => "extract-here",
            Self::ExtractNamed => "extract-named",
            Self::Extract => "extract",
            Self::Add => "add",
            Self::QuickAdd => "quick-add",
        }
    }

    pub const fn clsid(self) -> u128 {
        match self {
            Self::Open => 0xB749B42A5E1144E9A2C1E75AA4490D01,
            Self::ExtractHere => 0xB749B42A5E1144E9A2C1E75AA4490D02,
            Self::ExtractNamed => 0xB749B42A5E1144E9A2C1E75AA4490D03,
            Self::Extract => 0xB749B42A5E1144E9A2C1E75AA4490D04,
            Self::Add => 0xB749B42A5E1144E9A2C1E75AA4490D05,
            Self::QuickAdd => 0xB749B42A5E1144E9A2C1E75AA4490D06,
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "open" => Some(Self::Open),
            "extract-here" => Some(Self::ExtractHere),
            "extract-named" => Some(Self::ExtractNamed),
            "extract" => Some(Self::Extract),
            "add" => Some(Self::Add),
            "quick-add" => Some(Self::QuickAdd),
            _ => None,
        }
    }

    pub const fn from_clsid(clsid: u128) -> Option<Self> {
        match clsid {
            0xB749B42A5E1144E9A2C1E75AA4490D01 => Some(Self::Open),
            0xB749B42A5E1144E9A2C1E75AA4490D02 => Some(Self::ExtractHere),
            0xB749B42A5E1144E9A2C1E75AA4490D03 => Some(Self::ExtractNamed),
            0xB749B42A5E1144E9A2C1E75AA4490D04 => Some(Self::Extract),
            0xB749B42A5E1144E9A2C1E75AA4490D05 => Some(Self::Add),
            0xB749B42A5E1144E9A2C1E75AA4490D06 => Some(Self::QuickAdd),
            _ => None,
        }
    }

    pub fn title_for_language(self, language_id: u16) -> &'static str {
        let titles = match self {
            Self::Open => [
                "Open with Taba",
                "用 Taba 打开",
                "使用 Taba 開啟",
                "Taba で開く",
            ],
            Self::ExtractHere => [
                "Extract here",
                "解压到当前位置",
                "解壓縮至目前位置",
                "ここに展開",
            ],
            Self::ExtractNamed => [
                "Extract to named folder",
                "解压到同名文件夹",
                "解壓縮至同名資料夾",
                "同名フォルダーに展開",
            ],
            Self::Extract => [
                "Extract files…",
                "解压文件…",
                "解壓縮檔案…",
                "ファイルを展開…",
            ],
            Self::Add => [
                "Add to archive…",
                "添加到压缩包…",
                "加入壓縮檔…",
                "圧縮ファイルに追加…",
            ],
            Self::QuickAdd => ["Quick add", "快速压缩", "快速壓縮", "クイック圧縮"],
        };
        match language_id {
            0x0004 | 0x0804 | 0x1004 => titles[1],
            0x0404 | 0x0C04 | 0x1404 | 0x7C04 => titles[2],
            0x0011 | 0x0411 => titles[3],
            _ => titles[0],
        }
    }
}

#[cfg(windows)]
mod windows;

#[cfg(test)]
mod tests {
    use super::Action;

    #[test]
    fn action_keys_and_class_ids_are_fixed_and_ordered() {
        let expected = [
            ("open", 0xB749B42A5E1144E9A2C1E75AA4490D01),
            ("extract-here", 0xB749B42A5E1144E9A2C1E75AA4490D02),
            ("extract-named", 0xB749B42A5E1144E9A2C1E75AA4490D03),
            ("extract", 0xB749B42A5E1144E9A2C1E75AA4490D04),
            ("add", 0xB749B42A5E1144E9A2C1E75AA4490D05),
            ("quick-add", 0xB749B42A5E1144E9A2C1E75AA4490D06),
        ];

        for (action, (key, clsid)) in Action::ALL.into_iter().zip(expected) {
            assert_eq!(action.key(), key);
            assert_eq!(action.clsid(), clsid);
            assert_eq!(Action::from_key(key), Some(action));
            assert_eq!(Action::from_clsid(clsid), Some(action));
        }
        assert_eq!(Action::from_key("unknown"), None);
        assert_eq!(Action::from_clsid(0), None);
    }

    #[test]
    fn menu_titles_follow_the_windows_ui_language() {
        let expected = [
            [
                "Open with Taba",
                "用 Taba 打开",
                "使用 Taba 開啟",
                "Taba で開く",
            ],
            [
                "Extract here",
                "解压到当前位置",
                "解壓縮至目前位置",
                "ここに展開",
            ],
            [
                "Extract to named folder",
                "解压到同名文件夹",
                "解壓縮至同名資料夾",
                "同名フォルダーに展開",
            ],
            [
                "Extract files…",
                "解压文件…",
                "解壓縮檔案…",
                "ファイルを展開…",
            ],
            [
                "Add to archive…",
                "添加到压缩包…",
                "加入壓縮檔…",
                "圧縮ファイルに追加…",
            ],
            ["Quick add", "快速压缩", "快速壓縮", "クイック圧縮"],
        ];

        for (action, titles) in Action::ALL.into_iter().zip(expected) {
            for language_id in [0x0409, 0x0809, 0x040C, 0x0000] {
                assert_eq!(action.title_for_language(language_id), titles[0]);
            }
            for language_id in [0x0004, 0x0804, 0x1004] {
                assert_eq!(action.title_for_language(language_id), titles[1]);
            }
            for language_id in [0x0404, 0x0C04, 0x1404, 0x7C04] {
                assert_eq!(action.title_for_language(language_id), titles[2]);
            }
            for language_id in [0x0011, 0x0411] {
                assert_eq!(action.title_for_language(language_id), titles[3]);
            }
        }
    }

    #[test]
    fn manifest_fragments_include_directories_only_for_open_and_add_actions() {
        let fragments = [
            include_str!("../../../packaging/windows/action-open.xml"),
            include_str!("../../../packaging/windows/action-extract-here.xml"),
            include_str!("../../../packaging/windows/action-extract-named.xml"),
            include_str!("../../../packaging/windows/action-extract.xml"),
            include_str!("../../../packaging/windows/action-add.xml"),
            include_str!("../../../packaging/windows/action-quick-add.xml"),
        ];

        for (action, fragment) in Action::ALL.into_iter().zip(fragments) {
            let directory_count = usize::from(matches!(
                action,
                Action::Open | Action::Add | Action::QuickAdd
            ));
            assert_eq!(fragment.matches("Type=\"*\"").count(), 1);
            assert_eq!(
                fragment.matches("Type=\"Directory\"").count(),
                directory_count,
                "{}",
                action.key()
            );
            let class_id = format!("{:032X}", action.clsid());
            let class_id = format!(
                "{}-{}-{}-{}-{}",
                &class_id[..8],
                &class_id[8..12],
                &class_id[12..16],
                &class_id[16..20],
                &class_id[20..]
            );
            assert!(fragment.contains(&format!("Id=\"{class_id}\"")));
            assert_eq!(
                fragment.matches(&format!("Clsid=\"{class_id}\"")).count(),
                1 + directory_count
            );
        }
    }
}
