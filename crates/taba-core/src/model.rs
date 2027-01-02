use crate::SalvageItem;
use serde::{Deserialize, Serialize};
use std::{
    fmt, io,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub type Result<T> = std::result::Result<T, Error>;
pub type Secret = Zeroizing<String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    Usage,
    MissingEngine,
    NotFound,
    Unsupported,
    InvalidOption,
    PasswordRequired,
    WrongPassword,
    MissingVolume,
    Corrupt,
    Permission,
    Io,
    Space,
    Cancelled,
    Conflict,
    Changed,
    UnsafePath,
    Ambiguous,
    MissingEntry,
    Limit,
    ReadOnly,
    Internal,
}
/// Machine output retains its original message. Only explicitly named
/// diagnostics can be localized. Parameters can contain arbitrary text.
#[derive(Debug, Clone)]
pub(crate) struct Diagnostic {
    pub id: &'static str,
    pub args: Vec<(&'static str, String)>,
    labels: Vec<(&'static str, &'static str)>,
    cause: Option<Box<Diagnostic>>,
}
impl Diagnostic {
    pub(crate) fn render(&self, lang: crate::Language) -> String {
        let cause = self.cause.as_ref().map(|c| c.render(lang));
        let mut args = self
            .args
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect::<Vec<_>>();
        args.extend(self.labels.iter().map(|(key, id)| (*key, lang.text(id))));
        if let Some(value) = &cause {
            args.push(("error", value));
        }
        lang.format(self.id, &args)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Error {
    pub code: Code,
    pub message: String,
    pub path: Option<String>,
    #[serde(skip)]
    pub partial: Option<Box<Report>>,
    /// Remaining extraction paths for the interactive cancellation report.
    #[serde(skip)]
    pub unprocessed: Box<[String]>,
    #[serde(skip)]
    pub(crate) diagnostic: Option<Box<Diagnostic>>,
}
impl Error {
    /// Stable localization key for mapping validation errors back to editors.
    pub fn diagnostic_id(&self) -> Option<&'static str> {
        self.diagnostic.as_ref().map(|d| d.id)
    }
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
            partial: None,
            diagnostic: None,
            unprocessed: Box::default(),
        }
    }
    pub fn msg(code: Code, id: &'static str) -> Self {
        Self::localized(code, id, [])
    }
    pub fn option(id: &'static str) -> Self {
        Self::msg(Code::InvalidOption, id)
    }
    pub fn localized<const N: usize>(
        code: Code,
        id: &'static str,
        args: [(&'static str, String); N],
    ) -> Self {
        let diagnostic = Box::new(Diagnostic {
            id,
            args: args.into(),
            labels: Vec::new(),
            cause: None,
        });
        let mut error = Self::new(code, diagnostic.render(crate::Language::Chinese));
        error.diagnostic = Some(diagnostic);
        error
    }
    pub fn label(mut self, key: &'static str, id: &'static str) -> Self {
        if let Some(info) = self.diagnostic.as_mut() {
            info.labels.push((key, id));
            self.message = info.render(crate::Language::Chinese);
        }
        self
    }
    pub fn caused_by(mut self, cause: Error) -> Self {
        if let Some(info) = self.diagnostic.as_mut() {
            if cause.diagnostic.is_some() {
                info.cause = cause.diagnostic;
            } else {
                info.args.push(("error", cause.message));
            }
            self.message = info.render(crate::Language::Chinese);
        }
        self
    }
    pub fn at(mut self, p: impl AsRef<Path>) -> Self {
        self.path = Some(p.as_ref().display().to_string());
        self
    }
    // Same-volume staging directories have normally disappeared by the time
    // a caller sees the error. Name the actual requested output on that volume.
    pub(crate) fn space_at(self, target: &Path) -> Self {
        if self.code == Code::Space {
            self.at(target)
        } else {
            self
        }
    }
    pub fn io(e: io::Error, p: impl AsRef<Path>) -> Self {
        Self::from(e).at(p)
    }
    pub fn cancelled() -> Self {
        Self::msg(Code::Cancelled, "error.cancelled")
    }
    pub fn conflict(p: impl AsRef<Path>) -> Self {
        Self::msg(Code::Conflict, "error.overwrite").at(p)
    }
    pub fn invalid(m: impl Into<String>) -> Self {
        Self::new(Code::InvalidOption, m)
    }
    pub fn exit_code(&self) -> i32 {
        if self.code == Code::Cancelled {
            return 130;
        }
        if self
            .partial
            .as_ref()
            .is_some_and(|p| p.has_output() || !p.skipped.is_empty())
        {
            return 4;
        }
        match self.code {
            Code::Usage | Code::InvalidOption => 2,
            Code::Conflict | Code::Changed => 3,
            _ => 1,
        }
    }
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        use io::ErrorKind::*;
        let code = match e.kind() {
            NotFound => Code::NotFound,
            PermissionDenied => Code::Permission,
            AlreadyExists => Code::Conflict,
            StorageFull => Code::Space,
            _ => Code::Io,
        };
        Self::new(code, e.to_string())
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)?;
        if let Some(path) = &self.path {
            write!(f, " · {path}")?;
        }
        Ok(())
    }
}
impl std::error::Error for Error {}

/// Issued only after comparing the published archive with the validated
/// candidate. These private, in-process receipts never enter JSON or history.
#[derive(Clone, Debug)]
pub struct ArchivePublication {
    pub(crate) path: PathBuf,
    pub(crate) before: crate::Stamp,
    pub(crate) version: crate::Stamp,
    pub(crate) digest: [u8; 32],
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    #[serde(skip)]
    pub publications: Vec<ArchivePublication>,
    #[serde(skip_serializing_if = "is_zero")]
    pub warnings: u64,
    pub completed: Vec<String>,
    /// New implicit ancestors only. Explicit directory entries stay in completed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub created_parents: Vec<String>,
    pub skipped: Vec<String>,
    pub renamed: Vec<(String, String)>,
    pub failed: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compression: Option<Compression>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub salvage: Option<Vec<SalvageItem>>,
}
fn is_zero(n: &u64) -> bool {
    *n == 0
}
impl Report {
    pub fn has_output(&self) -> bool {
        !self.completed.is_empty() || !self.created_parents.is_empty()
    }
    pub fn is_partial(&self) -> bool {
        self.salvage.is_some()
            || self.warnings != 0
            || !self.skipped.is_empty()
            || !self.failed.is_empty()
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Compression {
    pub methods: Vec<String>,
    pub dictionary_limit: Option<u64>,
    pub encrypted: bool,
    pub header_encrypted: bool,
    pub volume_count: usize,
}
impl Compression {
    pub fn describe(&self) -> String {
        self.describe_in(crate::Language::Chinese)
    }
    pub fn describe_in(&self, lang: crate::Language) -> String {
        let names = if self.methods.is_empty() {
            lang.text("task.no_data").into()
        } else {
            self.methods.join(" / ")
        };
        if let Some(v) = self.dictionary_limit {
            lang.format(
                "task.compression",
                &[("methods", &names), ("size", &size(v))],
            )
        } else {
            lang.format("task.method", &[("methods", &names)])
        }
    }
}
/// The containers the engine can open. The written name is part of the
/// settings file format and must not change; older spellings stay readable.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum Format {
    #[default]
    Zip = 0x1,
    Seven = 0x7,
    Rar = 0x3,
    Rar5 = 0xcc,
    Tar = 0xee,
    Gzip = 0xef,
    Bzip2 = 0x2,
    Xz = 0xc,
    Zstd = 0xe,
    Cab = 0x8,
    Compound = 0xe5,
    Iso = 0xe7,
    Udf = 0xe0,
    Wim = 0xe6,
    Nsis = 0x9,
    Ar = 0xec,
    Rpm = 0xeb,
    Arj = 0x4,
    Lzh = 0x6,
    Cpio = 0xed,
    Chm = 0xe9,
}
const APP_PACKAGES: &[&str] = &["apk", "jar", "aab", "xpi", "appx", "msix"];
impl Format {
    pub(crate) const ALL: [Self; 21] = [
        Self::Zip,
        Self::Seven,
        Self::Rar,
        Self::Rar5,
        Self::Tar,
        Self::Gzip,
        Self::Bzip2,
        Self::Xz,
        Self::Zstd,
        Self::Cab,
        Self::Compound,
        Self::Iso,
        Self::Udf,
        Self::Wim,
        Self::Nsis,
        Self::Ar,
        Self::Rpm,
        Self::Arj,
        Self::Lzh,
        Self::Cpio,
        Self::Chm,
    ];
    /// The name written to settings files and reports.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Seven => "7z",
            Self::Rar => "rar",
            Self::Rar5 => "rar5",
            Self::Tar => "tar",
            Self::Gzip => "gzip",
            Self::Bzip2 => "bzip2",
            Self::Xz => "xz",
            Self::Zstd => "zstd",
            Self::Cab => "cab",
            Self::Compound => "compound",
            Self::Iso => "iso",
            Self::Udf => "udf",
            Self::Wim => "wim",
            Self::Nsis => "nsis",
            Self::Ar => "ar",
            Self::Rpm => "rpm",
            Self::Arj => "arj",
            Self::Lzh => "lzh",
            Self::Cpio => "cpio",
            Self::Chm => "chm",
        }
    }
    /// Read a format name. Older releases and hand-written command lines use
    /// a few more spellings; unknown names are refused instead of guessed.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "zip" => Some(Self::Zip),
            ext if APP_PACKAGES.contains(&ext) => Some(Self::Zip),
            "7z" | "7zip" | "seven" => Some(Self::Seven),
            "rar" | "rar4" => Some(Self::Rar),
            "rar5" | "r5" => Some(Self::Rar5),
            "tar" => Some(Self::Tar),
            "gz" | "gzip" | "tgz" | "tar.gz" => Some(Self::Gzip),
            "bz2" | "bzip2" | "tar.bz2" | "tbz2" => Some(Self::Bzip2),
            "xz" | "tar.xz" | "txz" => Some(Self::Xz),
            "zst" | "zstd" | "tar.zst" | "tzst" => Some(Self::Zstd),
            "msi" | "msp" | "msm" => Some(Self::Compound),
            "esd" => Some(Self::Wim),
            "deb" | "udeb" => Some(Self::Ar),
            "lha" => Some(Self::Lzh),
            name => Self::ALL.into_iter().find(|f| f.tag() == name),
        }
    }
    /// Identify the container from its header. A file name is only a hint, so
    /// the first bytes decide which format the engine is asked for.
    pub fn detect(head: &[u8]) -> Option<Self> {
        const RAR5: &[u8] = b"Rar!\x1a\x07\x01";
        const RAR: &[u8] = b"Rar!\x1a\x07\x00";
        const SEVEN: &[u8] = b"7z\xbc\xaf\x27\x1c";
        const ZIP_ENTRY: &[u8] = b"PK\x03\x04";
        const ZIP_EMPTY: &[u8] = b"PK\x05\x06";
        const ZIP_SPAN: &[u8] = b"PK\x07\x08";
        const GZIP: &[u8] = b"\x1f\x8b";
        const BZIP2: &[u8] = b"BZh";
        const XZ: &[u8] = b"\xfd7zXZ\0";
        const ZSTD: &[u8] = b"\x28\xb5\x2f\xfd";
        if head.starts_with(RAR5) {
            Some(Self::Rar5)
        } else if head.starts_with(RAR) {
            Some(Self::Rar)
        } else if head.starts_with(SEVEN) {
            Some(Self::Seven)
        } else if head.starts_with(ZIP_ENTRY)
            || head.starts_with(ZIP_EMPTY)
            || head.starts_with(ZIP_SPAN)
        {
            Some(Self::Zip)
        } else if head.starts_with(GZIP) {
            Some(Self::Gzip)
        } else if head.starts_with(BZIP2) {
            Some(Self::Bzip2)
        } else if head.starts_with(XZ) {
            Some(Self::Xz)
        } else if head.starts_with(ZSTD) {
            Some(Self::Zstd)
        } else if head.starts_with(b"MSCF\0\0\0\0") {
            Some(Self::Cab)
        } else if head.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
            Some(Self::Compound)
        } else if head.starts_with(b"MSWIM\0\0\0") {
            Some(Self::Wim)
        } else if head.starts_with(b"!<arch>\n") {
            Some(Self::Ar)
        } else if head.starts_with(b"\xed\xab\xee\xdb") {
            Some(Self::Rpm)
        } else if head.starts_with(b"\x60\xea") {
            Some(Self::Arj)
        } else if head.get(2..5) == Some(b"-lh") {
            Some(Self::Lzh)
        } else if head.starts_with(b"07070")
            || head.starts_with(b"\xc7q")
            || head.starts_with(b"q\xc7")
        {
            Some(Self::Cpio)
        } else if head.starts_with(b"ITSF\x03\0\0\0") {
            Some(Self::Chm)
        } else if head.len() >= 262 && &head[257..262] == b"ustar" {
            Some(Self::Tar)
        } else {
            None
        }
    }
}
impl Serialize for Format {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.tag())
    }
}
impl<'de> Deserialize<'de> for Format {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let name = String::deserialize(d)?;
        Format::from_name(&name).ok_or_else(|| {
            serde::de::Error::custom(
                crate::Language::Chinese.format("error.format", &[("name", &name)]),
            )
        })
    }
}
/// Declared engine capabilities. All formats here are readable and testable.
/// Modification still requires the per-archive checks in delete_reason().
/// The deployed engine can support less than declared; `crate::engine_support`
/// reports what the installed engine really has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub create: bool,
    pub delete: bool,
    pub dictionary: bool,
    pub volumes: bool,
    pub header_encryption: bool,
}
impl Format {
    pub fn algorithms(self, level: Level) -> &'static [Algorithm] {
        use Algorithm::*;
        if level == Level::Store {
            return &[Auto];
        }
        match self {
            Self::Zip => &[Auto, Deflate, Deflate64, Bzip2, Lzma, Ppmd],
            Self::Seven => &[Auto, Lzma2, Lzma, Bzip2, Ppmd],
            _ => &[Auto],
        }
    }
    pub fn accepts_output(self, path: &Path) -> bool {
        if path.extension().is_none() {
            return true;
        }
        if !self.tar_stream() {
            return path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(self.extension()));
        }
        let Some(file) = path.file_name().and_then(|x| x.to_str()) else {
            return false;
        };
        let name = file.to_ascii_lowercase();
        name.ends_with(&format!(".{}", self.output_extension()))
            || name.ends_with(&format!(".t{}", self.extension()))
    }
    pub fn capabilities(self, level: Level) -> Capabilities {
        let write = matches!(self, Self::Zip | Self::Seven);
        let seven = self == Self::Seven;
        let rar = cfg!(any(windows, target_os = "linux")) && self == Self::Rar;
        Capabilities {
            create: write || rar || matches!(self, Self::Tar | Self::Gzip | Self::Bzip2 | Self::Xz),
            delete: write,
            dictionary: (seven || rar || self == Self::Xz) && level != Level::Store,
            volumes: seven || rar,
            header_encryption: seven || rar,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Zip => "ZIP",
            Self::Seven => "7z",
            Self::Rar => "RAR",
            Self::Rar5 => "RAR5",
            Self::Tar => "TAR",
            Self::Gzip => "GZip",
            Self::Bzip2 => "BZip2",
            Self::Xz => "XZ",
            Self::Zstd => "Zstandard",
            Self::Cab => "CAB",
            Self::Compound => "COMPOUND",
            Self::Iso => "ISO",
            Self::Udf => "UDF",
            Self::Wim => "WIM",
            Self::Nsis => "NSIS",
            Self::Ar => "AR",
            Self::Rpm => "RPM",
            Self::Arj => "ARJ",
            Self::Lzh => "LZH",
            Self::Cpio => "CPIO",
            Self::Chm => "CHM",
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Seven => "7z",
            Self::Rar | Self::Rar5 => "rar",
            Self::Tar => "tar",
            Self::Gzip => "gz",
            Self::Bzip2 => "bz2",
            Self::Xz => "xz",
            Self::Zstd => "zst",
            Self::Compound => "msi",
            Self::Ar => "deb",
            _ => self.tag(),
        }
    }
    pub fn writable(self) -> bool {
        self.capabilities(Level::Normal).create
    }
    pub fn tar_stream(self) -> bool {
        matches!(self, Self::Gzip | Self::Bzip2 | Self::Xz | Self::Zstd)
    }
    pub fn output_extension(self) -> &'static str {
        match self {
            Self::Gzip => "tar.gz",
            Self::Bzip2 => "tar.bz2",
            Self::Xz => "tar.xz",
            Self::Zstd => "tar.zst",
            _ => self.extension(),
        }
    }
    /// An executable extension is only a read-only probe hint. It never
    /// names a decoder, permits launching code or selects a writer.
    pub fn executable_hint(p: &Path) -> bool {
        p.extension().is_some_and(|v| v.eq_ignore_ascii_case("exe"))
    }
    pub fn package_hint(p: &Path) -> bool {
        p.extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| APP_PACKAGES.iter().any(|s| ext.eq_ignore_ascii_case(s)))
    }
    pub fn for_path(p: &Path) -> Option<Self> {
        match p.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            ext if ext.len() == 3
                && (b'r'..=b'z').contains(&ext.as_bytes()[0])
                && ext.as_bytes()[1..].iter().all(u8::is_ascii_digit) =>
            {
                Some(Self::Rar)
            }
            "tbz2" => Some(Self::Bzip2),
            "txz" => Some(Self::Xz),
            "tzst" => Some(Self::Zstd),
            ext if ext.len() >= 3
                && ext.bytes().all(|b| b.is_ascii_digit())
                && p.file_stem()?
                    .to_str()?
                    .to_ascii_lowercase()
                    .ends_with(".7z") =>
            {
                Some(Self::Seven)
            }
            ext => Self::from_name(ext),
        }
    }
}
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Store,
    Fastest,
    Fast,
    #[default]
    Normal,
    Good,
    Max,
}
impl Level {
    pub fn number(self) -> u32 {
        match self {
            Self::Store => 0,
            Self::Fastest | Self::Fast => 1,
            Self::Good => 7,
            Self::Normal => 5,
            Self::Max => 9,
        }
    }
    pub fn label(self) -> &'static str {
        crate::Language::Chinese.text(self.label_id())
    }
    pub fn label_id(self) -> &'static str {
        match self {
            Self::Store => "form.store",
            Self::Fastest => "form.fastest",
            Self::Fast => "form.fast",
            Self::Good => "form.good",
            Self::Normal => "form.normal",
            Self::Max => "form.max",
        }
    }
    pub fn method(self, f: Format) -> &'static str {
        if self == Self::Store {
            "Copy"
        } else if f == Format::Rar {
            "RAR"
        } else if f == Format::Seven {
            "LZMA2"
        } else {
            "Deflate"
        }
    }
}
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Conflict {
    Ask,
    #[default]
    Fail,
    Skip,
    Rename,
    Overwrite,
    Newer,
}
impl Conflict {
    pub fn label_id(self) -> &'static str {
        match self {
            Self::Ask => "form.ask",
            Self::Fail => "form.stop",
            Self::Skip => "form.skip",
            Self::Rename => "form.rename",
            Self::Overwrite => "form.replace",
            Self::Newer => "form.newer",
        }
    }
    pub fn label(self) -> &'static str {
        crate::Language::Chinese.text(self.label_id())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub index: u32,
    pub path: String,
    /// SDK spelling when it differs from the display path. Read via raw_path().
    pub original_path: Option<Box<str>>,
    pub kind: Kind,
    pub size: Option<u64>,
    pub packed_size: Option<u64>,
    pub modified: Option<u64>,
    pub created: Option<std::num::NonZeroU64>,
    pub accessed: Option<std::num::NonZeroU64>,
    pub crc: Option<u32>,
    pub method: std::sync::Arc<str>,
    pub encrypted: bool,
    pub link: bool,
    pub attributes: u32,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    File,
    Directory,
}
impl Serialize for Entry {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut record = serializer.serialize_struct("Entry", 12)?;
        record.serialize_field("index", &self.index)?;
        record.serialize_field("path", &self.path)?;
        record.serialize_field("raw_path", self.raw_path())?;
        record.serialize_field("type", &self.kind)?;
        record.serialize_field("size", &self.size)?;
        record.serialize_field("packed_size", &self.packed_size)?;
        record.serialize_field("modified", &self.modified)?;
        record.serialize_field("crc", &self.crc.map(|n| format!("{n:08X}")))?;
        record.serialize_field("method", self.method.as_ref())?;
        record.serialize_field("encrypted", &self.encrypted)?;
        record.serialize_field("link", &self.link)?;
        record.serialize_field("attributes", &self.attributes)?;
        record.end()
    }
}
impl Entry {
    pub fn raw_path(&self) -> &str {
        self.original_path.as_deref().unwrap_or(&self.path)
    }
    // Pin the SDK spelling before applying a different display encoding.
    pub(crate) fn set_decoded_path(&mut self, path: String) {
        let old = std::mem::replace(&mut self.path, path);
        if self.original_path.is_none() && old != self.path {
            self.original_path = Some(old.into_boxed_str());
        }
    }
    pub fn dir(&self) -> bool {
        self.kind == Kind::Directory
    }
}
/// Count both explicit members and implied directories before allocating
/// auxiliary maps. Very deep paths can expand into many long prefix strings.
#[derive(Default)]
pub(crate) struct IndexBudget {
    names: usize,
    bytes: usize,
}
impl IndexBudget {
    pub(crate) fn path_depth(path: &str) -> Result<()> {
        if path.split('/').nth(512).is_some() {
            return Err(Error::msg(Code::Limit, "model.depth"));
        }
        Ok(())
    }
    pub(crate) fn charge(&mut self, len: usize) -> Result<()> {
        self.names = self.names.saturating_add(1);
        self.bytes = self.bytes.saturating_add(len);
        if self.names > 2_000_000 || self.bytes > 256 * 1024 * 1024 {
            return Err(Error::msg(Code::Limit, "model.limit"));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Archive {
    #[serde(skip)]
    pub(crate) manual_names: Option<(&'static str, std::sync::Arc<Archive>)>,
    #[serde(skip)]
    pub(crate) backing: Option<std::sync::Arc<crate::compound::Backing>>,
    #[serde(skip)]
    pub(crate) parent: Option<std::sync::Arc<Archive>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub chain: Vec<crate::Member>,
    #[serde(skip)]
    pub suggested: PathBuf,
    pub path: PathBuf,
    pub format: Format,
    pub parts: Vec<PathBuf>,
    pub entries: Vec<Entry>,
    pub header_encrypted: bool,
    pub warnings: u64,
    #[serde(skip)]
    pub metadata_lock: bool,
    #[serde(skip)]
    pub(crate) protected: bool,
    #[serde(skip)]
    pub(crate) solid: bool,
    #[serde(skip)]
    pub(crate) directory_id: u128,
    #[serde(skip)]
    pub stamps: Vec<crate::Stamp>,
}
impl Archive {
    pub fn encrypted(&self) -> bool {
        self.header_encrypted || self.entries.iter().any(|v| v.encrypted)
    }
    pub fn check_source(&self) -> Result<()> {
        self.check_source_with(&crate::Control::default())
    }
    pub fn check_source_with(&self, control: &crate::Control) -> Result<()> {
        self.check_backing()?;
        for (path, before) in self.parts.iter().zip(&self.stamps) {
            control.check()?;
            if &crate::stamp(path)? != before {
                return Err(Error::msg(Code::Changed, "model.changed").at(path));
            }
        }
        Ok(())
    }
    pub fn delete_reason(&self) -> Option<&'static str> {
        self.delete_block()
            .map(|id| crate::Language::Chinese.text(id))
    }
    pub fn delete_block(&self) -> Option<&'static str> {
        if self.parent.is_some() {
            Some("nested.delete")
        } else if !self.format.capabilities(Level::Normal).delete {
            Some("model.rar")
        } else if self.encrypted() {
            Some("model.encrypted")
        } else if self.parts.len() != 1 || crate::is_volume(&self.path) {
            Some("model.split")
        } else if self.warnings != 0 {
            Some("model.warning")
        } else if self.metadata_lock {
            Some("model.metadata")
        } else if self.entries.iter().any(|e| e.link) {
            Some("model.links")
        } else if self.stamps.iter().any(|s| s.readonly) {
            Some("model.readonly")
        } else {
            None
        }
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Algorithm {
    #[default]
    Auto,
    Deflate,
    Deflate64,
    Bzip2,
    Lzma,
    Lzma2,
    Ppmd,
}
impl Algorithm {
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Deflate => "Deflate",
            Self::Deflate64 => "Deflate64",
            Self::Bzip2 => "BZip2",
            Self::Lzma => "LZMA",
            Self::Lzma2 => "LZMA2",
            Self::Ppmd => "PPMd",
        }
    }
}
#[derive(Clone, Default)]
pub struct CreateOptions {
    pub format: Format,
    pub level: Level,
    pub algorithm: Algorithm,
    pub threads: Option<u32>,
    pub recovery_volumes: Option<u16>,
    pub sfx: bool,
    pub test_after: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub dictionary: Option<u64>,
    pub volume: Option<u64>,
    pub password: Option<Secret>,
    pub encrypt_names: bool,
    pub recovery_percent: Option<u8>,
    pub cache_dir: Option<PathBuf>,
    pub solid: bool,
}
impl CreateOptions {
    pub fn output_extension(&self) -> &'static str {
        if self.sfx {
            if cfg!(windows) { "exe" } else { "sfx" }
        } else {
            self.format.output_extension()
        }
    }
    pub fn validate(&self, path: &Path) -> Result<()> {
        let available = self.format.capabilities(self.level);
        if !available.create {
            return Err(Error::msg(Code::Unsupported, "model.create"));
        }
        if !self.format.algorithms(self.level).contains(&self.algorithm) {
            return Err(Error::option("model.algorithm"));
        }
        if self.threads.is_some_and(|n| {
            !(1..=32).contains(&n) || self.format == Format::Tar || self.level == Level::Store
        }) {
            return Err(Error::option("model.threads"));
        }
        if self.format == Format::Gzip && self.threads.is_some_and(|n| n > 1) {
            return Err(Error::option("model.gzip_threads"));
        }
        if self.solid && !matches!(self.format, Format::Rar | Format::Seven) {
            return Err(Error::option("model.solid"));
        }
        if (self.format == Format::Tar || self.format.tar_stream()) && self.password.is_some() {
            return Err(Error::option("model.tar_password"));
        }
        if self.format == Format::Tar && !matches!(self.level, Level::Normal | Level::Store)
            || self.format.tar_stream() && self.level == Level::Store
        {
            return Err(Error::option("model.tar_level"));
        }
        if self
            .recovery_volumes
            .is_some_and(|n| self.volume.is_none() || !(1..=4095).contains(&n))
        {
            return Err(Error::option("model.rev"));
        }
        if self.sfx && (self.format != Format::Rar || self.volume.is_some()) {
            return Err(Error::msg(Code::Unsupported, "model.sfx"));
        }
        if self.format != Format::Rar
            && (self.recovery_volumes.is_some()
                || self.recovery_percent.is_some()
                || self.cache_dir.is_some()
                || matches!(self.level, Level::Fastest | Level::Good))
        {
            return Err(Error::option("model.rar_settings"));
        }
        if self
            .recovery_percent
            .is_some_and(|n| !(1..=100).contains(&n))
        {
            return Err(Error::option("model.recovery"));
        }
        if self.format == Format::Rar && self.volume.is_some_and(|v| v < 65536) {
            return Err(Error::option("model.minimum"));
        }
        let name_ok = if self.sfx {
            path.extension()
                .is_none_or(|ext| ext.eq_ignore_ascii_case(self.output_extension()))
        } else {
            self.format.accepts_output(path)
        };
        if Format::package_hint(path) || !name_ok || crate::is_volume(path) {
            return Err(Error::localized(
                Code::InvalidOption,
                "error.extension",
                [("extension", self.output_extension().to_string())],
            )
            .at(path));
        }
        if let Some(d) = self.dictionary {
            if self.format == Format::Rar && d < 128 * 1024 {
                return Err(Error::option("model.rar_dictionary"));
            }
            if !available.dictionary
                || !matches!(
                    self.algorithm,
                    Algorithm::Auto | Algorithm::Lzma | Algorithm::Lzma2
                )
            {
                return Err(Error::option("model.dictionary"));
            }
            if !(4096..=134217728).contains(&d) || !d.is_power_of_two() {
                return Err(Error::option("model.power"));
            }
        }
        if let Some(v) = self.volume
            && (!available.volumes || !(1024..=1 << 40).contains(&v))
        {
            return Err(Error::option("model.volume"));
        }
        if self.encrypt_names && (self.password.is_none() || !available.header_encryption) {
            return Err(Error::option("model.names"));
        }
        if let Some(p) = &self.password {
            validate_password(p)?;
            if self.format == Format::Rar && (p.len() > 127 || p.chars().any(char::is_control)) {
                return Err(Error::option("model.rar_password"));
            }
            if self.format == Format::Zip
                && (p.len() > 99 || !p.bytes().all(|b| (32..127).contains(&b)))
            {
                return Err(Error::option("model.zip_password"));
            }
        }
        Ok(())
    }
}
pub fn validate_password(p: &str) -> Result<()> {
    if p.is_empty() || p.contains(['\0', '\r', '\n']) || p.encode_utf16().count() > 1024 {
        return Err(Error::option("model.password"));
    }
    Ok(())
}
pub fn parse_size(v: &str) -> Result<u64> {
    let s = v.trim();
    let n = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (digits, unit) = s.split_at(n);
    let mul = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kib" => 1024,
        "m" | "mib" => 1 << 20,
        "g" | "gib" => 1 << 30,
        _ => return Err(Error::option("model.unit")),
    };
    digits
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(mul))
        .filter(|v| *v > 0)
        .ok_or_else(|| Error::option("model.capacity"))
}
pub fn size(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut i = 0;
    let mut v = n as f64;
    while v >= 1024. && i + 1 < UNITS.len() {
        v /= 1024.;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}
pub fn safe_text(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
                '�'
            } else {
                c
            }
        })
        .collect()
}
pub fn timestamp(v: u64) -> String {
    let secs = (v / 10_000_000) as i64 - 11_644_473_600;
    let Ok(date) = time::OffsetDateTime::from_unix_timestamp(secs) else {
        return "–".into();
    };
    static OFFSET: std::sync::OnceLock<time::UtcOffset> = std::sync::OnceLock::new();
    let t =
        date.to_offset(*OFFSET.get_or_init(|| {
            time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC)
        }));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute()
    )
}
