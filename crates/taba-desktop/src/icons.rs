//! Pinned Microsoft Fluent UI System Icons. See resources/fluent/manifest.json.
use gpui::{App, RenderImage};
use std::{collections::HashMap, sync::Arc};
use taba_classic::{Cmd, Glyph, ThemeChoice};
type Image = Arc<RenderImage>;

fn menu(cmd: Cmd) -> &'static str {
    match cmd {
        Cmd::Open => include_str!("../resources/fluent/ic_fluent_folder_open_16_regular.svg"),
        Cmd::Enter => include_str!("../resources/fluent/ic_fluent_open_16_regular.svg"),
        Cmd::Up => include_str!("../resources/fluent/ic_fluent_arrow_up_16_regular.svg"),
        Cmd::Back => include_str!("../resources/fluent/ic_fluent_arrow_left_16_regular.svg"),
        Cmd::Next => include_str!("../resources/fluent/ic_fluent_arrow_right_16_regular.svg"),
        Cmd::Address => include_str!("../resources/fluent/ic_fluent_edit_16_regular.svg"),
        Cmd::History => include_str!("../resources/fluent/ic_fluent_history_16_regular.svg"),
        Cmd::Refresh => {
            include_str!("../resources/fluent/ic_fluent_arrow_clockwise_16_regular.svg")
        }
        Cmd::Exit => include_str!("../resources/fluent/ic_fluent_sign_out_24_regular.svg"),
        Cmd::Add => include_str!("../resources/fluent/ic_fluent_folder_add_16_regular.svg"),
        Cmd::Extract => include_str!("../resources/fluent/ic_fluent_arrow_download_16_regular.svg"),
        Cmd::Test => {
            include_str!("../resources/fluent/ic_fluent_clipboard_checkmark_16_regular.svg")
        }
        Cmd::Preview => include_str!("../resources/fluent/ic_fluent_eye_16_regular.svg"),
        Cmd::Delete => include_str!("../resources/fluent/ic_fluent_delete_16_regular.svg"),
        Cmd::Find => include_str!("../resources/fluent/ic_fluent_search_16_regular.svg"),
        Cmd::Info => include_str!("../resources/fluent/ic_fluent_info_16_regular.svg"),
        Cmd::Locate => include_str!("../resources/fluent/ic_fluent_folder_search_16_regular.svg"),
        Cmd::Actions => {
            include_str!("../resources/fluent/ic_fluent_more_horizontal_16_regular.svg")
        }
        Cmd::Repair => include_str!("../resources/fluent/ic_fluent_wrench_16_regular.svg"),
        Cmd::Tasks => {
            include_str!("../resources/fluent/ic_fluent_document_bullet_list_16_regular.svg")
        }
        Cmd::Select => {
            include_str!("../resources/fluent/ic_fluent_checkbox_checked_16_regular.svg")
        }
        Cmd::All => include_str!("../resources/fluent/ic_fluent_select_all_on_16_regular.svg"),
        Cmd::Clear => include_str!("../resources/fluent/ic_fluent_select_all_off_16_regular.svg"),
        Cmd::Invert => {
            include_str!("../resources/fluent/ic_fluent_checkbox_indeterminate_16_regular.svg")
        }
        Cmd::Anchor => include_str!("../resources/fluent/ic_fluent_flag_16_regular.svg"),
        Cmd::Range => include_str!("../resources/fluent/ic_fluent_select_object_16_regular.svg"),
        Cmd::Filter => include_str!("../resources/fluent/ic_fluent_filter_16_regular.svg"),
        Cmd::Unfilter => {
            include_str!("../resources/fluent/ic_fluent_filter_dismiss_16_regular.svg")
        }
        Cmd::Settings => include_str!("../resources/fluent/ic_fluent_settings_16_regular.svg"),
        Cmd::Layout => include_str!("../resources/fluent/ic_fluent_table_settings_16_regular.svg"),
        Cmd::Reset => include_str!("../resources/fluent/ic_fluent_arrow_reset_24_regular.svg"),
        Cmd::Mouse => include_str!("../resources/fluent/ic_fluent_cursor_16_regular.svg"),
        Cmd::Help => include_str!("../resources/fluent/ic_fluent_question_circle_16_regular.svg"),
        Cmd::About => include_str!("../resources/fluent/ic_fluent_info_16_regular.svg"),
    }
}
const TOOL_IMAGES: &[(Cmd, &str)] = &[
    (
        Cmd::Add,
        include_str!("../resources/fluent/ic_fluent_folder_add_24_regular.svg"),
    ),
    (
        Cmd::Extract,
        include_str!("../resources/fluent/ic_fluent_arrow_download_24_regular.svg"),
    ),
    (
        Cmd::Test,
        include_str!("../resources/fluent/ic_fluent_checkmark_circle_32_color.svg"),
    ),
    (
        Cmd::Preview,
        include_str!("../resources/fluent/ic_fluent_document_text_32_color.svg"),
    ),
    (
        Cmd::Delete,
        include_str!("../resources/fluent/ic_fluent_delete_24_regular.svg"),
    ),
    (
        Cmd::Find,
        include_str!("../resources/fluent/ic_fluent_search_24_regular.svg"),
    ),
    (
        Cmd::Info,
        include_str!("../resources/fluent/ic_fluent_info_24_regular.svg"),
    ),
];
const FILE_IMAGES: &[(Glyph, &str)] = &[
    (
        Glyph::Up,
        include_str!("../resources/fluent/ic_fluent_arrow_up_16_regular.svg"),
    ),
    (
        Glyph::Folder,
        include_str!("../resources/fluent/ic_fluent_folder_16_regular.svg"),
    ),
    (
        Glyph::File,
        include_str!("../resources/fluent/ic_fluent_document_24_color.svg"),
    ),
    (
        Glyph::Archive,
        include_str!("../resources/fluent/ic_fluent_archive_16_regular.svg"),
    ),
    (
        Glyph::Locked,
        include_str!("../resources/fluent/ic_fluent_document_lock_24_color.svg"),
    ),
];

pub struct Icons {
    pub tools: HashMap<Cmd, Image>,
    pub files: HashMap<Glyph, Image>,
    pub menu: HashMap<Cmd, Image>,
    pub active: HashMap<Cmd, Image>,
}
impl Icons {
    /// GPUI keeps a separate atlas for images already painted in the window.
    /// Discard the old scale once both frames have stopped using its sprites.
    pub fn release(self, window: &mut gpui::Window) {
        for image in self
            .tools
            .into_values()
            .chain(self.files.into_values())
            .chain(self.menu.into_values())
            .chain(self.active.into_values())
        {
            let _ = window.drop_image(image);
        }
    }

    pub fn new(cx: &App, theme: ThemeChoice, scale: f32) -> Self {
        let p = theme.palette(false);
        let render = |svg: &str, side: f32, color: u32| {
            let size = svg
                .split_once("width=\"")
                .and_then(|(_, v)| v.split_once('"'))
                .and_then(|(v, _)| v.parse::<f32>().ok())
                .unwrap_or(side);
            let source = if svg.contains("url(#") {
                svg.to_owned()
            } else {
                svg.replace("#212121", &format!("#{color:06x}"))
            };
            cx.svg_renderer()
                .render_single_frame(source.as_bytes(), scale.clamp(1., 4.) * side / size)
                .expect("checked Fluent icon")
        };
        let commands = |color| {
            taba_classic::COMMANDS
                .iter()
                .map(|&cmd| (cmd, render(menu(cmd), 16., color)))
                .collect()
        };
        Self {
            tools: TOOL_IMAGES
                .iter()
                .map(|&(cmd, svg)| {
                    (
                        cmd,
                        render(svg, 32., if cmd == Cmd::Delete { p.error } else { p.icon }),
                    )
                })
                .collect(),
            files: FILE_IMAGES
                .iter()
                .map(|&(kind, svg)| (kind, render(svg, 16., p.icon)))
                .collect(),
            menu: commands(p.icon),
            active: commands(p.on_accent),
        }
    }
}
