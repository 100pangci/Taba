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
#[derive(Debug, Clone, Serialize)]
pub struct Error {
    pub code: Code,
    pub message: String,
    pub path: Option<String>,
    #[serde(skip)]
    pub partial: Option<Box<Report>>,
}
impl Error {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
            partial: None,
        }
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
        Self::new(Code::Cancelled, "已取消任务")
    }
    pub fn conflict(p: impl AsRef<Path>) -> Self {
        Self::new(
            Code::Conflict,
            "目标已存在或已变化，请换名、选择其他目录或取消",
        )
        .at(p)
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

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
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
}
fn is_zero(n: &u64) -> bool {
    *n == 0
}
impl Report {
    pub fn has_output(&self) -> bool {
        !self.completed.is_empty() || !self.created_parents.is_empty()
    }
    pub fn is_partial(&self) -> bool {
        self.warnings != 0 || !self.skipped.is_empty() || !self.failed.is_empty()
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
            "zip" | "apk" | "jar" => Some(Self::Zip),
            "7z" | "7zip" | "seven" => Some(Self::Seven),
            "rar" | "rar4" => Some(Self::Rar),
            "rar5" | "r5" => Some(Self::Rar5),
            "tar" => Some(Self::Tar),
            "gz" | "gzip" | "tgz" => Some(Self::Gzip),
            "bz2" | "bzip2" => Some(Self::Bzip2),
            "xz" => Some(Self::Xz),
            "zst" | "zstd" => Some(Self::Zstd),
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
        Format::from_name(&name)
            .ok_or_else(|| serde::de::Error::custom(format!("未知的压缩格式：{name}")))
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
    pub fn capabilities(self, level: Level) -> Capabilities {
        let write = matches!(self, Self::Zip | Self::Seven);
        let seven = self == Self::Seven;
        let rar = cfg!(any(windows, target_os = "linux")) && self == Self::Rar;
        Capabilities {
            create: write || rar,
            delete: write,
            dictionary: seven && level != Level::Store,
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
    pub fn for_path(p: &Path) -> Option<Self> {
        match p.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "zip" | "apk" | "jar" => Some(Self::Zip),
            "rar" => Some(Self::Rar),
            "7z" => Some(Self::Seven),
            "tar" => Some(Self::Tar),
            "gz" | "tgz" => Some(Self::Gzip),
            "bz2" | "tbz2" => Some(Self::Bzip2),
            "xz" | "txz" => Some(Self::Xz),
            "zst" | "tzst" => Some(Self::Zstd),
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
        match self {
            Self::Store => "存储",
            Self::Fastest => "最快",
            Self::Fast => "快速",
            Self::Good => "较好",
            Self::Normal => "标准",
            Self::Max => "最大",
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
}
impl Conflict {
    pub fn label_id(self) -> &'static str {
        match self {
            Self::Ask => "form.ask",
            Self::Fail => "form.stop",
            Self::Skip => "form.skip",
            Self::Rename => "form.rename",
            Self::Overwrite => "form.replace",
        }
    }
    pub fn label(self) -> &'static str {
        crate::Language::Chinese.text(self.label_id())
    }
}
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Entry {
    pub index: u32,
    pub path: String,
    pub raw_path: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub size: Option<u64>,
    pub packed_size: Option<u64>,
    pub modified: Option<u64>,
    #[serde(skip)]
    pub created: Option<u64>,
    #[serde(skip)]
    pub accessed: Option<u64>,
    pub crc: Option<String>,
    pub method: String,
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
impl Entry {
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
            return Err(Error::new(
                Code::Limit,
                "条目路径层级超过 512，请缩短目录层级",
            ));
        }
        Ok(())
    }
    pub(crate) fn charge(&mut self, len: usize) -> Result<()> {
        self.names = self.names.saturating_add(1);
        self.bytes = self.bytes.saturating_add(len);
        if self.names > 2_000_000 || self.bytes > 256 * 1024 * 1024 {
            return Err(Error::new(
                Code::Limit,
                "索引超过 200 万行或名称总长超过 256 MiB，请缩小压缩包规模",
            ));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Archive {
    #[serde(skip)]
    pub(crate) backing: Option<std::sync::Arc<crate::compound::Backing>>,
    pub path: PathBuf,
    pub format: Format,
    pub parts: Vec<PathBuf>,
    pub entries: Vec<Entry>,
    pub header_encrypted: bool,
    pub warnings: u64,
    #[serde(skip)]
    pub metadata_lock: bool,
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
                return Err(Error::new(Code::Changed, "压缩包已被修改，请刷新后重试").at(path));
            }
        }
        Ok(())
    }
    pub fn delete_reason(&self) -> Option<&'static str> {
        if !self.format.capabilities(Level::Normal).delete {
            Some("RAR / RAR5 只读")
        } else if self.encrypted() {
            Some("加密压缩包禁止删除条目")
        } else if self.parts.len() != 1 || crate::is_volume(&self.path) {
            Some("分卷包禁止删除条目")
        } else if self.warnings != 0 {
            Some("压缩包有警告，无法保证保留内容")
        } else if self.metadata_lock {
            Some("压缩包包含注释或附加数据，无法保证完整保留")
        } else if self.entries.iter().any(|e| e.link) {
            Some("包内存在链接，禁止修改")
        } else if self.stamps.iter().any(|s| s.readonly) {
            Some("压缩包为只读")
        } else {
            None
        }
    }
}
#[derive(Clone, Default)]
pub struct CreateOptions {
    pub format: Format,
    pub level: Level,
    pub dictionary: Option<u64>,
    pub volume: Option<u64>,
    pub password: Option<Secret>,
    pub encrypt_names: bool,
    pub recovery_percent: Option<u8>,
    pub cache_dir: Option<PathBuf>,
    pub solid: bool,
}
impl CreateOptions {
    pub fn validate(&self, path: &Path) -> Result<()> {
        let available = self.format.capabilities(self.level);
        if !available.create {
            return Err(Error::new(Code::Unsupported, "仅支持创建 ZIP 或 7z"));
        }
        if self.format != Format::Rar
            && (self.solid
                || self.recovery_percent.is_some()
                || self.cache_dir.is_some()
                || matches!(self.level, Level::Fastest | Level::Good))
        {
            return Err(Error::invalid(
                "固实、恢复记录、缓存目录和最快/较好等级仅用于 RAR",
            ));
        }
        if self
            .recovery_percent
            .is_some_and(|n| !(1..=100).contains(&n))
        {
            return Err(Error::invalid("RAR 恢复记录限 1–100%，关闭时不传此参数"));
        }
        if self.format == Format::Rar && self.volume.is_some_and(|v| v < 65536) {
            return Err(Error::invalid("RAR 单卷至少为 64 KiB"));
        }
        if path.extension().is_some() && Format::for_path(path) != Some(self.format)
            || crate::is_volume(path)
        {
            return Err(Error::invalid(format!(
                "扩展名应为 .{}，请修改文件名",
                self.format.extension()
            ))
            .at(path));
        }
        if let Some(d) = self.dictionary {
            if !available.dictionary {
                return Err(Error::invalid("自选字典仅适用于 7z 的 LZMA2 方法"));
            }
            if !(4096..=134217728).contains(&d) || !d.is_power_of_two() {
                return Err(Error::invalid("字典应为 4 KiB 至 128 MiB 的 2 次幂"));
            }
        }
        if let Some(v) = self.volume
            && (!available.volumes || !(1024..=1 << 40).contains(&v))
        {
            return Err(Error::invalid(
                "仅 7z / RAR 支持分卷，7z 最小 1 KiB，RAR 最小 64 KiB，最大 1 TiB",
            ));
        }
        if self.encrypt_names && (self.password.is_none() || !available.header_encryption) {
            return Err(Error::invalid("文件名加密需要 7z 或 RAR 格式并设置密码"));
        }
        if let Some(p) = &self.password {
            validate_password(p)?;
            if self.format == Format::Rar && (p.len() > 127 || p.chars().any(char::is_control)) {
                return Err(Error::invalid(
                    "RAR 密码不得包含控制字符，UTF-8 最多 127 字节",
                ));
            }
            if self.format == Format::Zip
                && (p.len() > 99 || !p.bytes().all(|b| (32..127).contains(&b)))
            {
                return Err(Error::invalid(
                    "ZIP AES 密码限 1–99 个可打印 ASCII 字符，中文密码请使用 7z",
                ));
            }
        }
        Ok(())
    }
}
pub fn validate_password(p: &str) -> Result<()> {
    if p.is_empty() || p.contains(['\0', '\r', '\n']) || p.encode_utf16().count() > 1024 {
        return Err(Error::invalid(
            "密码限 1–1024 个 UTF-16 单元，不能含空字符或换行",
        ));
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
        _ => return Err(Error::invalid("容量单位应为 B、KiB、MiB 或 GiB")),
    };
    digits
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(mul))
        .filter(|v| *v > 0)
        .ok_or_else(|| Error::invalid("容量须为正整数且不能溢出"))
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
