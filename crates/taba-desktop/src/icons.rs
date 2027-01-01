//! Pinned Microsoft Fluent UI System Icons. See resources/fluent/manifest.json.
use gpui::{App, RenderImage};
use std::{collections::HashMap, sync::Arc};
use taba_classic::{Cmd, Glyph, ThemeChoice};
type Image = Arc<RenderImage>;

fn menu(cmd: Cmd) -> &'static str {
    match cmd {
        Cmd::NewTab => include_str!("../resources/fluent/ic_fluent_folder_add_16_regular.svg"),
        Cmd::DuplicateTab => {
            include_str!("../resources/fluent/ic_fluent_clipboard_checkmark_16_regular.svg")
        }
        Cmd::CloseTab => include_str!("../resources/fluent/ic_fluent_sign_out_24_regular.svg"),
        Cmd::ReopenTab => include_str!("../resources/fluent/ic_fluent_history_16_regular.svg"),
        Cmd::PrevTab => include_str!("../resources/fluent/ic_fluent_arrow_left_16_regular.svg"),
        Cmd::NextTab => include_str!("../resources/fluent/ic_fluent_arrow_right_16_regular.svg"),
        Cmd::TabLeft => include_str!("../resources/fluent/ic_fluent_arrow_left_16_regular.svg"),
        Cmd::TabRight => include_str!("../resources/fluent/ic_fluent_arrow_right_16_regular.svg"),
        Cmd::DetachTab => include_str!("../resources/fluent/ic_fluent_open_16_regular.svg"),
        Cmd::Tree => include_str!("../resources/fluent/ic_fluent_folder_16_regular.svg"),
        Cmd::Favorite => include_str!("../resources/fluent/ic_fluent_flag_16_regular.svg"),
        Cmd::Favorites => include_str!("../resources/fluent/ic_fluent_folder_open_16_regular.svg"),
        Cmd::SaveSession => {
            include_str!("../resources/fluent/ic_fluent_clipboard_checkmark_16_regular.svg")
        }
        Cmd::RestoreSession => include_str!("../resources/fluent/ic_fluent_history_16_regular.svg"),
        Cmd::Rename => include_str!("../resources/fluent/ic_fluent_edit_16_regular.svg"),
        Cmd::CutFiles => include_str!("../resources/fluent/ic_fluent_arrow_right_16_regular.svg"),
        Cmd::CopyToTab => {
            include_str!("../resources/fluent/ic_fluent_clipboard_checkmark_16_regular.svg")
        }
        Cmd::MoveToTab => include_str!("../resources/fluent/ic_fluent_folder_open_16_regular.svg"),
        Cmd::CopyFiles => {
            include_str!("../resources/fluent/ic_fluent_clipboard_checkmark_16_regular.svg")
        }
        Cmd::PasteFiles => include_str!("../resources/fluent/ic_fluent_folder_add_16_regular.svg"),
        Cmd::OpenArchive => include_str!("../resources/fluent/ic_fluent_open_16_regular.svg"),
        Cmd::OpenWith => include_str!("../resources/fluent/ic_fluent_edit_16_regular.svg"),
        Cmd::Append => include_str!("../resources/fluent/ic_fluent_folder_add_16_regular.svg"),
        Cmd::Edits => include_str!("../resources/fluent/ic_fluent_history_16_regular.svg"),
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
        Cmd::Salvage => include_str!("../resources/fluent/ic_fluent_arrow_download_16_regular.svg"),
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
        Cmd::Integration => include_str!("../resources/fluent/ic_fluent_settings_16_regular.svg"),
        Cmd::Layout => include_str!("../resources/fluent/ic_fluent_table_settings_16_regular.svg"),
        Cmd::Reset => include_str!("../resources/fluent/ic_fluent_arrow_reset_24_regular.svg"),
        Cmd::Mouse => include_str!("../resources/fluent/ic_fluent_cursor_16_regular.svg"),
        Cmd::CycleTheme => {
            include_str!("../resources/fluent/ic_fluent_circle_half_fill_16_regular.svg")
        }
        Cmd::CycleLanguage => {
            include_str!("../resources/fluent/ic_fluent_translate_16_regular.svg")
        }
        Cmd::Help => include_str!("../resources/fluent/ic_fluent_question_circle_16_regular.svg"),
        Cmd::About => include_str!("../resources/fluent/ic_fluent_info_16_regular.svg"),
    }
}
const TOOL_IMAGES: &[(Cmd, &str)] = &[
    (
        Cmd::Add,
        include_str!("../resources/fluent/ic_fluent_add_circle_32_color.svg"),
    ),
    (
        Cmd::Extract,
        include_str!("../resources/fluent/ic_fluent_arrow_square_down_32_color.svg"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn check_pixels(image: &Image, side: i32, gradient: bool) {
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (side, side));
        let (pixels, rest) = image.as_bytes(0).unwrap().as_chunks::<4>();
        assert!(rest.is_empty());
        assert!(pixels.iter().any(|p| p[3] == 0));
        assert!(pixels.iter().any(|p| p[3] > 0 && p[3] < 255));
        if gradient {
            let colors: HashSet<_> = pixels.iter().filter(|p| p[3] == 255).collect();
            assert!(colors.len() > 8, "lost SVG gradient or mask");
        }
    }

    #[gpui::test]
    fn fluent_preserves_color_alpha_and_logical_size(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            for scale in [1., 1.25, 2.] {
                let light = Icons::new(cx, ThemeChoice::Light, scale);
                let dark = Icons::new(cx, ThemeChoice::Dark, scale);
                let small = (16. * scale * gpui::SMOOTH_SVG_SCALE_FACTOR) as i32;
                assert_eq!(light.menu.len(), taba_classic::COMMANDS.len());
                for (cmd, icon) in &light.menu {
                    check_pixels(icon, small, false);
                    assert_ne!(icon.as_bytes(0), dark.menu[cmd].as_bytes(0), "{cmd:?}");
                }
                for (cmd, svg) in TOOL_IMAGES {
                    let icon = &light.tools[cmd];
                    let gradient = svg.contains("url(#");
                    check_pixels(icon, 2 * small, gradient);
                    assert_eq!(
                        icon.as_bytes(0) == dark.tools[cmd].as_bytes(0),
                        gradient,
                        "{cmd:?}"
                    );
                }
                for (kind, svg) in FILE_IMAGES {
                    check_pixels(&light.files[kind], small, svg.contains("url(#"));
                }
            }
        });
    }
}
