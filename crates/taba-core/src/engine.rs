//! 7-Zip never chooses a destination. It receives numbered staging files and exact indices.
use crate::*;
use std::{
    io::Read,
    path::{Path, PathBuf},
};

#[cfg(windows)]
const BACKEND_FILE: &str = "engine/7z.dll";
#[cfg(not(windows))]
const BACKEND_FILE: &str = "engine/7z.so";

const PROBE_OK: u64 = 1 << 63;
const HANDLERS: [u8; Format::ALL.len()] = {
    let mut ids = [0; Format::ALL.len()];
    let mut i = 0;
    while i < ids.len() {
        ids[i] = Format::ALL[i] as u8;
        i += 1;
    }
    ids
};
/// Ask the deployed engine for the handlers it really has. The probe uses the
/// same factory as the reader and the writer, so its answer matches the
/// files this build can open.
mod probe {
    use super::HANDLERS;
    use std::path::Path;
    #[cfg(target_os = "linux")]
    pub fn bits(path: &Path) -> u64 {
        unsafe extern "C" {
            fn taba_probe(path: *const std::ffi::c_char, ids: *const u8, len: u32) -> u64;
        }
        let Ok(text) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
            return 0;
        };
        unsafe { taba_probe(text.as_ptr(), HANDLERS.as_ptr(), HANDLERS.len() as u32) }
    }
    #[cfg(windows)]
    pub fn bits(path: &Path) -> u64 {
        unsafe extern "C" {
            fn taba_probe(path: *const u16, ids: *const u8, len: u32) -> u64;
        }
        let wide = crate::paths::win_path(path);
        unsafe { taba_probe(wide.as_ptr(), HANDLERS.as_ptr(), HANDLERS.len() as u32) }
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    pub fn bits(_path: &Path) -> u64 {
        0
    }
}

/// Which formats the deployed engine can read and write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FormatSupport {
    pub zip: bool,
    pub seven: bool,
    pub rar: bool,
    pub rar5: bool,
    mask: u32,
}
impl FormatSupport {
    pub fn of(&self, format: Format) -> bool {
        Format::ALL
            .iter()
            .position(|f| *f == format)
            .is_some_and(|i| self.mask & (1 << i) != 0)
    }
    pub fn any(&self) -> bool {
        self.mask != 0
    }
}

/// The capabilities of the engine deployed next to the program. The probe
/// runs once per process; a replaced engine file is picked up by the next
/// start.
#[derive(Clone, Debug)]
pub struct EngineSupport {
    pub path: PathBuf,
    /// The engine answered the probe. A missing engine is reported by the
    /// reader itself, so an unanswered probe never blocks a working read.
    pub installed: bool,
    pub read: FormatSupport,
    pub create: FormatSupport,
    pub update: FormatSupport,
}
impl EngineSupport {
    pub fn can_read(&self, format: Format) -> bool {
        self.installed && self.read.of(format)
    }
    pub fn can_create(&self, format: Format) -> bool {
        self.installed && self.create.of(format)
    }
    pub fn can_update(&self, format: Format) -> bool {
        self.installed && self.update.of(format)
    }
}
static SUPPORT: std::sync::OnceLock<EngineSupport> = std::sync::OnceLock::new();

/// The capabilities of the deployed engine, probed once per process.
pub fn engine_support() -> &'static EngineSupport {
    SUPPORT.get_or_init(|| {
        let path = backend_path();
        let bits = probe::bits(&path);
        let mask = (1u64 << HANDLERS.len()) - 1;
        let support = |bits: u64| FormatSupport {
            zip: bits & 1 != 0,
            seven: bits & 2 != 0,
            rar: bits & 4 != 0,
            rar5: bits & 8 != 0,
            mask: bits as u32,
        };
        EngineSupport {
            path,
            installed: bits & PROBE_OK != 0,
            read: support(bits & mask),
            update: support((bits >> HANDLERS.len()) & mask),
            create: support((bits >> (HANDLERS.len() * 2)) & mask),
        }
    })
}

/// Report the deployed engine for the settings screen and the console.
pub fn seven_probe() -> serde_json::Value {
    let support = engine_support();
    let mut read = serde_json::Map::new();
    let mut update = serde_json::Map::new();
    let mut create = serde_json::Map::new();
    for f in Format::ALL {
        read.insert(f.tag().into(), support.can_read(f).into());
        update.insert(f.tag().into(), support.can_update(f).into());
        create.insert(f.tag().into(), support.can_create(f).into());
    }
    serde_json::json!({"path":support.path,"installed":support.installed,"read":read,"update":update,"create":create})
}

pub fn backend_path() -> PathBuf {
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    else {
        return PathBuf::new();
    };
    // Cargo 1.100 的测试程序在 build/<crate>/<hash>/out；只允许当前构建树的固定位置。
    #[cfg(all(any(windows, target_os = "linux"), debug_assertions))]
    if let Some(root) = Path::new(env!("OUT_DIR")).ancestors().nth(4)
        && dir.starts_with(root.join("build"))
        && dir.ends_with("out")
        && dir.ancestors().nth(4) == Some(root)
    {
        return root.join(BACKEND_FILE);
    }
    // 只加载随程序部署的库，不向上搜索可能由其他用户写入的目录。
    dir.join(BACKEND_FILE)
}
#[derive(Default, Clone, Debug)]
pub(crate) struct FileItem {
    pub disk: PathBuf,
    pub path: String,
    pub size: u64,
    pub mtime: u64,
    pub source_id: u128,
    pub source_change: Option<i64>,
    pub index: u32,
    pub dir: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Mode {
    List,
    Extract,
    Test,
    Create,
    Retain,
    SalvageList,
    SalvageExtract,
    Update,
}
pub(crate) struct Run<'a> {
    pub mode: Mode,
    pub format: Format,
    pub parts: &'a [PathBuf],
    pub stamps: &'a [Stamp],
    pub test_entries: &'a [Entry],
    pub items: &'a [FileItem],
    pub password: Option<&'a str>,
    pub output: Option<&'a Path>,
    pub stage: Option<&'a Stage>,
    pub settings: Option<&'a CreateOptions>,
}
#[derive(Default)]
pub(crate) struct Index {
    budget: IndexBudget,
    pub(crate) entries: Vec<Entry>,
    headers: bool,
    pub(crate) warnings: u64,
    metadata_lock: bool,
    comments: bool,
    solid: bool,
}
#[cfg(any(windows, target_os = "linux"))]
fn backend_error(code: i32, index: u32, missing: Error) -> Error {
    let (kind, text) = match code {
        1 => return Error::cancelled(),
        2 => (Code::PasswordRequired, "engine.password"),
        3 => (Code::WrongPassword, "engine.wrong"),
        4 => (Code::Corrupt, "engine.checksum"),
        5 => (Code::Unsupported, "engine.method"),
        6 => return missing,
        7 => (Code::InvalidOption, "engine.options"),
        8 => (Code::Limit, "engine.limit"),
        11 => (Code::UnsafePath, "engine.filename"),
        12 => (Code::Changed, "engine.changed"),
        14 => (Code::Permission, "engine.busy"),
        15 => (Code::Space, "engine.space"),
        16 => (Code::MissingVolume, "engine.incomplete"),
        17 => (Code::Ambiguous, "engine.group"),
        _ => (Code::Io, "engine.io"),
    };

    if index == u32::MAX {
        Error::msg(kind, text)
    } else {
        Error::localized(kind, "error.indexed", [("index", (index + 1).to_string())])
            .label("error", text)
    }
}
impl Run<'_> {
    pub fn execute(&self, c: &Control) -> Result<Index> {
        c.check()?;
        if let Some(p) = self.password {
            validate_password(p)?;
        }
        // The engine file can be replaced by the user. A writer the engine
        // does not have must not start compressing.
        let support = engine_support();
        let unavailable = match self.mode {
            Mode::Create => !support.can_create(self.format),
            Mode::Update => !support.can_update(self.format),
            _ => false,
        };
        if unavailable {
            return Err(Error::localized(
                Code::Unsupported,
                "error.create_format",
                [("format", self.format.name().to_string())],
            ));
        }
        if matches!(
            self.mode,
            Mode::Create | Mode::Update | Mode::Retain | Mode::Extract | Mode::SalvageExtract
        ) {
            c.reset_io()?;
        }
        #[cfg(windows)]
        {
            win::execute(self, c)
        }
        #[cfg(target_os = "linux")]
        {
            unix::execute(self, c)
        }
        #[cfg(all(not(windows), not(target_os = "linux")))]
        {
            Err(Error::msg(Code::Unsupported, "engine.platform"))
        }
    }
}

fn progress_notify(
    c: &Control,
    items: &[FileItem],
    entries: &[Entry],
    mode: Mode,
    kind: u32,
    index: u32,
    value: u64,
) -> bool {
    c.update(|p| match kind {
        1 => p.total = (value > 0 && value != u64::MAX).then_some(value),
        2 => p.done = value,
        3 => {
            let item = match mode {
                Mode::Create | Mode::Update | Mode::Retain => items.get(index as usize),
                _ => items
                    .binary_search_by_key(&index, |item| item.index)
                    .ok()
                    .map(|position| &items[position]),
            };
            p.item = item
                .map(|item| item.path.clone())
                .or_else(|| entries.get(index as usize).map(|entry| entry.path.clone()))
                .unwrap_or_else(|| format!("#{}", index + 1));
            if matches!(
                mode,
                Mode::Create | Mode::Update | Mode::Retain | Mode::Extract | Mode::SalvageExtract
            ) {
                p.item_bytes = match mode {
                    Mode::Create | Mode::Extract | Mode::SalvageExtract => Some(0),
                    Mode::Update if item.is_some_and(|item| item.source_id != 0) => Some(0),
                    _ => None,
                };
                p.item_total = match mode {
                    Mode::Create => item.map(|item| item.size),
                    Mode::Update => item
                        .filter(|item| item.source_id != 0)
                        .map(|item| item.size),
                    Mode::Extract | Mode::SalvageExtract => entries
                        .binary_search_by_key(&index, |entry| entry.index)
                        .ok()
                        .and_then(|position| entries[position].size),
                    _ => None,
                };
            }
        }
        4..=6 => {
            p.bytes = p.bytes.saturating_add(value);
            if matches!(
                mode,
                Mode::Create | Mode::Update | Mode::Retain | Mode::Extract | Mode::SalvageExtract
            ) {
                match kind {
                    4 | 5 => {
                        p.input_bytes =
                            Some(p.input_bytes.unwrap_or_default().saturating_add(value));
                        if kind == 4
                            && matches!(mode, Mode::Create | Mode::Update)
                            && p.item_bytes.is_some()
                        {
                            p.item_bytes =
                                Some(p.item_bytes.unwrap_or_default().saturating_add(value));
                        }
                    }
                    6 => {
                        p.output_bytes =
                            Some(p.output_bytes.unwrap_or_default().saturating_add(value));
                        if matches!(mode, Mode::Extract | Mode::SalvageExtract) {
                            p.item_bytes =
                                Some(p.item_bytes.unwrap_or_default().saturating_add(value));
                        }
                    }
                    _ => unreachable!(),
                }
                if matches!(mode, Mode::Create | Mode::Update | Mode::Retain) {
                    p.compression_ratio = p
                        .input_bytes
                        .filter(|input| *input > 0)
                        .zip(p.output_bytes)
                        .map(|(input, output)| output as f64 / input as f64 * 100.0);
                }
            }
        }
        7 => p.items += 1,
        _ => (),
    })
    .is_err()
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    #[test]
    fn create_callbacks_track_item_totals_and_output_percent() {
        let control = Control::default();
        control
            .begin_with_item("stage.compress", Some(100), "prepared.zip")
            .unwrap();
        control.reset_io().unwrap();
        assert_eq!(control.snapshot().item, "prepared.zip");
        let items = [FileItem {
            path: "sample.bin".into(),
            size: 100,
            ..Default::default()
        }];

        assert!(!progress_notify(
            &control,
            &items,
            &[],
            Mode::Create,
            1,
            0,
            100
        ));
        assert!(!progress_notify(
            &control,
            &items,
            &[],
            Mode::Create,
            2,
            0,
            60
        ));
        assert_eq!(control.snapshot().item, "prepared.zip");
        assert!(!progress_notify(
            &control,
            &items,
            &[],
            Mode::Create,
            3,
            0,
            0
        ));
        assert!(!progress_notify(
            &control,
            &items,
            &[],
            Mode::Create,
            4,
            0,
            80
        ));
        assert!(!progress_notify(
            &control,
            &items,
            &[],
            Mode::Create,
            6,
            0,
            60
        ));
        assert!(!progress_notify(
            &control,
            &items,
            &[],
            Mode::Test,
            4,
            0,
            1000
        ));

        let progress = control.snapshot();
        assert_eq!(progress.item, "sample.bin");
        assert_eq!(progress.item_bytes, Some(80));
        assert_eq!(progress.item_total, Some(100));
        assert_eq!(progress.done, 60);
        assert_eq!(progress.total, Some(100));
        assert_eq!(progress.input_bytes, Some(80));
        assert_eq!(progress.output_bytes, Some(60));
        assert_eq!(progress.compression_ratio, Some(75.0));
        assert_eq!(progress.bytes, 1140);
    }

    #[test]
    fn extract_callbacks_leave_unknown_item_total_unset() {
        let control = Control::default();
        control.begin("stage.extract", None).unwrap();
        control.reset_io().unwrap();
        let items = [FileItem {
            index: 7,
            path: "sample.bin".into(),
            size: 4096,
            ..Default::default()
        }];

        assert!(!progress_notify(
            &control,
            &items,
            &[],
            Mode::Extract,
            3,
            7,
            0
        ));
        assert!(!progress_notify(
            &control,
            &items,
            &[],
            Mode::Extract,
            6,
            7,
            19
        ));

        let progress = control.snapshot();
        assert_eq!(progress.item, "sample.bin");
        assert_eq!(progress.item_bytes, Some(19));
        assert_eq!(progress.item_total, None);
        assert_eq!(progress.input_bytes, Some(0));
        assert_eq!(progress.output_bytes, Some(19));
        assert_eq!(progress.compression_ratio, None);
    }

    #[test]
    fn extract_callbacks_use_known_archive_item_total() {
        let control = Control::default();
        control.begin("stage.extract", None).unwrap();
        control.reset_io().unwrap();
        let items = [FileItem {
            index: 7,
            path: "sample.bin".into(),
            size: 4096,
            ..Default::default()
        }];
        let entries = [Entry {
            index: 7,
            path: "sample.bin".into(),
            original_path: None,
            kind: Kind::File,
            size: Some(4096),
            packed_size: None,
            modified: None,
            created: None,
            accessed: None,
            crc: None,
            method: "".into(),
            encrypted: false,
            link: false,
            attributes: 0,
        }];

        assert!(!progress_notify(
            &control,
            &items,
            &entries,
            Mode::Extract,
            3,
            7,
            0
        ));
        assert_eq!(control.snapshot().item_total, Some(4096));
    }
}

fn fill_single_stream_names(entries: &mut [Entry], path: &Path) {
    let base = path
        .file_stem()
        .and_then(|name| name.to_str())
        .filter(|name| validate_component(name).is_ok())
        .unwrap_or("内容");
    for (index, entry) in entries.iter_mut().enumerate() {
        if entry.path.is_empty() {
            let name = if index == 0 {
                base.to_owned()
            } else {
                format!("{base}-{}", index + 1)
            };
            entry.path = name;
            entry.original_path = None;
        }
    }
}

#[cfg(target_os = "linux")]
const RAR_SFX_PREFIX_LIMIT: usize = 4 * 1024 * 1024;

#[cfg(target_os = "linux")]
fn linux_rar_sfx_elf_prefix(path: &Path, prefix: &[u8]) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("sfx"))
        && prefix.starts_with(b"\x7fELF")
}

#[cfg(target_os = "linux")]
fn linux_rar_sfx_candidate(path: &Path, prefix: &[u8]) -> Option<Format> {
    if !linux_rar_sfx_elf_prefix(path, prefix) {
        return None;
    }
    prefix
        .get(..prefix.len().min(RAR_SFX_PREFIX_LIMIT))?
        .windows(8)
        .find_map(|window| {
            Format::detect(window).filter(|format| matches!(format, Format::Rar | Format::Rar5))
        })
}

pub fn list(path: &Path, password: Option<&str>, c: &Control) -> Result<Archive> {
    list_with(path, password, c, false)
}
pub(crate) fn list_with(
    path: &Path,
    password: Option<&str>,
    c: &Control,
    salvage: bool,
) -> Result<Archive> {
    let path = normal(path)?;
    if existing(&path)?.is_none() {
        return Err(Error::msg(Code::NotFound, "engine.missing").at(path));
    }
    c.begin("stage.check", None)?;
    let parts = if salvage {
        crate::rar_group::group_with(&path, c, true)?.unwrap_or_else(|| vec![path.clone()])
    } else {
        volumes(&path, c)?
    };
    let hint = parts[0].clone();
    list_parts(parts, &hint, password, c, salvage)
}

/// Nested readers use exactly one file owned by the caller. Its numeric
/// scratch name is never used to infer a type, stream name or volume group.
pub(crate) fn list_parts(
    parts: Vec<PathBuf>,
    hint: &Path,
    password: Option<&str>,
    c: &Control,
    salvage: bool,
) -> Result<Archive> {
    let path = parts[0].clone();
    let stamps = parts
        .iter()
        .map(|p| {
            c.check()?;
            stamp(p)
        })
        .collect::<Result<Vec<_>>>()?;
    c.begin("stage.index", None)?;
    // TAR's ustar marker is at byte 257, unlike the other short signatures.
    let mut signature = [0u8; 512];
    let mut source = open_snapshot(&path, &stamps[0])
        .map_err(|e| Error::msg(e.code, "dir.input").at(&path).caused_by(e))?;
    let read = source.read(&mut signature)?;
    let mut candidate = Format::detect(&signature[..read]);
    #[cfg(target_os = "linux")]
    let mut rar_sfx = false;
    #[cfg(not(target_os = "linux"))]
    let rar_sfx = false;
    #[cfg(target_os = "linux")]
    let linux_sfx_hint = linux_rar_sfx_elf_prefix(hint, &signature[..read]);
    #[cfg(not(target_os = "linux"))]
    let linux_sfx_hint = false;
    if candidate.is_none() && signature.starts_with(b"MZ") {
        // 只读取有界前缀，绝不运行自解压文件。
        let mut prefix = signature[..read].to_vec();
        source.take(4 * 1024 * 1024).read_to_end(&mut prefix)?;
        candidate = prefix.windows(16).find_map(|w| {
            if w == b"\xef\xbe\xad\xdeNullsoftInst" {
                Some(Format::Nsis)
            } else if w.starts_with(b"7z\xbc\xaf\x27\x1c") {
                Some(Format::Seven)
            } else if w.starts_with(b"Rar!\x1a\x07") {
                Format::detect(w)
            } else if w.starts_with(b"PK\x03\x04") {
                Some(Format::Zip)
            } else {
                None
            }
        });
    } else if candidate.is_none() && linux_sfx_hint {
        #[cfg(target_os = "linux")]
        {
            let mut prefix = signature[..read].to_vec();
            source
                .take(RAR_SFX_PREFIX_LIMIT.saturating_sub(read) as u64)
                .read_to_end(&mut prefix)?;
            if let Some(format) = linux_rar_sfx_candidate(hint, &prefix) {
                candidate = Some(format);
                rar_sfx = true;
            }
        }
    } else if candidate.is_none() && stamps[0].size >= 32774 {
        use std::io::{Seek, SeekFrom};
        source.seek(SeekFrom::Start(32768))?;
        let mut descriptors = Vec::new();
        source.take(32 * 2048).read_to_end(&mut descriptors)?;
        for sector in descriptors.chunks(2048) {
            match sector.get(1..6) {
                Some(b"NSR02" | b"NSR03") => {
                    candidate = Some(Format::Udf);
                    break;
                }
                Some(b"CD001") => candidate = Some(Format::Iso),
                _ => (),
            }
        }
    }
    let format = match candidate {
        Some(f) => f,
        None if Format::for_path(hint).is_some() => {
            return Err(Error::msg(Code::Corrupt, "engine.header").at(&path));
        }
        None => {
            return Err(Error::msg(Code::Unsupported, "engine.signature").at(&path));
        }
    };
    if salvage && !matches!(format, Format::Rar | Format::Rar5) {
        return Err(Error::msg(Code::Unsupported, "salvage.rar"));
    }
    // The engine file can be replaced by the user. Ask it before the call so
    // a missing handler is named instead of a generic failure.
    if !engine_support().installed {
        return Err(Error::msg(Code::MissingEngine, "engine.unavailable").at(backend_path()));
    }
    if !engine_support().can_read(format) {
        return Err(Error::localized(
            Code::Unsupported,
            "error.read_format",
            [("format", format.name().to_string())],
        )
        .at(&path));
    }
    let mut index = Run {
        mode: if salvage {
            Mode::SalvageList
        } else {
            Mode::List
        },
        format,
        parts: &parts,
        stamps: &stamps,
        test_entries: &[],
        items: &[],
        password,
        output: None,
        stage: None,
        settings: None,
    }
    .execute(c)?;
    if matches!(
        format,
        Format::Gzip | Format::Bzip2 | Format::Xz | Format::Zstd
    ) {
        fill_single_stream_names(&mut index.entries, hint);
    }
    // PE stubs, app packages, JAR signatures and APK metadata must never
    // be stripped by the ordinary ZIP/7z writers, even under a renamed file.
    index.metadata_lock |= signature.starts_with(b"MZ")
        || rar_sfx
        || Format::executable_hint(hint)
        || Format::package_hint(hint)
        || format == Format::Zip
            && index.entries.iter().any(|e| {
                let n = e.path.to_ascii_uppercase();
                n == "ANDROIDMANIFEST.XML"
                    || n == "APPXMANIFEST.XML"
                    || n == "APPXSIGNATURE.P7X"
                    || n.starts_with("_XMLSIGNATURES/")
                    || n.starts_with("META-INF/SIG-")
                    || n.starts_with("META-INF/")
                        && (n.ends_with("SIGNATURES.XML") || n.ends_with(".P7S"))
                    || n.starts_with("META-INF/")
                        && [".SF", ".RSA", ".DSA", ".EC", "MANIFEST.MF"]
                            .iter()
                            .any(|ext| n.ends_with(ext))
            });
    let directory_id = stamp(
        path.parent()
            .ok_or_else(|| Error::option("modify.source"))?,
    )?
    .id;
    let mut arc = Archive {
        manual_names: None,
        backing: None,
        parent: None,
        chain: Vec::new(),
        suggested: if hint == path {
            suggest_dest(hint)
        } else {
            PathBuf::new()
        },
        path,
        format,
        parts,
        stamps,
        entries: index.entries,
        header_encrypted: index.headers,
        warnings: index.warnings,
        // Retaining members of a solid 7z remains supported by the SDK.
        // Replacing or appending in a solid block has separate constraints.
        metadata_lock: index.metadata_lock || index.comments,
        protected: index.metadata_lock || (index.comments && format != Format::Zip),
        solid: index.solid,
        directory_id,
    };
    if format == Format::Zip && !salvage {
        crate::update::recover_names(&mut arc, c)?;
    }
    arc.check_source_with(c)?;
    crate::compound::open(arc, hint, c)
}
pub fn test(archive: &Archive, password: Option<&str>, c: &Control) -> Result<()> {
    archive.check_source_with(c)?;
    c.begin("form.test", None)?;
    Run {
        mode: Mode::Test,
        format: archive.format,
        parts: archive.sdk_parts().0,
        stamps: archive.sdk_parts().1,
        test_entries: &archive.entries,
        items: &[],
        password,
        output: None,
        stage: None,
        settings: None,
    }
    .execute(c)
    .map_err(|e| {
        if e.path.is_none() && e.code == Code::Corrupt {
            e.at(&archive.path)
        } else {
            e
        }
    })?;
    archive.check_source_with(c)
}
#[cfg(windows)]
mod win {
    use super::*;
    use std::{
        ffi::c_void,
        panic::{AssertUnwindSafe, catch_unwind},
        ptr,
        sync::Mutex,
    };
    use zeroize::Zeroizing;
    type W = *const u16;
    #[repr(C)]
    struct Row {
        path: W,
        method: W,
        size: u64,
        packed: u64,
        mtime: u64,
        ctime: u64,
        atime: u64,
        index: u32,
        crc: u32,
        attributes: u32,
        flags: u32,
        path_len: u32,
    }
    #[repr(C)]
    struct FileSpec {
        disk: W,
        size: u64,
        mtime: u64,
        file_index: u64,
        volume: u32,
    }
    impl FileSpec {
        fn new(disk: W, size: u64, mtime: u64, id: u128) -> Self {
            Self {
                disk,
                size,
                mtime,
                file_index: id as u64,
                volume: (id >> 64) as u32,
            }
        }
    }
    #[repr(C)]
    struct Item {
        file: FileSpec,
        path: W,
        index: u32,
        dir: u32,
    }
    #[repr(C)]
    struct Request {
        dll: W,
        password: W,
        target: W,
        parts: *const FileSpec,
        items: *const Item,
        user: *mut c_void,
        notify: extern "C" fn(*mut c_void, u32, u32, u64) -> i32,
        row: extern "C" fn(*mut c_void, *const Row) -> i32,
        created: extern "C" fn(*mut c_void, u32, u32, u64) -> i32,
        mode: u32,
        format: u32,
        part_count: u32,
        count: u32,
        level: u32,
        dict: u32,
        headers: u32,
        algorithm: u32,
        threads: u32,
        solid: u32,
        volume_count: u32,
        volume_base: W,
    }
    unsafe extern "C" {
        fn taba_seven(req: *const Request, index: *mut u32) -> i32;
    }
    struct Context<'a> {
        c: &'a Control,
        single_stream: bool,
        data: Mutex<Index>,
        items: &'a [FileItem],
        test_entries: &'a [Entry],
        stage: Option<&'a Stage>,
        output: Option<&'a Path>,
        mode: Mode,
    }
    // The adapter records identity while its CREATE_NEW handle is still
    // exclusive. The SDK never supplies a path for this callback.
    extern "C" fn created(user: *mut c_void, slot: u32, volume: u32, index: u64) -> i32 {
        catch_unwind(AssertUnwindSafe(|| {
            let ctx = unsafe { &*user.cast::<Context<'_>>() };
            let path = if slot == u32::MAX {
                ctx.output
            } else {
                ctx.items.get(slot as usize).map(|item| item.disk.as_path())
            };
            let (Some(stage), Some(path)) = (ctx.stage, path) else {
                return 1;
            };
            i32::from(
                stage
                    .record(path, ((volume as u128) << 64) | u128::from(index))
                    .is_err(),
            )
        }))
        .unwrap_or(1)
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    fn disk(p: &Path) -> Vec<u16> {
        win_path(p)
    }
    // SDK calls are synchronous. Its callbacks may be on worker threads, so the returned
    // index and the progress state are independently locked. No exception crosses the ABI.
    extern "C" fn notify(user: *mut c_void, k: u32, i: u32, n: u64) -> i32 {
        catch_unwind(AssertUnwindSafe(|| {
            let ctx = unsafe { &*user.cast::<Context<'_>>() };
            if matches!(k, 8..=12) {
                let mut v = ctx.data.lock().unwrap();
                if k == 8 {
                    v.headers = true;
                } else if k == 9 {
                    v.warnings |= n;
                } else {
                    match k {
                        11 => v.comments = true,
                        12 => v.solid = true,
                        _ => v.metadata_lock = true,
                    }
                }
            }
            progress_notify(ctx.c, ctx.items, ctx.test_entries, ctx.mode, k, i, n) as i32
        }))
        .unwrap_or(1)
    }
    extern "C" fn row(user: *mut c_void, raw: *const Row) -> i32 {
        catch_unwind(AssertUnwindSafe(|| {
            let ctx = unsafe { &*user.cast::<Context<'_>>() };
            let r = unsafe { &*raw };
            if (r.path_len == 0 && !ctx.single_stream) || r.path_len > 32767 {
                return 1;
            }
            let Ok(name) = (if r.path_len == 0 {
                Ok(String::new())
            } else {
                String::from_utf16(unsafe {
                    std::slice::from_raw_parts(r.path, r.path_len as usize)
                })
            }) else {
                return 1;
            };
            if name.contains('\0') {
                return 1;
            }
            let kind = if r.flags & 1 != 0 {
                Kind::Directory
            } else {
                Kind::File
            };
            // The SDK already strips the directory terminator. A second
            // trailing slash would conceal an empty component.
            let path = name.replace('\\', "/");
            // Refuse unreachable nesting while the index is built, so a
            // hostile archive cannot be opened at all.
            if IndexBudget::path_depth(&path).is_err() {
                return 8;
            }
            let method = if r.method.is_null() {
                String::new()
            } else {
                let mut len = 0;
                while len < 4096 && unsafe { *r.method.add(len) } != 0 {
                    len += 1
                }
                String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(r.method, len) })
            };
            let mut index = ctx.data.lock().unwrap();
            if index
                .budget
                .charge(name.len() + path.len() + method.len())
                .is_err()
            {
                return 8;
            }
            // Adjacent members commonly use the same codec. Never retain
            // a separate dictionary of untrusted strings.
            let method = match index.entries.last() {
                Some(last) if last.method.as_ref() == method => last.method.clone(),
                _ => method.into(),
            };
            index.entries.push(Entry {
                index: r.index,
                original_path: (name != path).then(|| name.into_boxed_str()),
                path,
                kind,
                size: (r.size != u64::MAX).then_some(r.size),
                packed_size: (r.packed != u64::MAX).then_some(r.packed),
                modified: (r.mtime != 0).then_some(r.mtime),
                created: std::num::NonZeroU64::new(r.ctime),
                accessed: std::num::NonZeroU64::new(r.atime),
                crc: (r.flags & 4 != 0).then_some(r.crc),
                method,
                encrypted: r.flags & 2 != 0,
                link: r.flags & 8 != 0,
                attributes: r.attributes,
            });
            0
        }))
        .unwrap_or(1)
    }
    pub(super) fn execute(job: &Run<'_>, c: &Control) -> Result<Index> {
        let path = backend_path();
        let missing = || Error::msg(Code::MissingEngine, "engine.dll").at(&path);
        if !path.is_absolute() || !path.is_file() {
            return Err(missing());
        }
        let dll = disk(&path);
        let password = job.password.map(|s| Zeroizing::new(wide(s)));
        let output_path = |path: &Path| {
            #[cfg(target_os = "linux")]
            if let Some(stage) = job.stage {
                return stage.engine_path(path).map(|p| disk(&p));
            }
            Ok::<_, Error>(disk(path))
        };
        let target = job.output.map(output_path).transpose()?;
        let parts = job.parts.iter().map(|p| disk(p)).collect::<Vec<_>>();
        if parts.len() != job.stamps.len() {
            return Err(Error::msg(Code::Changed, "engine.volumes"));
        }
        let sources = parts
            .iter()
            .zip(job.stamps)
            .map(|(p, s)| FileSpec::new(p.as_ptr(), s.size, s.modified.unwrap_or(0), s.id))
            .collect::<Vec<_>>();
        let names = job
            .items
            .iter()
            .map(|i| {
                let file = if matches!(job.mode, Mode::Extract | Mode::SalvageExtract) {
                    output_path(&i.disk)?
                } else {
                    disk(&i.disk)
                };
                Ok((file, wide(&i.path)))
            })
            .collect::<Result<Vec<_>>>()?;
        let items = job
            .items
            .iter()
            .zip(&names)
            .map(|(i, (d, p))| Item {
                file: FileSpec::new(d.as_ptr(), i.size, i.mtime, i.source_id),
                path: p.as_ptr(),
                index: i.index,
                dir: u32::from(i.dir)
                    | (u32::from(job.mode == Mode::Update && !i.disk.as_os_str().is_empty()) << 1),
            })
            .collect::<Vec<_>>();
        let ctx = Context {
            c,
            single_stream: matches!(
                job.format,
                Format::Gzip | Format::Bzip2 | Format::Xz | Format::Zstd
            ),
            data: Mutex::default(),
            items: job.items,
            test_entries: job.test_entries,
            stage: job.stage,
            output: job.output,
            mode: job.mode,
        };
        let native = matches!(job.format, Format::Rar | Format::Rar5);
        let base = job
            .parts
            .first()
            .filter(|_| native)
            .and_then(|p| p.file_name()?.to_str())
            .map(wide);
        let r = Request {
            dll: dll.as_ptr(),
            password: password.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            target: target.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            parts: sources.as_ptr(),
            items: items.as_ptr(),
            user: ptr::from_ref(&ctx).cast_mut().cast(),
            notify,
            row,
            created,
            mode: job.mode as u32,
            format: job.format as u32,
            part_count: if native { 1 } else { sources.len() as u32 },
            volume_count: if native { sources.len() as u32 } else { 0 },
            volume_base: base.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            count: items.len() as u32,
            level: job.settings.map_or(5, |o| o.level.number()),
            dict: job
                .settings
                .and_then(|s| s.dictionary)
                .map_or(0, |v| v as u32),
            headers: job.settings.is_some_and(|s| s.encrypt_names) as u32,
            algorithm: job.settings.map_or(0, |s| match s.algorithm {
                Algorithm::Auto => 0,
                Algorithm::Deflate => 1,
                Algorithm::Deflate64 => 2,
                Algorithm::Bzip2 => 3,
                Algorithm::Lzma => 4,
                Algorithm::Lzma2 => 5,
                Algorithm::Ppmd => 6,
            }),
            threads: job
                .settings
                .and_then(|s| s.threads)
                .unwrap_or(1)
                .clamp(1, 32),
            solid: job.settings.is_some_and(|s| s.solid) as u32,
        };
        let mut index = u32::MAX;
        // All buffers and the context outlive this blocking call. The DLL is unloaded after callbacks return.
        let code = unsafe { taba_seven(&r, &mut index) };
        c.check()?;
        if code == 0 {
            return Ok(ctx.data.into_inner().unwrap());
        }
        let object = if job.mode == Mode::Create {
            job.items.get(index as usize).map(|v| v.disk.as_path())
        } else {
            job.parts.first().map(|p| p.as_path())
        };
        Err(backend_error(code, index, missing()).at(object.or(job.output).unwrap_or(&path)))
    }
}

#[cfg(target_os = "linux")]
mod unix {
    use super::*;
    use std::{
        ffi::c_void,
        panic::{AssertUnwindSafe, catch_unwind},
        ptr,
        sync::Mutex,
    };
    use zeroize::Zeroizing;
    // Linux wchar_t is UTF-32; the bridge passes code points in a 4-byte slot.
    type W = *const u32;
    #[repr(C)]
    struct Row {
        path: W,
        method: W,
        size: u64,
        packed: u64,
        mtime: u64,
        ctime: u64,
        atime: u64,
        index: u32,
        crc: u32,
        attributes: u32,
        flags: u32,
        path_len: u32,
    }
    #[repr(C)]
    struct FileSpec {
        disk: W,
        size: u64,
        mtime: u64,
        file_index: u64,
        volume: u32,
    }
    impl FileSpec {
        fn new(disk: W, size: u64, mtime: u64, id: u128) -> Self {
            Self {
                disk,
                size,
                mtime,
                file_index: id as u64,
                volume: (id >> 64) as u32,
            }
        }
    }
    #[repr(C)]
    struct Item {
        file: FileSpec,
        path: W,
        index: u32,
        dir: u32,
    }
    #[repr(C)]
    struct Request {
        dll: W,
        password: W,
        target: W,
        parts: *const FileSpec,
        items: *const Item,
        user: *mut c_void,
        notify: extern "C" fn(*mut c_void, u32, u32, u64) -> i32,
        row: extern "C" fn(*mut c_void, *const Row) -> i32,
        created: extern "C" fn(*mut c_void, u32, u32, u64) -> i32,
        mode: u32,
        format: u32,
        part_count: u32,
        count: u32,
        level: u32,
        dict: u32,
        headers: u32,
        algorithm: u32,
        threads: u32,
        solid: u32,
        volume_count: u32,
        volume_base: W,
    }
    unsafe extern "C" {
        fn taba_seven(req: *const Request, index: *mut u32) -> i32;
    }
    struct Context<'a> {
        c: &'a Control,
        single_stream: bool,
        data: Mutex<Index>,
        items: &'a [FileItem],
        test_entries: &'a [Entry],
        stage: Option<&'a Stage>,
        output: Option<&'a Path>,
        mode: Mode,
    }
    extern "C" fn created(user: *mut c_void, slot: u32, volume: u32, index: u64) -> i32 {
        catch_unwind(AssertUnwindSafe(|| {
            let ctx = unsafe { &*user.cast::<Context<'_>>() };
            let path = if slot == u32::MAX {
                ctx.output
            } else {
                ctx.items.get(slot as usize).map(|item| item.disk.as_path())
            };
            let (Some(stage), Some(path)) = (ctx.stage, path) else {
                return 1;
            };
            i32::from(
                stage
                    .record(path, ((volume as u128) << 64) | u128::from(index))
                    .is_err(),
            )
        }))
        .unwrap_or(1)
    }
    fn wide(s: &str) -> Vec<u32> {
        s.chars().map(|c| c as u32).chain([0]).collect()
    }
    fn disk(p: &Path) -> Vec<u32> {
        wide(p.to_str().unwrap_or_default())
    }
    fn utf32(raw: &[u32]) -> Option<String> {
        let mut out = String::new();
        for &c in raw {
            out.push(char::from_u32(c)?);
        }
        Some(out)
    }
    fn utf32_lossy(raw: &[u32]) -> String {
        raw.iter()
            .map(|&c| char::from_u32(c).unwrap_or('\u{fffd}'))
            .collect()
    }
    extern "C" fn notify(user: *mut c_void, k: u32, i: u32, n: u64) -> i32 {
        catch_unwind(AssertUnwindSafe(|| {
            let ctx = unsafe { &*user.cast::<Context<'_>>() };
            if matches!(k, 8..=12) {
                let mut v = ctx.data.lock().unwrap();
                if k == 8 {
                    v.headers = true;
                } else if k == 9 {
                    v.warnings |= n;
                } else {
                    match k {
                        11 => v.comments = true,
                        12 => v.solid = true,
                        _ => v.metadata_lock = true,
                    }
                }
            }
            progress_notify(ctx.c, ctx.items, ctx.test_entries, ctx.mode, k, i, n) as i32
        }))
        .unwrap_or(1)
    }
    extern "C" fn row(user: *mut c_void, raw: *const Row) -> i32 {
        catch_unwind(AssertUnwindSafe(|| {
            let ctx = unsafe { &*user.cast::<Context<'_>>() };
            let r = unsafe { &*raw };
            if (r.path_len == 0 && !ctx.single_stream) || r.path_len > 32767 {
                return 1;
            }
            let Some(name) = (if r.path_len == 0 {
                Some(String::new())
            } else {
                utf32(unsafe { std::slice::from_raw_parts(r.path, r.path_len as usize) })
            }) else {
                return 1;
            };
            if name.contains('\0') {
                return 1;
            }
            let kind = if r.flags & 1 != 0 {
                Kind::Directory
            } else {
                Kind::File
            };
            let path = name.replace('\\', "/");
            // Refuse unreachable nesting while the index is built, so a
            // hostile archive cannot be opened at all.
            if IndexBudget::path_depth(&path).is_err() {
                return 8;
            }
            let method = if r.method.is_null() {
                String::new()
            } else {
                let mut len = 0;
                while len < 4096 && unsafe { *r.method.add(len) } != 0 {
                    len += 1
                }
                utf32_lossy(unsafe { std::slice::from_raw_parts(r.method, len) })
            };
            let mut index = ctx.data.lock().unwrap();
            if index
                .budget
                .charge(name.len() + path.len() + method.len())
                .is_err()
            {
                return 8;
            }
            // Adjacent members commonly use the same codec. Never retain
            // a separate dictionary of untrusted strings.
            let method = match index.entries.last() {
                Some(last) if last.method.as_ref() == method => last.method.clone(),
                _ => method.into(),
            };
            index.entries.push(Entry {
                index: r.index,
                original_path: (name != path).then(|| name.into_boxed_str()),
                path,
                kind,
                size: (r.size != u64::MAX).then_some(r.size),
                packed_size: (r.packed != u64::MAX).then_some(r.packed),
                modified: (r.mtime != 0).then_some(r.mtime),
                created: std::num::NonZeroU64::new(r.ctime),
                accessed: std::num::NonZeroU64::new(r.atime),
                crc: (r.flags & 4 != 0).then_some(r.crc),
                method,
                encrypted: r.flags & 2 != 0,
                link: r.flags & 8 != 0,
                attributes: r.attributes,
            });
            0
        }))
        .unwrap_or(1)
    }
    pub(super) fn execute(job: &Run<'_>, c: &Control) -> Result<Index> {
        let path = backend_path();
        let missing = || Error::msg(Code::MissingEngine, "engine.so").at(&path);
        if !path.is_absolute() || !path.is_file() {
            return Err(missing());
        }
        let lib = disk(&path);
        let password = job.password.map(|s| Zeroizing::new(wide(s)));
        let output_path = |path: &Path| {
            #[cfg(target_os = "linux")]
            if let Some(stage) = job.stage {
                return stage.engine_path(path).map(|p| disk(&p));
            }
            Ok::<_, Error>(disk(path))
        };
        let target = job.output.map(output_path).transpose()?;
        let parts = job.parts.iter().map(|p| disk(p)).collect::<Vec<_>>();
        if parts.len() != job.stamps.len() {
            return Err(Error::msg(Code::Changed, "engine.volumes"));
        }
        let sources = parts
            .iter()
            .zip(job.stamps)
            .map(|(p, s)| FileSpec::new(p.as_ptr(), s.size, s.modified.unwrap_or(0), s.id))
            .collect::<Vec<_>>();
        let names = job
            .items
            .iter()
            .map(|i| {
                let file = if matches!(job.mode, Mode::Extract | Mode::SalvageExtract) {
                    output_path(&i.disk)?
                } else {
                    disk(&i.disk)
                };
                Ok((file, wide(&i.path)))
            })
            .collect::<Result<Vec<_>>>()?;
        let items = job
            .items
            .iter()
            .zip(&names)
            .map(|(i, (d, p))| Item {
                file: FileSpec::new(d.as_ptr(), i.size, i.mtime, i.source_id),
                path: p.as_ptr(),
                index: i.index,
                dir: u32::from(i.dir)
                    | (u32::from(job.mode == Mode::Update && !i.disk.as_os_str().is_empty()) << 1),
            })
            .collect::<Vec<_>>();
        let ctx = Context {
            c,
            single_stream: matches!(
                job.format,
                Format::Gzip | Format::Bzip2 | Format::Xz | Format::Zstd
            ),
            data: Mutex::default(),
            items: job.items,
            test_entries: job.test_entries,
            stage: job.stage,
            output: job.output,
            mode: job.mode,
        };
        let native = matches!(job.format, Format::Rar | Format::Rar5);
        let base = job
            .parts
            .first()
            .filter(|_| native)
            .and_then(|p| p.file_name()?.to_str())
            .map(wide);
        let r = Request {
            dll: lib.as_ptr(),
            password: password.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            target: target.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            parts: sources.as_ptr(),
            items: items.as_ptr(),
            user: ptr::from_ref(&ctx).cast_mut().cast(),
            notify,
            row,
            created,
            mode: job.mode as u32,
            format: job.format as u32,
            part_count: if native { 1 } else { sources.len() as u32 },
            volume_count: if native { sources.len() as u32 } else { 0 },
            volume_base: base.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            count: items.len() as u32,
            level: job.settings.map_or(5, |o| o.level.number()),
            dict: job
                .settings
                .and_then(|s| s.dictionary)
                .map_or(0, |v| v as u32),
            headers: job.settings.is_some_and(|s| s.encrypt_names) as u32,
            algorithm: job.settings.map_or(0, |s| match s.algorithm {
                Algorithm::Auto => 0,
                Algorithm::Deflate => 1,
                Algorithm::Deflate64 => 2,
                Algorithm::Bzip2 => 3,
                Algorithm::Lzma => 4,
                Algorithm::Lzma2 => 5,
                Algorithm::Ppmd => 6,
            }),
            threads: job
                .settings
                .and_then(|s| s.threads)
                .unwrap_or(1)
                .clamp(1, 32),
            solid: job.settings.is_some_and(|s| s.solid) as u32,
        };
        let mut index = u32::MAX;
        let code = unsafe { taba_seven(&r, &mut index) };
        c.check()?;
        if code == 0 {
            return Ok(ctx.data.into_inner().unwrap());
        }
        let object = if job.mode == Mode::Create {
            job.items.get(index as usize).map(|v| v.disk.as_path())
        } else {
            job.parts.first().map(|p| p.as_path())
        };
        Err(backend_error(code, index, missing()).at(object.or(job.output).unwrap_or(&path)))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_sfx_tests {
    use super::*;

    fn elf_sfx_with(signature: &[u8]) -> (tempfile::TempDir, PathBuf, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("archive.sfx");
        let mut prefix = b"\x7fELFsynthetic-stub".to_vec();
        prefix.extend_from_slice(signature);
        (dir, path, prefix)
    }

    #[test]
    fn rar_sfx_requires_elf_sfx_name_and_rar_signature() {
        let (_dir, path, prefix) = elf_sfx_with(b"Rar!\x1a\x07\x00");
        let mut prefix = prefix;
        prefix.push(0);
        assert_eq!(linux_rar_sfx_candidate(&path, &prefix), Some(Format::Rar));

        let non_elf = prefix.strip_prefix(b"\x7fELF").unwrap();
        assert_eq!(linux_rar_sfx_candidate(&path, non_elf), None);

        let wrong_extension = path.with_extension("bin");
        assert_eq!(linux_rar_sfx_candidate(&wrong_extension, &prefix), None);

        let (_dir, path5, prefix5) = elf_sfx_with(b"Rar!\x1a\x07\x01");
        let mut prefix5 = prefix5;
        prefix5.push(0);
        assert_eq!(
            linux_rar_sfx_candidate(&path5, &prefix5),
            Some(Format::Rar5)
        );
    }

    #[test]
    fn rar_sfx_signature_scan_stops_at_four_mib() {
        let (_dir, path, mut prefix) = elf_sfx_with(b"not-a-rar-signature");
        prefix.resize(RAR_SFX_PREFIX_LIMIT, b'x');
        prefix.extend_from_slice(b"Rar!\x1a\x07\x00");
        assert_eq!(linux_rar_sfx_candidate(&path, &prefix), None);
    }
}
