//! Type-only lookup. No archive entry, user filename or absolute source path is
//! passed to a system service. The UI always has a synchronous built-in fallback.
use gpui::{App, RenderImage};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, mpsc},
};
use taba_classic::{Decoration, Glyph, Scene, ThemeChoice};

type Image = Arc<RenderImage>;
const LIMIT: usize = 128;
const IN_FLIGHT: usize = 32;
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    // The empty value is reserved for directories. Regular extensions are
    // always non-empty, including for files whose names start with a dot.
    extension: String,
    system: u64,
    epoch: u64,
    theme: ThemeChoice,
    side: u32,
}

fn extension(name: &str) -> Option<String> {
    let (_, ext) = name.rsplit_once('.')?;
    (!ext.is_empty() && ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| ext.to_ascii_lowercase())
}
enum Reply {
    #[cfg(target_os = "linux")]
    System(u64),
    Icon(Key, Option<Image>),
}

pub struct FileIcons {
    system: u64,
    epoch: u64,
    request: mpsc::SyncSender<Key>,
    replies: mpsc::Receiver<Reply>,
    cache: TypeCache,
    pending: HashSet<Key>,
    theme: ThemeChoice,
    side: u32,
}

#[derive(Default)]
struct TypeCache {
    items: HashMap<Key, Option<Image>>,
    visible: HashSet<Key>,
}

impl TypeCache {
    // Never evict another visible type to make room for a reply. In a full
    // hash table that can otherwise bounce between two keys on every frame.
    fn accept(&mut self, key: Key, value: Option<Image>) -> Option<Image> {
        if !self.visible.contains(&key) {
            return None;
        }
        let removed = if self.items.len() >= LIMIT {
            let old = self
                .items
                .keys()
                .find(|k| !self.visible.contains(k))?
                .clone();
            self.items.remove(&old).flatten()
        } else {
            None
        };
        self.items.insert(key, value);
        removed
    }
}

impl FileIcons {
    pub fn new(cx: &App) -> Self {
        let (request, rx) = mpsc::sync_channel::<Key>(IN_FLIGHT);
        let (tx, replies) = mpsc::channel();
        #[cfg(target_os = "linux")]
        {
            let renderer = cx.svg_renderer();
            std::thread::spawn(move || linux::serve(rx, tx, renderer));
        }
        #[cfg(windows)]
        {
            let _ = cx;
            std::thread::spawn(move || {
                for key in rx {
                    let icon = windows_icon(&key);
                    if tx.send(Reply::Icon(key, icon)).is_err() {
                        break;
                    }
                }
            });
        }
        Self {
            system: 0,
            epoch: 0,
            request,
            replies,
            cache: TypeCache::default(),
            pending: Default::default(),
            theme: ThemeChoice::Light,
            side: 16,
        }
    }
    pub fn stats(&self) -> (usize, usize, usize) {
        (
            self.cache.items.len(),
            self.pending.len(),
            self.cache.items.values().flatten().count(),
        )
    }
    pub fn poll(&mut self, window: &mut gpui::Window) -> bool {
        let mut changed = false;
        while let Ok(reply) = self.replies.try_recv() {
            match reply {
                #[cfg(target_os = "linux")]
                Reply::System(revision) if revision > self.system => {
                    self.system = revision;
                    self.invalidate(window);
                }
                #[cfg(target_os = "linux")]
                Reply::System(_) => continue,
                Reply::Icon(key, value) => {
                    self.pending.remove(&key);
                    if let Some(image) = self.cache.accept(key, value) {
                        let _ = window.drop_image(image);
                    }
                }
            }
            // A stale reply also frees a slot for the latest viewport.
            changed = true;
        }
        changed
    }
    pub fn system_revision(&self) -> u64 {
        self.system
    }
    fn invalidate(&mut self, window: &mut gpui::Window) {
        self.epoch = self.epoch.wrapping_add(1);
        self.pending.clear();
        self.cache.visible.clear();
        for image in self.cache.items.drain().filter_map(|(_, image)| image) {
            let _ = window.drop_image(image);
        }
    }
    fn key(&self, name: &str, glyph: Glyph) -> Option<Key> {
        Some(Key {
            extension: match glyph {
                Glyph::Folder => String::new(),
                Glyph::File | Glyph::Archive => extension(name)?,
                Glyph::Locked | Glyph::Up => return None,
            },
            system: self.system,
            epoch: self.epoch,
            theme: self.theme,
            side: self.side,
        })
    }
    pub fn prepare(
        &mut self,
        scene: &Scene,
        theme: ThemeChoice,
        scale: f32,
        window: &mut gpui::Window,
    ) {
        let side = (16. * scale).round().clamp(16., 64.) as u32;
        if theme != self.theme || side != self.side {
            self.invalidate(window);
            self.theme = theme;
            self.side = side;
        }
        self.cache.visible.clear();
        for tile in &scene.tiles {
            if self.cache.visible.len() == LIMIT {
                break;
            }
            if let Decoration::File(glyph) = tile.decoration
                && let Some(key) = self.key(&tile.text, glyph)
                && self.cache.visible.insert(key.clone())
                && !self.cache.items.contains_key(&key)
                && self.pending.len() < IN_FLIGHT
                && !self.pending.contains(&key)
                && self.request.try_send(key.clone()).is_ok()
            {
                self.pending.insert(key);
            }
        }
    }
    pub fn get(&self, name: &str, glyph: Glyph) -> Option<&Image> {
        // Recompute the type from the *current* row, never from an old row index.
        self.cache.items.get(&self.key(name, glyph)?)?.as_ref()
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

    use std::{
        io::Read,
        os::unix::fs::MetadataExt,
        path::Path,
        time::{Duration, Instant},
    };

    const POLL: Duration = Duration::from_millis(240);
    const MAX_CONFIG: u64 = 512 * 1024;
    // Poll a single directory entry on the icon thread, including when no
    // lookups arrive. Watching only the old file would miss KDE's rename.
    #[derive(Clone, PartialEq, Eq)]
    struct Revision(u64, u64, u64, i64, i64, i64, i64);
    fn revision(path: &Path) -> Option<Revision> {
        let m = fs::symlink_metadata(path).ok()?;
        (m.is_file() && m.len() <= MAX_CONFIG).then(|| {
            Revision(
                m.dev(),
                m.ino(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
            )
        })
    }
    fn read_theme(path: &Path) -> Option<String> {
        let stamp = taba_core::stamp(path).ok()?;
        let mut s = String::new();
        taba_core::open_snapshot(path, &stamp)
            .ok()?
            .take(MAX_CONFIG + 1)
            .read_to_string(&mut s)
            .ok()?;
        if s.len() as u64 > MAX_CONFIG {
            return None;
        }
        let mut icons = false;
        let mut theme = None;
        for line in s.lines().map(str::trim) {
            if line.starts_with('[') {
                icons = line == "[Icons]";
            } else if icons
                && let Some((k, v)) = line.split_once('=')
                && k.trim() == "Theme"
            {
                let t = v.trim();
                theme = (!t.is_empty()
                    && t.len() <= 128
                    && !t.starts_with('.')
                    && t.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)))
                .then(|| t.to_owned());
            }
        }
        theme
    }

    struct Watch {
        path: Option<PathBuf>,
        loaded: Option<Revision>,
        pending: Option<Option<Revision>>,
        theme: Option<String>,
    }
    impl Watch {
        fn new(path: Option<PathBuf>) -> Self {
            let loaded = path.as_deref().and_then(revision);
            let theme = loaded.as_ref().and_then(|_| read_theme(path.as_deref()?));
            Self {
                path,
                loaded,
                theme,
                pending: None,
            }
        }
        // A matching second sample coalesces bursts. Never mark a moving
        // target loaded. Unrelated kdeglobals writes don't change the cache.
        fn changed(&mut self) -> bool {
            let Some(path) = self.path.as_deref() else {
                return false;
            };
            let now = revision(path);
            if self.loaded == now {
                self.pending = None;
                return false;
            }
            if self.pending.as_ref() != Some(&now) {
                self.pending = Some(now);
                return false;
            }
            self.pending = None;
            let theme = now.as_ref().and_then(|_| read_theme(path));
            if revision(path) != now {
                return false;
            }
            self.loaded = now;
            if self.theme == theme {
                return false;
            }
            self.theme = theme;
            true
        }
    }

    #[test]
    fn watch_coalesces_atomic_renames_and_ignores_non_icon_changes() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("kdeglobals");
        let change = |v: &str| {
            let next = path.with_extension("tmp");
            fs::write(&next, v).unwrap();
            fs::rename(next, &path).unwrap();
        };
        let mut w = Watch::new(Some(path.clone()));
        assert!(!w.changed());
        change("[Icons]\nTheme=breeze\n");
        assert!(!w.changed());
        change("[Icons]\nTheme=Papirus\n");
        assert!(!w.changed());
        assert!(w.changed());
        assert_eq!(w.theme.as_deref(), Some("Papirus"));
        change("[Icons]\nTheme = Papirus\n[General]\nColorScheme=dark\n");
        for _ in 0..4 {
            assert!(!w.changed());
        }
        change("[Icons]\nTheme=../other\n");
        assert!(!w.changed());
        assert!(w.changed());
        assert_eq!(w.theme, None);
        change("[General]\nTheme=wrong\n[Icons]\nTheme=breeze-dark\n");
        assert!(!w.changed());
        assert!(w.changed());
        fs::remove_file(path).unwrap();
        assert!(!w.changed());
        assert!(w.changed());
        assert!(!w.changed());
        assert!(w.theme.is_none());
        assert!(!Watch::new(None).changed());
    }

    pub(super) fn serve(
        rx: mpsc::Receiver<Key>,
        tx: mpsc::Sender<Reply>,
        renderer: gpui::SvgRenderer,
    ) {
        let mut desktop = Desktop::read();
        let mut next = Instant::now() + POLL;
        let mut system = 0;
        loop {
            let now = Instant::now();
            if now >= next {
                if desktop.watch.changed() {
                    system += 1;
                    if tx.send(Reply::System(system)).is_err() {
                        break;
                    }
                }
                next = Instant::now() + POLL;
            }
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(key) => {
                    let icon = if key.system == system {
                        desktop.icon(&key, &renderer)
                    } else {
                        None
                    };
                    if tx.send(Reply::Icon(key, icon)).is_err() {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            }
        }
    }

    struct Desktop {
        watch: Watch,
        types: HashMap<String, String>,
    }
    impl Desktop {
        fn read() -> Self {
            let watch =
                Watch::new(taba_classic::xdg_config_home().map(|base| base.join("kdeglobals")));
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
            Self { watch, types }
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
                self.watch.theme.as_deref(),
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
fn full_cache_keeps_the_current_page_and_ignores_stale_replies() {
    let key = |n: usize| Key {
        extension: format!("ext{n}"),
        system: 0,
        epoch: 0,
        theme: ThemeChoice::Light,
        side: 16,
    };
    let mut cache = TypeCache::default();
    for page in 0..40 {
        let first = page * 19;
        cache.visible = (first..first + 19).map(key).collect();
        for n in first..first + 19 {
            cache.accept(key(n), None);
        }
        assert_eq!(cache.items.len(), (first + 19).min(LIMIT));
        assert!(cache.visible.iter().all(|k| cache.items.contains_key(k)));
    }
    for stale in [
        key(9999),
        Key {
            system: 1,
            ..key(741)
        },
        Key {
            epoch: 1,
            ..key(741)
        },
        Key {
            theme: ThemeChoice::Dark,
            ..key(741)
        },
        Key {
            side: 32,
            ..key(741)
        },
    ] {
        cache.accept(stale.clone(), None);
        assert!(!cache.items.contains_key(&stale));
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
