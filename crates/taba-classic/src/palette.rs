//! Semantic colors shared by GPUI and the terminal's color quantizer.
use crate::Role;
use std::sync::LazyLock;

macro_rules! palette {
    ($($name:ident),*)=>{
        #[derive(Clone,Copy,Debug)]
        pub struct Palette {$(pub $name:u32),*}
        impl Palette {
            fn parse(data:&str)->Self {
                let mut map:std::collections::HashMap<String,String>=serde_json::from_str(data).expect("theme");
                Self {$($name:u32::from_str_radix(&map.remove(stringify!($name)).expect(stringify!($name)),16).expect("hex color")),*}
            }
        }
    }
}
palette!(
    window, panel, menu, input, text, secondary, disabled, focus, accent, on_accent, selected,
    marked, cursor, hover, pressed, border, divider, header, button, warning, error, alert,
    success, progress, fill, icon, title, shade, thumb, folder
);
static LIGHT: LazyLock<Palette> =
    LazyLock::new(|| Palette::parse(include_str!("../resources/themes/light.json")));
static DARK: LazyLock<Palette> =
    LazyLock::new(|| Palette::parse(include_str!("../resources/themes/dark.json")));
impl Palette {
    pub fn get(dark: bool) -> &'static Self {
        if dark { &DARK } else { &LIGHT }
    }
    pub fn colors(&self, role: Role) -> (u32, u32) {
        use Role::*;
        match role {
            Menu => (self.text, self.menu),
            Bar | Tool(_) => (self.text, self.panel),
            ToolOff(_) | Off => (self.disabled, self.panel),
            Head | Status => (self.text, self.header),
            Divider => (self.border, self.divider),
            Button => (self.text, self.button),
            Primary | Active => (self.on_accent, self.accent),
            Warn => (self.warning, self.alert),
            Error => (self.error, self.alert),
            Input | Editing => (self.text, self.input),
            Base | Row | Text | Popup => (self.text, self.window),
            Cursor => (self.text, self.cursor),
            Selected => (self.on_accent, self.selected),
            Marked => (self.text, self.marked),
            Folder => (self.folder, self.window),
            Muted => (self.secondary, self.window),
            Hint | Scroll => (self.secondary, self.panel),
            Title | Top => (self.on_accent, self.title),
            Thumb => (self.text, self.thumb),
            Progress => (self.success, self.progress),
            Shade => (self.text, self.window),
        }
    }
}

#[test]
fn additional_palette_uses_existing_semantic_roles() {
    let mut json: serde_json::Value =
        serde_json::from_str(include_str!("../resources/themes/light.json")).unwrap();
    json["error"] = "8f0730".into();
    json["selected"] = "2b2142".into();
    let theme = Palette::parse(&json.to_string());
    assert_eq!(theme.colors(Role::Error).0, 0x8f0730);
    assert_eq!(theme.colors(Role::Selected).1, 0x2b2142);
    assert_eq!(theme.colors(Role::Input), LIGHT.colors(Role::Input));
}
