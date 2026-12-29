//! Type-only lookup. No archive entry, user filename or absolute source path is
//! passed to a system service. The UI always has a synchronous built-in fallback.
use gpui::{App, RenderImage};
use std::{
    collections::HashMap,
    sync::{Arc, mpsc},
};
use taba_classic::{Decoration, Glyph, Scene, ThemeChoice};

type Image = Arc<RenderImage>;
const LIMIT: usize = 128;
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    // The empty value is reserved for directories. Regular extensions are
    // always non-empty, including for files whose names start with a dot.
    extension: String,
    theme: ThemeChoice,
    side: u32,
}

fn extension(name: &str) -> Option<String> {
    let (_, ext) = name.rsplit_once('.')?;
    (!ext.is_empty() && ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| ext.to_ascii_lowercase())
}
pub struct FileIcons {
    request: mpsc::SyncSender<Key>,
    replies: mpsc::Receiver<(Key, Option<Image>)>,
    cache: HashMap<Key, Option<Image>>,
    pending: std::collections::HashSet<Key>,
    theme: ThemeChoice,
    side: u32,
}
impl FileIcons {
    pub fn new(cx: &App) -> Self {
        let (request, rx) = mpsc::sync_channel::<Key>(32);
        let (tx, replies) = mpsc::channel();
        #[cfg(target_os = "linux")]
        let renderer = cx.svg_renderer();
        #[cfg(windows)]
        let _ = cx;
        std::thread::spawn(move || {
            #[cfg(target_os = "linux")]
            let desktop = linux::Desktop::read();
            for key in rx {
                #[cfg(target_os = "linux")]
                let icon = desktop.icon(&key, &renderer);
                #[cfg(windows)]
                let icon = windows_icon(&key);
                if tx.send((key, icon)).is_err() {
                    break;
                }
            }
        });
        Self {
            request,
            replies,
            cache: HashMap::new(),
            pending: Default::default(),
            theme: ThemeChoice::Light,
            side: 16,
        }
    }
    pub fn stats(&self) -> (usize, usize, usize) {
        (
            self.cache.len(),
            self.pending.len(),
            self.cache.values().flatten().count(),
        )
    }
    pub fn poll(&mut self, window: &mut gpui::Window) -> bool {
        let mut changed = false;
        while let Ok((key, value)) = self.replies.try_recv() {
            self.pending.remove(&key);
            if key.theme != self.theme || key.side != self.side {
                continue;
            }
            if self.cache.len() >= LIMIT
                && let Some(old) = self.cache.keys().next().cloned()
                && let Some(Some(image)) = self.cache.remove(&old)
            {
                let _ = window.drop_image(image);
            }
            self.cache.insert(key, value);
            changed = true;
        }
        changed
    }
    fn key(&self, name: &str, glyph: Glyph) -> Option<Key> {
        Some(Key {
            extension: match glyph {
                Glyph::Folder => String::new(),
                Glyph::File | Glyph::Archive => extension(name)?,
                Glyph::Locked | Glyph::Up => return None,
            },
            theme: self.theme,
            side: self.side,
        })
    }
    pub fn prepare(&mut self, scene: &Scene, theme: ThemeChoice, scale: f32) {
        self.theme = theme;
        self.side = (16. * scale).round().clamp(16., 64.) as u32;
        for tile in &scene.tiles {
            if let Decoration::File(glyph) = tile.decoration
                && let Some(key) = self.key(&tile.text, glyph)
                && !self.cache.contains_key(&key)
                && !self.pending.contains(&key)
                && self.request.try_send(key.clone()).is_ok()
            {
                self.pending.insert(key);
            }
        }
    }
    pub fn get(&self, name: &str, glyph: Glyph) -> Option<&Image> {
        // Recompute the type from the *current* row, never from an old row index.
        self.cache.get(&self.key(name, glyph)?)?.as_ref()
    }
}
#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{fs, path::PathBuf};

    // Breeze shares gradients by local fragment ID. Check parsed attributes
    // (including xlink:href) so spaces and XML escaping cannot hide a path.
    fn local_svg(svg: &str) -> bool {
        let Ok(doc) = roxmltree::Document::parse(svg) else {
            return false;
        };
        doc.descendants().filter(|n| n.is_element()).all(|n| {
            !matches!(
                n.tag_name().name(),
                "image" | "feImage" | "script" | "foreignObject"
            ) && n.attributes().all(|attr| {
                attr.name() != "href"
                    || attr
                        .value()
                        .strip_prefix('#')
                        .is_some_and(|id| !id.is_empty())
            })
        })
    }

    #[test]
    fn only_local_fragments_in_desktop_icons() {
        let svg = |s: &str| format!(r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink">{s}</svg>"#);
        assert!(local_svg(&svg(
            r##"<linearGradient xlink:href="#color"/>"##
        )));
        assert!(local_svg(&svg("<use href = '#symbol'/>")));
        for item in [
            "<use href = '/tmp/icon.svg'/>",
            "<use xlink:href='&#47;tmp/icon.svg'/>",
            "<use href='https://example.invalid/icon.svg#color'/>",
            "<image href='#icon'/>",
            "<feImage/>",
            "<script/>",
            "<invalid",
        ] {
            assert!(!local_svg(&svg(item)));
        }
    }

    pub(super) struct Desktop {
        theme: Option<String>,
        types: HashMap<String, String>,
    }
    impl Desktop {
        pub(super) fn read() -> Self {
            let theme = taba_classic::xdg_config_home()
                .and_then(|base| fs::read_to_string(base.join("kdeglobals")).ok())
                .and_then(|s| {
                    s.split("[Icons]")
                        .nth(1)?
                        .lines()
                        .take_while(|l| !l.starts_with('['))
                        .find_map(|l| l.strip_prefix("Theme=").map(str::to_owned))
                })
                .filter(|s| {
                    !s.is_empty()
                        && !s.starts_with('.')
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                });
            let mut types = HashMap::new();
            for line in fs::read_to_string("/usr/share/mime/globs2")
                .unwrap_or_default()
                .lines()
            {
                let mut parts = line.split(':');
                if let (Some(_), Some(mime), Some(glob)) =
                    (parts.next(), parts.next(), parts.next())
                    && let Some(ext) = glob.strip_prefix("*.")
                    && mime
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/+.-".contains(&b))
                {
                    types
                        .entry(ext.to_ascii_lowercase())
                        .or_insert_with(|| mime.replace('/', "-"));
                }
            }
            Self { theme, types }
        }
        pub(super) fn icon(&self, key: &Key, renderer: &gpui::SvgRenderer) -> Option<Image> {
            let (context, mime) = if key.extension.is_empty() {
                ("places", "folder")
            } else {
                ("mimetypes", self.types.get(&key.extension)?.as_str())
            };
            let default = if key.theme.dark(false) {
                "breeze-dark"
            } else {
                "breeze"
            };
            for theme in [
                self.theme.as_deref(),
                Some(default),
                Some("Adwaita"),
                Some("hicolor"),
            ]
            .into_iter()
            .flatten()
            {
                let base = PathBuf::from("/usr/share/icons").join(theme);
                let sizes = match key.side {
                    ..=18 => [16, 22, 24, 32],
                    19..=22 => [22, 24, 16, 32],
                    23..=26 => [24, 22, 32, 16],
                    _ => [32, 24, 22, 16],
                };
                let folders = sizes.into_iter().flat_map(|size| {
                    [
                        format!("{context}/{size}"),
                        format!("{size}x{size}/{context}"),
                    ]
                });
                for folder in folders.chain([format!("scalable/{context}")]) {
                    let path = base.join(folder).join(format!("{mime}.svg"));
                    let Ok(real) = fs::canonicalize(path) else {
                        continue;
                    };
                    if !real.starts_with("/usr/share/icons")
                        || !real.is_file()
                        || real.metadata().ok()?.len() > 131072
                    {
                        continue;
                    }
                    let svg = fs::read_to_string(real).ok()?;
                    if !local_svg(&svg) {
                        continue;
                    }
                    let svg = svg.replace(
                        "currentColor",
                        &format!("#{:06x}", key.theme.palette(false).icon),
                    );
                    let Ok(parsed) = renderer.parse_svg(svg.as_bytes()) else {
                        continue;
                    };
                    let side = gpui::DevicePixels(key.side as i32);
                    return renderer
                        .render_parsed(&parsed, gpui::SvgSize::Size(gpui::size(side, side)))
                        .ok();
                }
            }
            None
        }
    }
}
#[cfg(windows)]
fn windows_icon(key: &Key) -> Option<Image> {
    use windows::{
        Win32::{
            Graphics::Gdi::*,
            Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
            UI::{Shell::*, WindowsAndMessaging::*},
        },
        core::HSTRING,
    };
    let side = key.side as i32;
    let (name, attributes) = if key.extension.is_empty() {
        (HSTRING::from("folder"), FILE_ATTRIBUTE_DIRECTORY)
    } else {
        (
            HSTRING::from(format!("file.{}", key.extension)),
            FILE_ATTRIBUTE_NORMAL,
        )
    };
    // SAFETY: USEFILEATTRIBUTES requests the registered type without opening
    // files. The top-down DIB stays selected until DrawIconEx has finished.
    unsafe {
        let mut info = SHFILEINFOW::default();
        let flags = SHGFI_ICON
            | SHGFI_USEFILEATTRIBUTES
            | if side == 16 {
                SHGFI_SMALLICON
            } else {
                SHGFI_LARGEICON
            };
        if SHGetFileInfoW(
            &name,
            attributes,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        ) == 0
        {
            return None;
        }
        let icon = info.hIcon;
        let dc = CreateCompatibleDC(None);
        let mut data = std::ptr::null_mut();
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = side;
        bmi.bmiHeader.biHeight = -side;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        let mut pixels = None;
        if !dc.is_invalid()
            && let Ok(bitmap) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut data, None, 0)
        {
            let old = SelectObject(dc, bitmap.into());
            if !data.is_null() && !old.is_invalid() {
                let len = (side * side * 4) as usize;
                std::ptr::write_bytes(data.cast::<u8>(), 0, len);
                if DrawIconEx(dc, 0, 0, icon, side, side, 0, None, DI_NORMAL).is_ok() {
                    let _ = GdiFlush();
                    pixels = Some(std::slice::from_raw_parts(data.cast::<u8>(), len).to_vec());
                }
                SelectObject(dc, old);
            }
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(dc);
        let _ = DestroyIcon(icon);
        let buffer = image::RgbaImage::from_raw(key.side, key.side, pixels?)?;
        Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
    }
}

#[test]
fn type_keys_never_include_paths() {
    assert_eq!(extension("folder/文.TXT").as_deref(), Some("txt"));
    for bad in [
        "a.",
        "a.x/../server",
        "a.exe:stream",
        "a.\\server",
        "a.x?url",
    ] {
        assert!(extension(bad).is_none());
    }
}
