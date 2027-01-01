//! Semantic colors shared by GPUI and the terminal's color quantizer.
use crate::Role;

macro_rules! palette {
    ($($name:ident),*)=>{
        #[derive(Clone,Copy,Debug,PartialEq,Eq,Hash,serde::Serialize,serde::Deserialize)]
        #[serde(try_from="Colors", into="Colors")]
        pub struct Palette {$(pub $name:u32),*}
        #[derive(serde::Serialize,serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Colors { $($name:String),* }
        impl From<Palette> for Colors {
            fn from(p:Palette)->Self {
                Self {$($name:format!("{:0width$x}", p.$name,width=digits(stringify!($name)))),*}
            }
        }
        impl TryFrom<Colors> for Palette {
            type Error=&'static str;
            fn try_from(colors:Colors)->Result<Self,Self::Error>{
                let p=Self {$($name:hex(stringify!($name),&colors.$name)?),*};
                p.readable().then_some(p).ok_or("contrast")
            }
        }
        impl Palette {
            pub(crate) fn parse(data:&str)->Self {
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
impl Palette {
    pub(crate) fn is_dark(self) -> bool {
        luminance(self.window) < luminance(self.text)
    }
    fn readable(self) -> bool {
        let check = |ink, surfaces: &[u32]| {
            surfaces.iter().all(|&bg| {
                let (a, b) = (luminance(ink) + 0.05, luminance(bg) + 0.05);
                a.max(b) / a.min(b) >= 4.5
            })
        };
        check(
            self.text,
            &[
                self.window,
                self.panel,
                self.menu,
                self.input,
                self.cursor,
                self.marked,
                self.hover,
                self.pressed,
                self.button,
                self.header,
            ],
        ) && check(self.secondary, &[self.window, self.panel])
            && check(self.disabled, &[self.panel])
            && check(self.icon, &[self.panel, self.menu])
            && check(self.folder, &[self.window])
            && check(self.on_accent, &[self.accent, self.selected, self.title])
            && check(self.error, &[self.alert])
            && check(self.warning, &[self.alert])
            && check(self.success, &[self.progress, self.fill])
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

fn digits(key: &str) -> usize {
    if key == "shade" { 8 } else { 6 }
}
fn hex(key: &'static str, s: &str) -> Result<u32, &'static str> {
    if s.len() != digits(key) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(key);
    }
    u32::from_str_radix(s, 16).map_err(|_| key)
}
fn luminance(color: u32) -> f64 {
    let linear = |shift: u32| {
        let c = f64::from((color >> shift) & 255) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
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
    assert_eq!(
        theme.colors(Role::Input),
        crate::ThemeChoice::Light.palette(false).colors(Role::Input)
    );
}

#[test]
fn custom_palette_requires_a_complete_readable_color_set() {
    let light = include_str!("../resources/themes/light.json");
    let p: Palette = serde_json::from_str(light).unwrap();
    assert_eq!(
        serde_json::from_str::<Palette>(&serde_json::to_string(&p).unwrap()).unwrap(),
        p
    );
    for bad in [
        light.replace("1b2c3c", "ffffff"),
        light.replace("1b2c3c", "+00000"),
        light.replacen('{', "{\"text\":\"000000\",", 1),
        light.replace("\"text\"", "\"unknown\""),
    ] {
        assert!(serde_json::from_str::<Palette>(&bad).is_err());
    }
}
