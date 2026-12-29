//! 7-Zip never chooses a destination. It receives numbered staging files and exact indices.
use crate::*;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[cfg(windows)]
const BACKEND_FILE: &str = "engine/7z.dll";
#[cfg(not(windows))]
const BACKEND_FILE: &str = "engine/7z.so";

/// Bits reported by the engine probe: read support for zip, 7z, rar and
/// rar5, write support for zip and 7z, plus a flag telling that the probe
/// itself could run.
const PROBE_OK: u32 = 1 << 31;
const PROBE_READ: [u32; 4] = [1, 2, 4, 8];
const PROBE_CREATE: [u32; 2] = [16, 32];

/// Ask the deployed engine for the handlers it really has. The probe uses the
/// same factory as the reader and the writer, so its answer matches the
/// files this build can open.
mod probe {
    use std::path::Path;
    #[cfg(target_os = "linux")]
    pub fn bits(path: &Path) -> u32 {
        unsafe extern "C" {
            fn taba_probe(path: *const std::ffi::c_char) -> u32;
        }
        let Ok(text) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
            return 0;
        };
        unsafe { taba_probe(text.as_ptr()) }
    }
    #[cfg(windows)]
    pub fn bits(path: &Path) -> u32 {
        unsafe extern "C" {
            fn taba_probe(path: *const u16) -> u32;
        }
        let wide = crate::paths::win_path(path);
        unsafe { taba_probe(wide.as_ptr()) }
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    pub fn bits(_path: &Path) -> u32 {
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
}
impl FormatSupport {
    pub fn of(&self, format: Format) -> bool {
        match format {
            Format::Zip => self.zip,
            Format::Seven => self.seven,
            Format::Rar => self.rar,
            Format::Rar5 => self.rar5,
            Format::Tar | Format::Gzip | Format::Bzip2 | Format::Xz | Format::Zstd => false,
        }
    }
    pub fn any(&self) -> bool {
        self.zip || self.seven || self.rar || self.rar5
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
}
impl EngineSupport {
    /// Reading is possible unless the engine answered and named the format
    /// as missing. An engine without any handler is treated as unknown.
    pub fn can_read(&self, format: Format) -> bool {
        matches!(
            format,
            Format::Tar | Format::Gzip | Format::Bzip2 | Format::Xz | Format::Zstd
        ) || !self.installed
            || !self.read.any()
            || self.read.of(format)
    }
    /// Creating is possible unless the engine answered and named the format
    /// as missing.
    pub fn can_create(&self, format: Format) -> bool {
        !self.installed || !self.create.any() || self.create.of(format)
    }
}
static SUPPORT: std::sync::OnceLock<EngineSupport> = std::sync::OnceLock::new();

/// The capabilities of the deployed engine, probed once per process.
pub fn engine_support() -> &'static EngineSupport {
    SUPPORT.get_or_init(|| {
        let path = backend_path();
        let bits = probe::bits(&path);
        let on = |bit: u32| bits & bit != 0;
        EngineSupport {
            path,
            installed: bits & PROBE_OK != 0,
            read: FormatSupport {
                zip: on(PROBE_READ[0]),
                seven: on(PROBE_READ[1]),
                rar: on(PROBE_READ[2]),
                rar5: on(PROBE_READ[3]),
            },
            create: FormatSupport {
                zip: on(PROBE_CREATE[0]),
                seven: on(PROBE_CREATE[1]),
                rar: false,
                rar5: false,
            },
        }
    })
}

/// Report the deployed engine for the settings screen and the console.
pub fn seven_probe() -> serde_json::Value {
    let support = engine_support();
    serde_json::json!({"path":support.path,"installed":support.installed,
        "read":{"zip":support.read.zip,"7z":support.read.seven,
                "rar":support.read.rar,"rar5":support.read.rar5},
        "create":{"zip":support.create.zip,"7z":support.create.seven,"rar":false}})
}

pub fn backend_path() -> PathBuf {
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    else {
        return PathBuf::new();
    };
    // Cargo 1.100 的测试程序在 build/<crate>/<hash>/out；只允许当前构建树的固定位置。
    #[cfg(all(target_os = "linux", debug_assertions))]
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
#[derive(Default)]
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
}
impl Run<'_> {
    pub fn execute(&self, c: &Control) -> Result<Index> {
        c.check()?;
        if let Some(p) = self.password {
            validate_password(p)?;
        }
        // The engine file can be replaced by the user. A writer the engine
        // does not have must not start compressing.
        if self.mode == Mode::Create
            && matches!(self.format, Format::Zip | Format::Seven)
            && !engine_support().can_create(self.format)
        {
            return Err(Error::new(
                Code::Unsupported,
                format!("当前 7-Zip 引擎不支持创建 {}", self.format.name()),
            ));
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
            Err(Error::new(
                Code::Unsupported,
                "本版仅提供 Windows x64 与 Linux 的 7-Zip 接口",
            ))
        }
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
            entry.path.clone_from(&name);
            entry.raw_path = name;
        }
    }
}
pub fn list(path: &Path, password: Option<&str>, c: &Control) -> Result<Archive> {
    let path = normal(path)?;
    if existing(&path)?.is_none() {
        return Err(Error::new(Code::NotFound, "找不到压缩包").at(path));
    }
    c.stage("检查来源和分卷", None)?;
    let parts = volumes(&path, c)?;
    let path = parts[0].clone();
    let stamps = parts
        .iter()
        .map(|p| {
            c.check()?;
            stamp(p)
        })
        .collect::<Result<Vec<_>>>()?;
    c.stage("读取索引", None)?;
    // TAR's ustar marker is at byte 257, unlike the other short signatures.
    let mut signature = [0u8; 512];
    let mut source = File::open(&path).map_err(|e| Error::io(e, &path))?;
    let read = source.read(&mut signature)?;
    let format = match Format::detect(&signature[..read]) {
        Some(f) => f,
        None if Format::for_path(&path).is_some() => {
            return Err(
                Error::new(Code::Corrupt, "无效的压缩包头，文件可能损坏或格式不符").at(&path),
            );
        }
        None => {
            return Err(Error::new(Code::Unsupported, "仅支持 ZIP、7z 和 RAR / RAR5").at(&path));
        }
    };
    // The engine file can be replaced by the user. Ask it before the call so
    // a missing handler is named instead of a generic failure.
    if !engine_support().can_read(format) {
        return Err(Error::new(
            Code::Unsupported,
            format!(
                "当前 7-Zip 引擎不支持读取 {}，请恢复发行包内的引擎文件",
                format.name()
            ),
        )
        .at(&path));
    }
    let mut index = Run {
        mode: Mode::List,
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
        fill_single_stream_names(&mut index.entries, &path);
    }
    let arc = Archive {
        backing: None,
        path,
        format,
        parts,
        stamps,
        entries: index.entries,
        header_encrypted: index.headers,
        warnings: index.warnings,
        metadata_lock: index.metadata_lock,
    };
    arc.check_source()?;
    crate::compound::open(arc, c)
}
pub fn test(archive: &Archive, password: Option<&str>, c: &Control) -> Result<()> {
    archive.check_source()?;
    c.stage("测试压缩包", None)?;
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
    .execute(c)?;
    archive.check_source()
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
            if matches!(k, 8..=10) {
                let mut v = ctx.data.lock().unwrap();
                if k == 8 {
                    v.headers = true;
                } else if k == 9 {
                    v.warnings = n;
                } else {
                    v.metadata_lock = true
                }
            }
            ctx.c
                .update(|p| match k {
                    1 => p.total = (n > 0 && n != u64::MAX).then_some(n),
                    2 => p.done = n,
                    3 => {
                        let item = match ctx.mode {
                            Mode::Create => ctx.items.get(i as usize),
                            _ => ctx
                                .items
                                .binary_search_by_key(&i, |v| v.index)
                                .ok()
                                .map(|j| &ctx.items[j]),
                        };
                        p.item = item
                            .map(|it| it.path.clone())
                            .or_else(|| ctx.test_entries.get(i as usize).map(|e| e.path.clone()))
                            .unwrap_or_else(|| format!("#{}", i + 1));
                    }
                    4..=6 => p.bytes = p.bytes.saturating_add(n),
                    7 => p.items += 1,
                    _ => (),
                })
                .is_err() as i32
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
            index.entries.push(Entry {
                index: r.index,
                raw_path: name,
                path,
                kind,
                size: (r.size != u64::MAX).then_some(r.size),
                packed_size: (r.packed != u64::MAX).then_some(r.packed),
                modified: (r.mtime != 0).then_some(r.mtime),
                created: (r.ctime != 0).then_some(r.ctime),
                accessed: (r.atime != 0).then_some(r.atime),
                crc: (r.flags & 4 != 0).then(|| format!("{:08X}", r.crc)),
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
        let missing = || {
            Error::new(
                Code::MissingEngine,
                "未找到可用的 7-Zip x64 引擎，请恢复便携包内的 engine\\7z.dll",
            )
            .at(&path)
        };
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
            return Err(Error::new(
                Code::Changed,
                "分卷清单已变化，请重新打开压缩包",
            ));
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
                let file = if job.mode == Mode::Extract {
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
                dir: i.dir as u32,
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
            format: match job.format {
                Format::Zip => 1,
                Format::Seven => 7,
                Format::Rar => 3,
                Format::Rar5 => 0xcc,
                Format::Tar => 0xee,
                Format::Gzip => 0xef,
                Format::Bzip2 => 2,
                Format::Xz => 0x0c,
                Format::Zstd => 0x0e,
            },
            part_count: if native { 1 } else { sources.len() as u32 },
            volume_count: if native { sources.len() as u32 } else { 0 },
            volume_base: base.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            count: items.len() as u32,
            level: job.settings.map_or(5, |o| o.level.number()),
            // The 7-Zip 0d property expects log2(bytes) in VT_UI4.
            dict: job
                .settings
                .and_then(|s| s.dictionary)
                .map_or(0, u64::ilog2),
            headers: job.settings.is_some_and(|s| s.encrypt_names) as u32,
        };
        let mut index = u32::MAX;
        // All buffers and the context outlive this blocking call. The DLL is unloaded after callbacks return.
        let code = unsafe { taba_seven(&r, &mut index) };
        c.check()?;
        let (kind, text) = match code {
            0 => return Ok(ctx.data.into_inner().unwrap()),
            1 => return Err(Error::cancelled()),
            2 => (Code::PasswordRequired, "需要密码，请输入后重试"),
            3 => (Code::WrongPassword, "密码错误或加密数据损坏，请核对后重试"),
            4 => (Code::Corrupt, "数据或校验码损坏，请检查源文件"),
            5 => (Code::Unsupported, "引擎不支持此压缩方法"),
            6 => return Err(missing()),
            7 => (
                Code::InvalidOption,
                "7-Zip 拒绝了参数组合，请检查格式、字典及密码",
            ),
            8 => (Code::Limit, "超出内存、条目数量或输出大小限制"),
            11 => (Code::UnsafePath, "文件名无法安全解析或含有重解析点"),
            12 => (Code::Changed, "来源文件在操作期间发生变化"),
            14 => (Code::Permission, "文件被占用或权限不足"),
            15 => (Code::Space, "目标空间不足"),
            16 => (Code::MissingVolume, "缺少必需分卷，请核对首卷和后续卷"),
            17 => (Code::Ambiguous, "引擎实际读取的卷数与候选组不符"),
            _ => (Code::Io, "后端读写失败，请检查路径、权限与磁盘空间"),
        };
        let msg = if index == u32::MAX {
            text.to_string()
        } else {
            format!("{text} (条目 #{})", index + 1)
        };
        let object = if job.mode == Mode::Create {
            job.items.get(index as usize).map(|v| v.disk.as_path())
        } else {
            job.parts.first().map(|p| p.as_path())
        };
        Err(Error::new(kind, msg).at(object.or(job.output).unwrap_or(&path)))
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
            if matches!(k, 8..=10) {
                let mut v = ctx.data.lock().unwrap();
                if k == 8 {
                    v.headers = true;
                } else if k == 9 {
                    v.warnings = n;
                } else {
                    v.metadata_lock = true
                }
            }
            ctx.c
                .update(|p| match k {
                    1 => p.total = (n > 0 && n != u64::MAX).then_some(n),
                    2 => p.done = n,
                    3 => {
                        let item = match ctx.mode {
                            Mode::Create => ctx.items.get(i as usize),
                            _ => ctx
                                .items
                                .binary_search_by_key(&i, |v| v.index)
                                .ok()
                                .map(|j| &ctx.items[j]),
                        };
                        p.item = item
                            .map(|it| it.path.clone())
                            .or_else(|| ctx.test_entries.get(i as usize).map(|e| e.path.clone()))
                            .unwrap_or_else(|| format!("#{}", i + 1));
                    }
                    4..=6 => p.bytes = p.bytes.saturating_add(n),
                    7 => p.items += 1,
                    _ => (),
                })
                .is_err() as i32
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
            index.entries.push(Entry {
                index: r.index,
                raw_path: name,
                path,
                kind,
                size: (r.size != u64::MAX).then_some(r.size),
                packed_size: (r.packed != u64::MAX).then_some(r.packed),
                modified: (r.mtime != 0).then_some(r.mtime),
                created: (r.ctime != 0).then_some(r.ctime),
                accessed: (r.atime != 0).then_some(r.atime),
                crc: (r.flags & 4 != 0).then(|| format!("{:08X}", r.crc)),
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
        let missing = || {
            Error::new(
                Code::MissingEngine,
                "未找到可用的 7-Zip 引擎，请恢复便携包内的 engine/7z.so",
            )
            .at(&path)
        };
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
            return Err(Error::new(
                Code::Changed,
                "分卷清单已变化，请重新打开压缩包",
            ));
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
                let file = if job.mode == Mode::Extract {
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
                dir: i.dir as u32,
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
            format: match job.format {
                Format::Zip => 1,
                Format::Seven => 7,
                Format::Rar => 3,
                Format::Rar5 => 0xcc,
                Format::Tar => 0xee,
                Format::Gzip => 0xef,
                Format::Bzip2 => 2,
                Format::Xz => 0x0c,
                Format::Zstd => 0x0e,
            },
            part_count: if native { 1 } else { sources.len() as u32 },
            volume_count: if native { sources.len() as u32 } else { 0 },
            volume_base: base.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            count: items.len() as u32,
            level: job.settings.map_or(5, |o| o.level.number()),
            dict: job
                .settings
                .and_then(|s| s.dictionary)
                .map_or(0, u64::ilog2),
            headers: job.settings.is_some_and(|s| s.encrypt_names) as u32,
        };
        let mut index = u32::MAX;
        let code = unsafe { taba_seven(&r, &mut index) };
        c.check()?;
        let (kind, text) = match code {
            0 => return Ok(ctx.data.into_inner().unwrap()),
            1 => return Err(Error::cancelled()),
            2 => (Code::PasswordRequired, "需要密码，请输入后重试"),
            3 => (Code::WrongPassword, "密码错误或加密数据损坏，请核对后重试"),
            4 => (Code::Corrupt, "数据或校验码损坏，请检查源文件"),
            5 => (Code::Unsupported, "引擎不支持此压缩方法"),
            6 => return Err(missing()),
            7 => (
                Code::InvalidOption,
                "7-Zip 拒绝了参数组合，请检查格式、字典及密码",
            ),
            8 => (Code::Limit, "超出内存、条目数量或输出大小限制"),
            11 => (Code::UnsafePath, "文件名无法安全解析或含有重解析点"),
            12 => (Code::Changed, "来源文件在操作期间发生变化"),
            14 => (Code::Permission, "文件被占用或权限不足"),
            15 => (Code::Space, "目标空间不足"),
            16 => (Code::MissingVolume, "缺少必需分卷，请核对首卷和后续卷"),
            17 => (Code::Ambiguous, "引擎实际读取的卷数与候选组不符"),
            _ => (Code::Io, "后端读写失败，请检查路径、权限与磁盘空间"),
        };
        let msg = if index == u32::MAX {
            text.to_string()
        } else {
            format!("{text} (条目 #{})", index + 1)
        };
        let object = if job.mode == Mode::Create {
            job.items.get(index as usize).map(|v| v.disk.as_path())
        } else {
            job.parts.first().map(|p| p.as_path())
        };
        Err(Error::new(kind, msg).at(object.or(job.output).unwrap_or(&path)))
    }
}
