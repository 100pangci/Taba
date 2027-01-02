//! Read-only catalogs and the current visible selection. Index 0 is always "..".
use crate::*;
mod completion;
mod query;
pub use completion::{
    ADDRESS_COMPLETION_LIMIT, TREE_CHILDREN_LIMIT, complete_address, complete_directories,
    tree_children,
};
pub use query::NameFilter;
use query::{QueryMatcher, prefix_upper_bound, range_min, sort_index};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    hash::{BuildHasher, RandomState},
    path::{Path, PathBuf},
    sync::Arc,
};
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Place {
    pub source: PathBuf,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chain: Vec<String>,
    pub base: String,
}
impl Place {
    pub fn disk(path: impl Into<PathBuf>) -> Self {
        Self {
            source: path.into(),
            chain: Vec::new(),
            base: String::new(),
        }
    }
    pub fn address(&self, archive: bool) -> String {
        let mut s = self.source.display().to_string();
        if archive {
            for part in &self.chain {
                s.push_str(" » \\");
                s.push_str(&part.replace('/', "\\"));
            }
            s.push_str(" » \\");
            s.push_str(&self.base.replace('/', "\\"));
        }
        s
    }
    pub fn parse(s: &str, dir: &Path) -> Result<Self> {
        let s = s.trim_matches('"');
        if s.is_empty() {
            return Err(Error::option("nav.location"));
        }
        // The visible separator is followed by a slash. A plain » inside a
        // valid disk name is not an instruction to change archive roots.
        let separators = s.replace(" » /", " » \\");
        let mut components = separators.split(" » \\");
        let path = components.next().unwrap_or_default();
        if path.is_empty() {
            return Err(Error::option("nav.location"));
        }
        let mut parts = components.take(MAX_LAYERS + 1).collect::<Vec<_>>();
        if parts.len() > MAX_LAYERS {
            return Err(Error::msg(Code::Limit, "nested.depth"));
        }
        let internal = parts.pop().unwrap_or_default().trim_matches(['\\', '/']);
        let chain = parts
            .into_iter()
            .map(relative)
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            source: normal(&dir.join(path))?,
            chain,
            base: if internal.is_empty() {
                String::new()
            } else {
                relative(internal)?
            },
        })
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Column {
    #[default]
    Name,
    Size,
    Type,
    Modified,
    Packed,
    Crc,
}
pub const COLUMNS: [Column; 6] = [
    Column::Name,
    Column::Size,
    Column::Type,
    Column::Modified,
    Column::Packed,
    Column::Crc,
];
impl Column {
    pub fn name(self) -> &'static str {
        crate::Language::Chinese.text(self.label_id())
    }
    pub fn label_id(self) -> &'static str {
        match self {
            Self::Name => "column.name",
            Self::Size => "column.size",
            Self::Type => "column.type",
            Self::Modified => "column.modified",
            Self::Packed => "column.packed",
            Self::Crc => "CRC",
        }
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sort {
    pub column: Column,
    pub reverse: bool,
}
#[derive(Clone, Debug)]
pub struct Row {
    pub id: String,
    pub dir: bool,
    pub size: Option<u64>,
    pub modified: Option<u64>,
    pub packed: Option<u64>,
    pub crc: Option<u32>,
    pub archive: Option<Format>,
    pub encrypted: bool,
    pub link: bool,
    pub staging: bool,
    lower: Option<Box<str>>,
    name_start: usize,
}
impl Row {
    fn new(id: String, dir: bool) -> Self {
        let archive = if dir {
            None
        } else {
            Format::for_path(Path::new(&id))
        };
        let name = leaf(&id);
        let lower = name.to_lowercase();
        Self {
            name_start: id.len() - name.len(),
            lower: (lower != name).then(|| lower.into_boxed_str()),
            id,
            dir,
            archive,
            size: None,
            modified: None,
            packed: None,
            crc: None,
            encrypted: false,
            link: false,
            staging: false,
        }
    }
    pub fn name(&self) -> &str {
        &self.id[self.name_start..]
    }
    fn lower(&self) -> &str {
        self.lower.as_deref().unwrap_or_else(|| self.name())
    }
    pub fn archive_candidate(&self) -> bool {
        !self.dir
            && !self.link
            && (self.archive.is_some() || Format::executable_hint(Path::new(&self.id)))
    }
    pub fn kind(&self) -> String {
        self.kind_in(Language::Chinese)
    }
    pub fn kind_in(&self, lang: Language) -> String {
        if self.staging {
            lang.text("nav.staging").into()
        } else if self.link {
            lang.text("kind.link").into()
        } else if self.dir {
            lang.text("kind.folder").into()
        } else if let Some(f) = self.archive {
            lang.format("kind.package", &[("ext", f.name())])
        } else if let Some((_, ext)) = self.name().rsplit_once('.') {
            lang.format("kind.extension", &[("ext", &ext.to_uppercase())])
        } else {
            lang.text("menu.file").into()
        }
    }
    pub fn value(&self, col: Column) -> String {
        match col {
            Column::Name => self.name().to_string(),
            Column::Type => self.kind(),
            Column::Modified => self.modified.map(timestamp).unwrap_or("–".into()),
            Column::Size => self.size.map(size).unwrap_or("–".into()),
            Column::Packed => self.packed.map(size).unwrap_or("–".into()),
            Column::Crc => self.crc.map_or_else(|| "–".into(), |n| format!("{n:08X}")),
        }
    }
}
// Only disk catalogs have these. Reuse the directory enumeration's metadata,
// so opening a menu needn't touch each marked file or allocate any paths.
#[derive(PartialEq, Eq)]
struct DiskIdentity {
    readonly: bool,
    created: Option<std::time::SystemTime>,
    #[cfg(target_os = "linux")]
    unix: (u64, u64, i64, i64),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DiskRoot(u128);
impl DiskRoot {
    #[cfg(unix)]
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self((u128::from(metadata.dev()) << 64) | u128::from(metadata.ino()))
    }

    // A remote metadata request can outlive the tab that submitted it.
    // Observe cancellation before issuing another request on the same mount.
    fn probe(path: &Path, c: &Control) -> Result<Option<Self>> {
        let metadata = fs::metadata(path);
        c.check()?;
        let metadata = metadata.map_err(|e| Error::io(e, path))?;
        if !metadata.is_dir() {
            return Ok(None);
        }
        #[cfg(unix)]
        return Ok(Some(Self::from_metadata(&metadata)));
        #[cfg(not(unix))]
        Self::read(path).map(Some)
    }

    fn read(path: &Path) -> Result<Self> {
        // This is the read-only navigation target. Opening a symlink for
        // browsing does not let it bypass the writer's no-follow guards.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
            };
            let dir = fs::File::options()
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)
                .map_err(|e| Error::io(e, path))?;
            if !dir.metadata().map_err(|e| Error::io(e, path))?.is_dir() {
                return Err(Error::msg(Code::NotFound, "paths.folder").at(path));
            }
            crate::paths::file_identity(&dir, path).map(Self)
        }
        #[cfg(not(windows))]
        {
            let metadata = fs::metadata(path).map_err(|e| Error::io(e, path))?;
            if !metadata.is_dir() {
                return Err(Error::msg(Code::NotFound, "paths.folder").at(path));
            }
            #[cfg(unix)]
            {
                Ok(Self::from_metadata(&metadata))
            }
            #[cfg(not(unix))]
            Err(Error::msg(Code::Unsupported, "paths.platform").at(path))
        }
    }
}
impl From<&fs::Metadata> for DiskIdentity {
    fn from(m: &fs::Metadata) -> Self {
        Self {
            readonly: m.permissions().readonly(),
            created: m.created().ok(),
            #[cfg(target_os = "linux")]
            unix: {
                use std::os::unix::fs::MetadataExt;
                (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
            },
        }
    }
}
#[derive(Default)]
pub struct Catalog {
    pub source: PathBuf,
    pub archive: Option<Arc<Archive>>,
    pub rows: Vec<Row>,
    pub unsafe_reason: Option<Error>,
    /// Recovered staging trees are inspected internally. Never hand their
    /// recovery instructions or unidentified payloads to the desktop on Enter.
    pub private_stage: bool,
    pub staging_notice: Option<Error>,
    children: HashMap<String, Vec<usize>>,
    disk_identities: Vec<Option<DiskIdentity>>,
    disk_root: Option<DiskRoot>,
    pub delete_block: Option<&'static str>,
    pub update_block: Option<&'static str>,
}
impl Catalog {
    pub fn read(path: &Path, password: Option<&str>, c: &Control) -> Result<Arc<Self>> {
        c.check()?;
        // Linux 目录枚举只使用系统原始路径；不经有损字符串重建路径。
        // 写入、归档条目及协议仍分别执行原有的路径检查。
        #[cfg(target_os = "linux")]
        let path = if path.to_str().is_none() {
            std::path::absolute(path).map_err(|e| Error::io(e, path))?
        } else {
            normal(path)?
        };
        #[cfg(not(target_os = "linux"))]
        let path = normal(path)?;
        let mut cat = Self {
            source: path.clone(),
            ..Self::default()
        };
        if let Some(root) = DiskRoot::probe(&path, c)? {
            cat.disk_root = Some(root);
            c.begin("stage.dir", None)?;
            if Stage::marked(&path) {
                cat.private_stage = true;
                cat.staging_notice = Some(Error::msg(Code::Changed, "nav.notice"));
            }
            c.check()?;
            for f in fs::read_dir(&path).map_err(|e| Error::io(e, &path))? {
                c.check()?;
                let f = f?;
                let id = match f.file_name().into_string() {
                    Ok(name) => name,
                    Err(name) => {
                        // 不把替换字符作为文件标识；显示原始字节，并保留其他可用项。
                        let description = name
                            .as_encoded_bytes()
                            .iter()
                            .take(64)
                            .map(|b| format!("{b:02x}"))
                            .collect::<String>();
                        cat.staging_notice = Some(Error::localized(
                            Code::UnsafePath,
                            "error.invalid_name",
                            [("name", description)],
                        ));
                        continue;
                    }
                };
                let m = f.metadata().ok();
                // On Windows, directory enumeration can retain an older
                // last-write time after creating a subdirectory. Compare like
                // with like at activation. Read only directory attributes here,
                // on the listing worker, never while opening or painting menus.
                #[cfg(windows)]
                let m = if m.as_ref().is_some_and(fs::Metadata::is_dir) {
                    fs::symlink_metadata(f.path()).ok()
                } else {
                    m
                };
                cat.disk_identities.push(m.as_ref().map(DiskIdentity::from));
                let mut r = Row::new(id, m.as_ref().is_some_and(|m| m.is_dir()));
                if let Some(m) = m {
                    r.modified = modified(&m);
                    r.size = (!r.dir).then_some(m.len());
                    r.link = reparse(&m);
                    if r.dir && !r.link && Stage::marked(&f.path()) {
                        r.staging = true;
                        cat.staging_notice.get_or_insert_with(|| {
                            Error::localized(
                                Code::Changed,
                                "error.pending",
                                [("path", r.id.clone())],
                            )
                        });
                    }
                }
                cat.rows.push(r);
            }
            c.check()?;
            cat.check_disk_root()?;
        } else {
            #[cfg(target_os = "linux")]
            if path.to_str().is_none() {
                return Err(Error::msg(Code::UnsafePath, "paths.unicode").at(&path));
            }
            return Self::from_archive(Arc::new(list(&path, password, c)?), c);
        }
        cat.finish(c)
    }
    pub fn navigate(
        place: &Place,
        cached: Option<Arc<Self>>,
        password: Option<&str>,
        c: &Control,
    ) -> Result<Arc<Self>> {
        c.check()?;
        if place.chain.len() >= MAX_LAYERS {
            return Err(Error::msg(Code::Limit, "nested.depth"));
        }
        if let Some(cat) = cached.filter(|cat| cat.source == place.source) {
            if let Some(current) = &cat.archive {
                current.check_source_with(c)?;
                let mut common = current.clone();
                while common.chain.len() > place.chain.len()
                    || !common
                        .chain
                        .iter()
                        .zip(&place.chain)
                        .all(|(m, name)| &m.path == name)
                {
                    common = common
                        .parent
                        .clone()
                        .ok_or_else(|| Error::option("nav.location"))?;
                }
                for name in &place.chain[common.chain.len()..] {
                    common = Arc::new(common.enter(name, password, c)?);
                }
                if Arc::ptr_eq(&common, current) {
                    return Ok(cat);
                }
                return Self::from_archive(common, c);
            } else if place.chain.is_empty() {
                cat.check_disk_root()?;
                c.check()?;
                return Ok(cat);
            }
        }
        if place.chain.is_empty() {
            return Self::read(&place.source, password, c);
        }
        Self::from_archive(
            Arc::new(list_chain(&place.source, &place.chain, password, c)?),
            c,
        )
    }
    /// Navigate while replaying identity-bound ZIP decoding choices on the
    /// worker. A changed package skips choices whose recorded stamps no
    /// longer match, so old names never authorize a replacement package.
    pub fn navigate_encoded(
        place: &Place,
        cached: Option<Arc<Self>>,
        password: Option<&str>,
        plan: &EncodingPlan,
        c: &Control,
    ) -> Result<Arc<Self>> {
        c.check()?;
        if place.chain.len() >= MAX_LAYERS {
            return Err(Error::msg(Code::Limit, "nested.depth"));
        }
        for part in &place.chain {
            if relative(part).ok().as_deref() != Some(part.as_str()) {
                return Err(Error::msg(Code::UnsafePath, "paths.unsafe").at(part));
            }
        }
        if !place.base.is_empty()
            && relative(&place.base).ok().as_deref() != Some(place.base.as_str())
        {
            return Err(Error::msg(Code::UnsafePath, "paths.unsafe").at(&place.base));
        }
        if plan.layers.is_empty() {
            return Self::navigate(place, cached, password, c);
        }
        if let Some(cat) = cached.as_ref().filter(|cat| cat.source == place.source) {
            if cat.archive.is_some() && cached_plan_applied(cat, plan) {
                return Self::navigate(place, Some(cat.clone()), password, c);
            }
            if cat.archive.is_none() && place.chain.is_empty() {
                cat.check_disk_root()?;
                c.check()?;
                return Ok(cat.clone());
            }
        }
        let source = normal(&place.source)?;
        let directory = source.is_dir();
        c.check()?;
        if directory {
            return if place.chain.is_empty() {
                Self::read(&source, password, c)
            } else {
                Err(Error::option("nav.location"))
            };
        }
        let mut archive = Arc::new(crate::list(&source, password, c)?);
        archive = apply_encoding_plan(archive, plan, &[], c)?;
        for (index, part) in place.chain.iter().enumerate() {
            let part = relative(part)?;
            archive = Arc::new(archive.enter(&part, password, c)?);
            archive = apply_encoding_plan(archive, plan, &place.chain[..=index], c)?;
        }
        Self::from_archive(archive, c)
    }
    pub fn from_archive(a: Arc<Archive>, c: &Control) -> Result<Arc<Self>> {
        let mut cat = Self {
            source: a.path.clone(),
            ..Self::default()
        };
        if let Err(e) = check_index(&a, Some(c)) {
            if matches!(e.code, Code::Limit | Code::Cancelled) {
                return Err(e);
            }
            cat.unsafe_reason = Some(e);
        }
        let mut budget = IndexBudget::default();
        cat.rows.reserve(a.entries.len());
        // A successful check_index rules out duplicate files and files
        // used as parents. Only directories can then have implicit rows.
        // Unsafe archives still need the original last-entry-wins behavior.
        let mut known = HashMap::<&str, usize>::new();
        for (n, e) in a.entries.iter().enumerate() {
            if n % 512 == 0 {
                c.check()?
            }
            IndexBudget::path_depth(&e.path)?;
            let mut dir = parent_entry(&e.path);
            while !dir.is_empty() && !known.contains_key(dir) {
                budget.charge(dir.len())?;
                known.insert(dir, cat.rows.len());
                cat.rows.push(Row::new(dir.into(), true));
                dir = parent_entry(dir);
            }
            let mut r = Row::new(e.path.clone(), e.dir());
            r.size = if r.dir { None } else { e.size };
            r.packed = e.packed_size;
            r.modified = e.modified;
            r.crc = e.crc;
            r.encrypted = e.encrypted;
            r.link = e.link;
            if !r.dir && cat.unsafe_reason.is_none() {
                budget.charge(e.path.len())?;
                cat.rows.push(r);
            } else if let Some(id) = known.get(e.path.as_str()) {
                cat.rows[*id] = r
            } else {
                budget.charge(e.path.len())?;
                known.insert(&e.path, cat.rows.len());
                cat.rows.push(r)
            }
        }
        drop(known);
        cat.delete_block = a.delete_block();
        cat.update_block = a.update_block();
        if cat.unsafe_reason.is_none()
            && (cat.update_block.is_none() || cat.delete_block.is_none())
            && let Some(reason) = a.catalog_restriction(c)?
        {
            cat.update_block.get_or_insert(reason);
            cat.delete_block.get_or_insert(reason);
        }
        cat.archive = Some(a);
        cat.finish(c)
    }
    fn finish(mut self, c: &Control) -> Result<Arc<Self>> {
        let cat = &mut self;
        for (idx, r) in cat.rows.iter().enumerate() {
            if idx.is_multiple_of(512) {
                c.check()?;
            }
            cat.children
                .entry(parent_entry(&r.id).into())
                .or_default()
                .push(idx);
            if r.dir {
                cat.children.entry(r.id.clone()).or_default();
            }
        }
        cat.children.entry(String::new()).or_default();
        Ok(Arc::new(self))
    }
    /// Only refresh and history may fall back. A freshly typed path must
    /// still report a missing component instead of silently changing scope.
    pub fn restore_location(&self, loc: &mut Location) {
        if self.archive.is_none() {
            return;
        }
        let original = &loc.place.base;
        let mut nearest = original.as_str();
        while !nearest.is_empty() && !self.children.contains_key(nearest) {
            nearest = parent_entry(nearest);
        }
        if nearest != original {
            loc.place.base = nearest.to_owned();
            loc.filter = None;
        }
    }
    fn check_disk_root(&self) -> Result<()> {
        if self.disk_root != Some(DiskRoot::read(&self.source)?) {
            return Err(Error::msg(Code::Changed, "paths.identity").at(&self.source));
        }
        Ok(())
    }
    pub fn disk_dir(&self) -> &Path {
        if self.archive.is_some() {
            self.source.parent().unwrap_or(&self.source)
        } else {
            &self.source
        }
    }
}
fn validate_place(place: &Place) -> Result<()> {
    if place.source.as_os_str().is_empty() {
        return Err(Error::option("nav.location"));
    }
    if place.chain.len() >= MAX_LAYERS {
        return Err(Error::msg(Code::Limit, "nested.depth"));
    }
    for part in &place.chain {
        if relative(part).ok().as_deref() != Some(part.as_str()) {
            return Err(Error::msg(Code::UnsafePath, "paths.unsafe").at(part));
        }
    }
    if !place.base.is_empty() && relative(&place.base).ok().as_deref() != Some(place.base.as_str())
    {
        return Err(Error::msg(Code::UnsafePath, "paths.unsafe").at(&place.base));
    }
    Ok(())
}

fn canonical_encoding(value: &str) -> Option<&'static str> {
    match value {
        "utf-8" => Some("utf-8"),
        "gbk" | "cp936" => Some("gbk"),
        "gb18030" => Some("gb18030"),
        "cp932" => Some("cp932"),
        "cp437" => Some("cp437"),
        _ => None,
    }
}

fn cached_plan_applied(catalog: &Catalog, plan: &EncodingPlan) -> bool {
    let Some(mut archive) = catalog.archive.clone() else {
        return false;
    };
    let stamps = archive.stamps.clone();
    let mut layers = HashMap::new();
    loop {
        let chain = archive
            .chain
            .iter()
            .map(|member| member.path.clone())
            .collect::<Vec<_>>();
        layers.insert(chain, archive.zip_encoding());
        let Some(parent) = archive.parent.clone() else {
            break;
        };
        archive = parent;
    }
    plan.layers.iter().all(|(chain, encoding, expected)| {
        (expected.is_empty() || expected == &stamps)
            && layers.get(chain).copied() == Some(encoding.as_str())
    })
}

fn apply_encoding_plan(
    archive: Arc<Archive>,
    plan: &EncodingPlan,
    chain: &[String],
    c: &Control,
) -> Result<Arc<Archive>> {
    let Some((_, encoding, expected)) = plan
        .layers
        .iter()
        .find(|(layer, _, _)| layer.as_slice() == chain)
    else {
        return Ok(archive);
    };
    if !expected.is_empty() && expected != &archive.stamps {
        return Ok(archive);
    }
    if encoding == "auto" || archive.zip_encoding() == encoding {
        return Ok(archive);
    }
    if archive.format != Format::Zip && expected.is_empty() {
        return Ok(archive);
    }
    archive.zip_names(encoding, c)
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Filter {
    pub query: String,
    pub recursive: bool,
}
#[derive(Default, Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Location {
    pub place: Place,
    pub filter: Option<Filter>,
}
impl From<Place> for Location {
    fn from(place: Place) -> Self {
        Self {
            place,
            filter: None,
        }
    }
}
/// A cheap immutable reference to the listing and the exact set of rows
/// selected at dispatch. No filesystem operation or per-row copy on capture.
#[derive(Clone)]
pub struct SourceSnapshot {
    catalog: Arc<Catalog>,
    selection: SourceRows,
}

#[derive(Clone)]
enum SourceRows {
    Archive,
    Row(usize),
    Marked(Arc<Vec<usize>>, Arc<HashSet<String>>),
}

impl SourceSnapshot {
    pub fn verify(&self, control: &Control) -> Result<()> {
        self.visit(control, |_, _| {})
    }

    pub fn paths(&self, control: &Control) -> Result<(Vec<PathBuf>, bool)> {
        let mut paths = vec![];
        let mut directories = false;
        self.visit(control, |path, dir| {
            directories |= dir;
            paths.push(path);
        })?;
        Ok((paths, directories))
    }

    fn visit(&self, c: &Control, mut found: impl FnMut(PathBuf, bool)) -> Result<()> {
        let cat = &self.catalog;
        c.check()?;
        if let Some(a) = &cat.archive {
            return a.check_source_with(c);
        }
        cat.check_disk_root()?;
        let total = match &self.selection {
            SourceRows::Marked(_, set) => set.len(),
            SourceRows::Row(_) => 1,
            SourceRows::Archive => return Err(Error::option("error.source")),
        };
        c.begin("source.stage", Some(total as u64))?;
        let mut done = 0;
        let mut check = |index: usize| -> Result<()> {
            c.check()?;
            let row = &cat.rows[index];
            let path = cat.source.join(&row.id);
            let changed = || Error::msg(Code::Changed, "error.menu_source").at(&path);
            let now = fs::symlink_metadata(&path).map_err(|_| changed())?;
            if reparse(&now)
                || !(now.is_dir() && row.dir || now.is_file() && row.size == Some(now.len()))
                || modified(&now) != row.modified
                || cat.disk_identities.get(index).and_then(Option::as_ref)
                    != Some(&DiskIdentity::from(&now))
            {
                return Err(changed());
            }
            found(path, row.dir);
            done += 1;
            if done % 128 == 0 || done == total {
                c.update(|p| p.done = done as u64)?;
            }
            Ok(())
        };
        match &self.selection {
            SourceRows::Row(index) => check(*index)?,
            SourceRows::Marked(order, set) => {
                for (i, &index) in order.iter().enumerate() {
                    if i % 256 == 0 {
                        c.check()?;
                    }
                    if set.contains(&cat.rows[index].id) {
                        check(index)?;
                    }
                }
            }
            SourceRows::Archive => unreachable!(),
        }
        if done != total {
            return Err(Error::msg(Code::Changed, "error.menu_source"));
        }
        c.check()?;
        cat.check_disk_root()
    }
}

#[derive(Clone, Default)]
pub struct View {
    pub location: Location,
    pub catalog: Arc<Catalog>,
    pub order: Arc<Vec<usize>>,
    pub sort: Sort,
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    pub unknown_sizes: bool,
    positions: Arc<hashbrown::HashTable<u32>>,
    hashes: RandomState,
    prefix_order: Arc<Vec<u32>>,
    prefix_rmq: Arc<Vec<u32>>,
}
impl View {
    pub fn read(cat: Arc<Catalog>, loc: Location, sort: Sort, c: &Control) -> Result<Self> {
        Self::read_reusing(cat, loc, sort, c, None)
    }
    pub fn read_reusing(
        cat: Arc<Catalog>,
        mut loc: Location,
        sort: Sort,
        c: &Control,
        previous: Option<&Self>,
    ) -> Result<Self> {
        c.check()?;
        loc.place.source = cat.source.clone();
        loc.place.chain = cat
            .archive
            .as_ref()
            .map(|a| a.chain.iter().map(|m| m.path.clone()).collect())
            .unwrap_or_default();
        let dir = &loc.place.base;
        let children = cat
            .children
            .get(dir)
            .ok_or_else(|| Error::msg(Code::MissingEntry, "nav.absent").at(dir))?;
        // The full path breaks every tie within a group. Changing direction
        // reverses those ties too, but directories must stay above files.
        let reverse = previous.filter(|v| {
            Arc::ptr_eq(&cat, &v.catalog)
                && v.location == loc
                && v.sort.column == sort.column
                && v.sort.reverse != sort.reverse
        });
        let matcher = loc
            .filter
            .as_ref()
            .map(|filter| QueryMatcher::new(&filter.query))
            .transpose()?;
        let mut order = Vec::new();
        if let Some(v) = reverse {
            order.reserve(v.order.len());
            let (dirs, files) = v.order.split_at(v.dirs);
            for group in [dirs, files] {
                for chunk in group.rchunks(4096) {
                    c.check()?;
                    order.extend(chunk.iter().rev().copied());
                }
            }
        } else if let Some(f) = &loc.filter {
            let matcher = matcher.as_ref().expect("filter matcher");
            let count = if f.recursive {
                cat.rows.len()
            } else {
                children.len()
            };
            c.begin("form.find", Some(count as u64))?;
            let candidates = (0..count).map(|i| if f.recursive { i } else { children[i] });
            for (offset, i) in candidates.enumerate() {
                if offset % 256 == 0 {
                    c.update(|p| p.done = offset as u64)?
                }
                let r = &cat.rows[i];
                if (!f.recursive || is_below(&r.id, dir)) && matcher.matches(r) {
                    order.push(i)
                }
            }
        } else {
            order.clone_from(children);
        }
        c.begin("stage.sort", None)?;
        if reverse.is_none() {
            sort_index(&mut order, c, |&i, &j| {
                let a = &cat.rows[i];
                let b = &cat.rows[j];
                b.dir.cmp(&a.dir).then_with(|| {
                    let v = match sort.column {
                        Column::Name => natord::compare(a.lower(), b.lower()),
                        Column::Type => a
                            .lower()
                            .rsplit('.')
                            .next()
                            .cmp(&b.lower().rsplit('.').next()),
                        Column::Size => a.size.cmp(&b.size),
                        Column::Packed => a.packed.cmp(&b.packed),
                        Column::Modified => a.modified.cmp(&b.modified),
                        Column::Crc => a.crc.cmp(&b.crc),
                    }
                    .then_with(|| a.id.cmp(&b.id));
                    if sort.reverse { v.reverse() } else { v }
                })
            })?;
        }
        c.check()?;
        let mut dirs = 0;
        let mut bytes = 0u64;
        let mut unknown_sizes = false;
        let len = u32::try_from(order.len()).map_err(|_| Error::msg(Code::Limit, "model.limit"))?;
        let hashes = RandomState::new();
        let mut positions = hashbrown::HashTable::with_capacity(order.len());
        let hash_at = |&pos: &u32| hashes.hash_one(&cat.rows[order[pos as usize - 1]].id);
        for (position, &i) in order.iter().enumerate() {
            if position % 512 == 0 {
                c.check()?;
            }
            let r = &cat.rows[i];
            if r.dir {
                dirs += 1
            } else {
                if let Some(v) = r.size.and_then(|v| bytes.checked_add(v)) {
                    bytes = v;
                } else {
                    unknown_sizes = true;
                }
            }
            // Both disk names and the deduplicated catalog paths are unique.
            positions.insert_unique(hashes.hash_one(&r.id), (position + 1) as u32, hash_at);
        }
        let mut prefix_order = Vec::with_capacity(order.len());
        if let Some(v) = reverse {
            // Lexical order stays fixed. Only the one-based display positions change.
            for chunk in v.prefix_order.chunks(4096) {
                c.check()?;
                prefix_order.extend(chunk.iter().map(|&p| {
                    let dirs = dirs as u32;
                    if p <= dirs {
                        dirs - p + 1
                    } else {
                        len - p + dirs + 1
                    }
                }));
            }
        } else {
            prefix_order.extend(1..=len);
            sort_index(&mut prefix_order, c, |&left, &right| {
                let left_row = &cat.rows[order[left as usize - 1]];
                let right_row = &cat.rows[order[right as usize - 1]];
                left_row
                    .lower()
                    .cmp(right_row.lower())
                    .then_with(|| left_row.id.cmp(&right_row.id))
                    .then_with(|| left.cmp(&right))
            })?;
        }
        let mut prefix_rmq = vec![u32::MAX; prefix_order.len() * 2];
        let leaf_start = prefix_order.len();
        prefix_rmq[leaf_start..].copy_from_slice(&prefix_order);
        for index in (1..leaf_start).rev() {
            if index.is_multiple_of(8192) {
                c.check()?;
            }
            prefix_rmq[index] = prefix_rmq[index * 2].min(prefix_rmq[index * 2 + 1]);
        }
        Ok(Self {
            location: loc,
            catalog: cat,
            sort,
            files: order.len() - dirs,
            order: Arc::new(order),
            dirs,
            bytes,
            unknown_sizes,
            positions: Arc::new(positions),
            hashes,
            prefix_order: Arc::new(prefix_order),
            prefix_rmq: Arc::new(prefix_rmq),
        })
    }
    pub fn at(&self, pos: usize) -> Option<&Row> {
        self.order
            .get(pos.checked_sub(1)?)
            .map(|&i| &self.catalog.rows[i])
    }
    /// Capture a neighbor in this exact filter and sort order without
    /// moving the browser cursor or changing its marked set.
    pub fn snapshot_at(&self, pos: usize) -> Option<SourceSnapshot> {
        let index = *self.order.get(pos.checked_sub(1)?)?;
        Some(SourceSnapshot {
            catalog: self.catalog.clone(),
            selection: if self.catalog.archive.is_some() {
                SourceRows::Archive
            } else {
                SourceRows::Row(index)
            },
        })
    }
    pub fn pos(&self, id: &str) -> Option<usize> {
        self.positions
            .find(self.hashes.hash_one(id), |&p| {
                self.catalog.rows[self.order[p as usize - 1]].id == id
            })
            .map(|&p| p as usize)
    }
    pub fn locate_prefix(&self, query: &str) -> Option<usize> {
        if query.is_empty() {
            return None;
        }
        let needle = query.to_lowercase();
        let lower_at = |position: u32| {
            let row = &self.catalog.rows[self.order[position as usize - 1]];
            row.lower() < needle.as_str()
        };
        let start = self
            .prefix_order
            .partition_point(|&position| lower_at(position));
        let upper = prefix_upper_bound(&needle);
        let end = upper.as_ref().map_or(self.prefix_order.len(), |upper| {
            self.prefix_order.partition_point(|&position| {
                let row = &self.catalog.rows[self.order[position as usize - 1]];
                row.lower() < upper.as_str()
            })
        });
        range_min(&self.prefix_rmq, start, end).map(|position| position as usize)
    }
    pub fn partial(&self, id: &str) -> String {
        let base = &self.location.place.base;
        if base.is_empty() {
            id.into()
        } else {
            id.strip_prefix(base)
                .unwrap_or(id)
                .trim_start_matches('/')
                .into()
        }
    }
}
#[derive(Default, Clone)]
pub struct Position {
    pub cursor: usize,
    pub marked: Arc<HashSet<String>>,
    pub anchor: Option<String>,
    pub top: usize,
    current: Option<String>,
    marked_bytes: Option<u64>,
    batch_eligible: bool,
    anchor_pinned: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct ArchiveKey {
    source: PathBuf,
    chain: Vec<String>,
}
#[derive(Clone, Debug)]
struct EncodingMemory {
    encoding: String,
    stamps: Vec<Stamp>,
}
#[derive(Clone, Debug, Default)]
pub struct EncodingPlan {
    layers: Vec<(Vec<String>, String, Vec<Stamp>)>,
}
#[derive(Clone, Default)]
pub struct Browser {
    pub view: View,
    pub pos: Position,
    memory: HashMap<Location, Position>,
    sorts: HashMap<(PathBuf, Vec<String>), Sort>,
    pub back: Vec<Location>,
    recent: Vec<(Place, bool)>,
    pub forward: Vec<Location>,
    pub generation: u64,
    pub selection_revision: u64,
    encodings: BTreeMap<ArchiveKey, EncodingMemory>,
    archive_stamps: HashMap<PathBuf, Vec<Stamp>>,
    disk_roots: HashMap<PathBuf, DiskRoot>,
}
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum Travel {
    Visit,
    Back,
    Forward,
    Refresh,
}
impl Browser {
    pub fn locate_prefix(&self, query: &str) -> Option<usize> {
        self.view.locate_prefix(query)
    }
    pub fn snapshot(&self, cursor_only: bool) -> Option<SourceSnapshot> {
        let selection = if self.archive().is_some() {
            SourceRows::Archive
        } else if cursor_only || self.pos.marked.len() <= 1 {
            let pos = if !cursor_only && let Some(id) = self.pos.marked.iter().next() {
                self.view.pos(id)?
            } else {
                self.pos.cursor
            };
            SourceRows::Row(*self.view.order.get(pos.checked_sub(1)?)?)
        } else {
            SourceRows::Marked(self.view.order.clone(), self.pos.marked.clone())
        };
        Some(SourceSnapshot {
            catalog: self.view.catalog.clone(),
            selection,
        })
    }
    pub fn place(&self) -> &Place {
        &self.view.location.place
    }
    pub fn archive(&self) -> Option<&Arc<Archive>> {
        self.view.catalog.archive.as_ref()
    }
    pub fn address(&self) -> String {
        self.place().address(self.archive().is_some())
    }
    /// Last 32 distinct addresses in this session. Exclude search queries and
    /// the current address. Moving back does not discard later suggestions.
    /// Only physical directories can be used as extraction destinations.
    pub fn directory_history(&self) -> impl Iterator<Item = &Path> {
        self.recent
            .iter()
            .filter(|(place, archive)| !*archive && !place.source.as_os_str().is_empty())
            .map(|(place, _)| place.source.as_path())
    }
    pub fn address_history(&self) -> Vec<String> {
        self.recent
            .iter()
            .filter(|(p, _)| p != self.place())
            .map(|(p, is_archive)| p.address(*is_archive))
            .collect()
    }
    pub fn has_history(&self) -> bool {
        self.recent.iter().any(|(p, _)| p != self.place())
    }
    pub fn row(&self) -> Option<&Row> {
        self.view.at(self.pos.cursor)
    }
    /// A disk-level archive command must never act on a different package just
    /// because the cursor moved away from an explicit mark.
    pub fn package_row(&self) -> Option<&Row> {
        let row = match self.pos.marked.len() {
            0 => self.row()?,
            1 => self
                .view
                .at(self.view.pos(self.pos.marked.iter().next()?)?)?,
            _ => return None,
        };
        row.archive_candidate().then_some(row)
    }
    pub fn count(&self) -> usize {
        self.view.order.len()
    }
    pub fn can_up(&self) -> bool {
        self.view.location.filter.is_some()
            || self.archive().is_some()
            || self.place().source.parent().is_some()
    }
    pub fn up(&self) -> Option<(Location, Option<String>)> {
        if self.view.location.filter.is_some() {
            return Some((self.place().clone().into(), None));
        }
        let mut destination = self.place().clone();
        if !destination.base.is_empty() {
            let base = std::mem::take(&mut destination.base);
            destination.base = parent_entry(&base).into();
            Some((destination.into(), Some(base)))
        } else if let Some(inner) = destination.chain.pop() {
            destination.base = parent_entry(&inner).into();
            Some((destination.into(), Some(inner)))
        } else {
            let source = &destination.source;
            Some((
                Place::disk(source.parent()?).into(),
                source
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_owned),
            ))
        }
    }
    pub fn sort_for(&self, place: &Place, fallback: Sort) -> Sort {
        if place.source == self.place().source && place.chain == self.place().chain {
            return fallback;
        }
        self.sorts
            .get(&(place.source.clone(), place.chain.clone()))
            .copied()
            .unwrap_or(fallback)
    }
    /// Remember the root-to-current ZIP decoder chain returned by
    /// `Archive::encoding_chain`. `auto` entries remove an override.
    pub fn remember_encodings(&mut self, place: &Place, encodings: Vec<String>) {
        if place.source.as_os_str().is_empty()
            || place.chain.len() >= MAX_LAYERS
            || place
                .chain
                .iter()
                .any(|part| relative(part).ok().as_deref() != Some(part.as_str()))
            || encodings.len() > place.chain.len() + 1
            || encodings
                .iter()
                .any(|value| value != "auto" && canonical_encoding(value).is_none())
        {
            return;
        }
        let known_stamps = self.archive_stamps.get(&place.source).cloned();
        let count = if encodings.is_empty() {
            place.chain.len() + 1
        } else {
            encodings.len()
        };
        for layer in 0..count {
            let key = ArchiveKey {
                source: place.source.clone(),
                chain: place.chain[..layer].to_vec(),
            };
            let choice = encodings.get(layer).map_or("auto", String::as_str);
            if choice == "auto" {
                self.encodings.remove(&key);
                continue;
            }
            let Some(encoding) = canonical_encoding(choice) else {
                continue;
            };
            let stamps = known_stamps.clone().unwrap_or_else(|| {
                self.encodings
                    .get(&key)
                    .map(|memory| memory.stamps.clone())
                    .unwrap_or_default()
            });
            self.encodings.insert(
                key,
                EncodingMemory {
                    encoding: encoding.to_owned(),
                    stamps,
                },
            );
        }
    }
    pub fn remember_encoding(&mut self, place: &Place, encoding: &str) -> Result<()> {
        validate_place(place)?;
        let key = ArchiveKey {
            source: place.source.clone(),
            chain: place.chain.clone(),
        };
        if encoding == "auto" {
            self.encodings.remove(&key);
            return Ok(());
        }
        let encoding =
            canonical_encoding(encoding).ok_or_else(|| Error::option("zip.invalid_encoding"))?;
        let stamps = self
            .archive_stamps
            .get(&place.source)
            .cloned()
            .or_else(|| self.encodings.get(&key).map(|memory| memory.stamps.clone()))
            .unwrap_or_default();
        self.encodings.insert(
            key,
            EncodingMemory {
                encoding: encoding.to_owned(),
                stamps,
            },
        );
        Ok(())
    }
    pub fn encodings_for(&self, place: &Place) -> Vec<String> {
        if place.source.as_os_str().is_empty()
            || place.chain.len() >= MAX_LAYERS
            || place
                .chain
                .iter()
                .any(|part| relative(part).ok().as_deref() != Some(part.as_str()))
        {
            return Vec::new();
        }
        let layers = (0..=place.chain.len())
            .map(|layer| {
                self.encodings
                    .get(&ArchiveKey {
                        source: place.source.clone(),
                        chain: place.chain[..layer].to_vec(),
                    })
                    .map(|memory| memory.encoding.clone())
            })
            .collect::<Vec<_>>();
        if layers.iter().all(Option::is_none) {
            return Vec::new();
        }
        layers
            .into_iter()
            .map(|choice| choice.unwrap_or_else(|| "auto".into()))
            .collect()
    }
    /// Keep decoder choices and row position across our own verified writes.
    /// Marks never transfer authority to changed entries. The next load must
    /// still match the new on-disk stamp before applying any decoder.
    pub fn accept_publications(&mut self, report: &Report) {
        for write in &report.publications {
            let Some(known) = self.archive_stamps.get_mut(&write.path) else {
                continue;
            };
            if known.as_slice() != std::slice::from_ref(&write.before) {
                continue;
            }
            known[0] = write.version.clone();
            for (key, memory) in &mut self.encodings {
                if key.source == write.path
                    && memory.stamps.as_slice() == std::slice::from_ref(&write.before)
                {
                    memory.stamps[0] = write.version.clone();
                }
            }
            self.memory.retain(|loc, _| loc.place.source != write.path);
            if self.place().source == write.path {
                self.clear_marks();
            }
        }
    }

    pub fn encoding_plan(&self, place: &Place) -> EncodingPlan {
        let mut layers = Vec::new();
        if place.source.as_os_str().is_empty()
            || place.chain.len() >= MAX_LAYERS
            || place
                .chain
                .iter()
                .any(|part| relative(part).ok().as_deref() != Some(part.as_str()))
        {
            return EncodingPlan { layers };
        }
        for layer in 0..=place.chain.len() {
            let key = ArchiveKey {
                source: place.source.clone(),
                chain: place.chain[..layer].to_vec(),
            };
            let Some(memory) = self.encodings.get(&key) else {
                continue;
            };
            if !memory.stamps.is_empty()
                && self
                    .archive_stamps
                    .get(&place.source)
                    .is_some_and(|stamps| stamps != &memory.stamps)
            {
                continue;
            }
            layers.push((key.chain, memory.encoding.clone(), memory.stamps.clone()));
        }
        EncodingPlan { layers }
    }
    fn observe_encodings(&mut self, catalog: &Catalog, replace_source: bool) {
        let Some(mut archive) = catalog.archive.clone() else {
            return;
        };
        let source = catalog.source.clone();
        if replace_source {
            self.encodings.retain(|key, _| key.source != source);
        }
        let mut layers = Vec::new();
        loop {
            let chain = archive
                .chain
                .iter()
                .map(|member| member.path.clone())
                .collect::<Vec<_>>();
            layers.push((chain, archive.zip_encoding(), archive.stamps.clone()));
            let Some(parent) = archive.parent.clone() else {
                break;
            };
            archive = parent;
        }
        for (chain, encoding, stamps) in layers.into_iter().rev() {
            if encoding == "auto" {
                continue;
            }
            self.encodings.insert(
                ArchiveKey {
                    source: source.clone(),
                    chain,
                },
                EncodingMemory {
                    encoding: encoding.to_owned(),
                    stamps,
                },
            );
        }
    }
    fn forget_source(&mut self, source: &Path) {
        let outside = |path: &Path| !path.starts_with(source);
        self.memory.retain(|loc, _| outside(&loc.place.source));
        self.recent.retain(|(place, _)| outside(&place.source));
        self.back.retain(|loc| outside(&loc.place.source));
        self.forward.retain(|loc| outside(&loc.place.source));
        self.encodings.retain(|key, _| outside(&key.source));
        self.sorts.retain(|(path, _), _| outside(path));
        self.archive_stamps.retain(|path, _| outside(path));
        self.disk_roots.retain(|path, _| outside(path));
    }
    fn prune_metadata(&mut self) {
        // Allow slack above history + saved positions + recent + current.
        // A nested archive can depend on a decoder at every parent layer.
        const LIMIT: usize = 320;
        if self.disk_roots.len() + self.archive_stamps.len() <= LIMIT
            && self.sorts.len() <= LIMIT
            && self.encodings.len() <= LIMIT * MAX_LAYERS
        {
            return;
        }
        let mut sources = HashSet::new();
        let mut visited = HashSet::new();
        let mut layers = HashSet::new();
        for place in self
            .back
            .iter()
            .chain(&self.forward)
            .chain(self.memory.keys())
            .map(|loc| &loc.place)
            .chain(self.recent.iter().map(|(p, _)| p))
            .chain(std::iter::once(&self.view.location.place))
        {
            sources.insert(&place.source);
            visited.insert((&place.source, place.chain.as_slice()));
            for depth in 0..=place.chain.len() {
                layers.insert((&place.source, &place.chain[..depth]));
            }
        }
        self.disk_roots.retain(|path, _| sources.contains(path));
        self.archive_stamps.retain(|path, _| sources.contains(path));
        self.sorts
            .retain(|(path, chain), _| visited.contains(&(path, chain.as_slice())));
        self.encodings
            .retain(|key, _| layers.contains(&(&key.source, key.chain.as_slice())));
    }
    fn preserve_decoded_refresh(&self, view: &View, travel: Travel) -> Option<View> {
        if travel != Travel::Refresh
            || self.view.catalog.source != view.catalog.source
            || self.view.location.place.chain != view.location.place.chain
        {
            return None;
        }
        let old = self.view.catalog.archive.as_ref()?;
        let incoming = view.catalog.archive.as_ref()?;
        if old.stamps != incoming.stamps
            || old.encoding_chain().is_empty()
            || !incoming.encoding_chain().is_empty()
        {
            return None;
        }
        if self.view.location == view.location && self.view.sort == view.sort {
            return Some(self.view.clone());
        }
        // A different filter or order must be prepared by navigate_encoded
        // on the listing worker. Never rebuild a view on the event loop.
        None
    }
    pub fn install_decoded(&mut self, view: View) {
        self.install_inner(view, Travel::Refresh, None, true);
        self.pos = Position {
            cursor: usize::from(self.count() > 0),
            ..Default::default()
        };
        self.memory
            .retain(|loc, _| loc.place.source != self.view.location.place.source);
        self.selection_revision += 1;
    }
    pub fn install(&mut self, view: View, travel: Travel, locate: Option<String>) {
        self.install_inner(view, travel, locate, false);
    }
    fn install_inner(
        &mut self,
        mut view: View,
        travel: Travel,
        locate: Option<String>,
        explicit_encoding: bool,
    ) {
        let source = view.catalog.source.clone();
        let current_source = self.view.catalog.source == source;
        let previous_archive = self.archive_stamps.get(&source).or_else(|| {
            if current_source {
                self.view
                    .catalog
                    .archive
                    .as_ref()
                    .map(|archive| &archive.stamps)
            } else {
                None
            }
        });
        let previous_disk = self.disk_roots.get(&source).or_else(|| {
            if current_source {
                self.view.catalog.disk_root.as_ref()
            } else {
                None
            }
        });
        let replaced = match (&view.catalog.archive, &view.catalog.disk_root) {
            (Some(archive), _) => {
                previous_disk.is_some()
                    || previous_archive.is_some_and(|stamps| stamps != &archive.stamps)
            }
            (None, Some(root)) => {
                previous_archive.is_some() || previous_disk.is_some_and(|disk| disk != root)
            }
            (None, None) => false,
        };
        if replaced {
            self.forget_source(&source);
        }
        if !explicit_encoding
            && !replaced
            && let Some(preserved) = self.preserve_decoded_refresh(&view, travel)
        {
            view = preserved;
        }
        if let Some(archive) = &view.catalog.archive {
            self.archive_stamps
                .insert(source.clone(), archive.stamps.clone());
        }
        if let Some(root) = &view.catalog.disk_root {
            self.disk_roots.insert(source.clone(), *root);
        }
        let old_catalog = self.view.catalog.clone();
        let old = self.view.location.clone();
        let changed = view.location != old;
        let discard_old = replaced && old.place.source.starts_with(&source);
        self.pos.current = self.row().map(|r| r.id.clone());
        if !old.place.source.as_os_str().is_empty() && !discard_old {
            if self.archive().is_some() {
                self.sorts.insert(
                    (old.place.source.clone(), old.place.chain.clone()),
                    self.view.sort,
                );
            }
            if old.place != view.location.place {
                let in_archive = self.archive().is_some();
                self.recent.retain(|(p, _)| p != &old.place);
                self.recent.insert(0, (old.place.clone(), in_archive));
                self.recent.truncate(32);
            }
            self.memory
                .insert(old.clone(), std::mem::take(&mut self.pos));
            if changed {
                match travel {
                    Travel::Back => {
                        self.back.pop();
                        self.forward.push(old);
                    }
                    Travel::Forward => {
                        self.forward.pop();
                        self.back.push(old);
                    }
                    Travel::Visit => {
                        self.forward.clear();
                        self.back.push(old);
                    }
                    Travel::Refresh => (),
                }
            }
        }
        // Back and Forward transfer one entry. Only Visit grows the history.
        const HISTORY_LIMIT: usize = 128;
        if self.back.len() > HISTORY_LIMIT {
            self.back.remove(0);
        }
        if self.memory.len() > HISTORY_LIMIT {
            let reachable: HashSet<_> = self.back.iter().chain(&self.forward).collect();
            self.memory
                .retain(|loc, _| loc == &view.location || reachable.contains(loc));
        }
        if !Arc::ptr_eq(&old_catalog, &view.catalog) {
            // The new catalog decides which locations still exist. A single
            // deleted item may remove any number of synthesized parents.
            let valid = |p: &Place| {
                if p.source != view.catalog.source {
                    return true;
                }
                if view.catalog.archive.is_some() {
                    p.chain != view.location.place.chain
                        || view.catalog.children.contains_key(&p.base)
                } else {
                    !p.chain.is_empty() || view.catalog.children.contains_key(&p.base)
                }
            };
            self.memory.retain(|loc, _| valid(&loc.place));
            self.recent.retain(|(p, _)| valid(p));
            for history in [&mut self.back, &mut self.forward] {
                history.retain(|loc| valid(&loc.place));
                while history.last() == Some(&view.location) {
                    history.pop();
                }
            }
        }
        self.view = view;
        self.observe_encodings(&self.view.catalog.clone(), explicit_encoding);
        self.pos = self
            .memory
            .remove(&self.view.location)
            .unwrap_or_else(|| Position {
                cursor: usize::from(self.count() > 0),
                ..Position::default()
            });
        self.prune_metadata();
        let preferred = locate.as_ref().or(self.pos.current.as_ref());
        self.pos.cursor = preferred
            .and_then(|v| self.view.pos(v))
            .unwrap_or(self.pos.cursor.min(self.count()));
        self.pos.top = self.pos.top.min(self.count());
        if !self.pos.marked.is_empty() {
            Arc::make_mut(&mut self.pos.marked).retain(|k| self.view.pos(k).is_some());
            self.recount();
        }
        if self
            .pos
            .anchor
            .as_ref()
            .is_some_and(|v| self.view.pos(v).is_none())
        {
            self.pos.anchor = None;
            self.pos.anchor_pinned = false;
        }
        self.generation += 1;
    }
    fn recount(&mut self) {
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.pos.batch_eligible = self.archive().is_none()
            && self.pos.marked.iter().all(|id| {
                self.view
                    .pos(id)
                    .and_then(|pos| self.view.at(pos))
                    .is_some_and(|row| {
                        !row.link
                            && !row.staging
                            && (row.dir || (row.archive_candidate() && self.pos.marked.len() > 1))
                    })
            });
        self.pos.marked_bytes = self.pos.marked.iter().try_fold(0u64, |total, id| {
            let row = self.view.at(self.view.pos(id)?)?;
            if row.link {
                return None;
            }
            total.checked_add(row.size?)
        });
    }
    /// Eligibility is a property of the selection, not of individual paints.
    pub fn disk_batch_count(&self) -> Option<usize> {
        if self.archive().is_some() {
            return None;
        }
        if self.pos.marked.is_empty() {
            let row = self.row()?;
            return (row.dir && !row.link && !row.staging).then_some(1);
        }
        self.pos.batch_eligible.then_some(self.pos.marked.len())
    }
    pub fn marked_bytes(&self) -> Option<u64> {
        if self.pos.marked.is_empty() {
            Some(0)
        } else {
            self.pos.marked_bytes
        }
    }
    pub fn ensure_visible(&mut self, page: usize) {
        let page = page.max(1);
        if self.pos.cursor < self.pos.top {
            self.pos.top = self.pos.cursor;
        }
        if self.pos.cursor >= self.pos.top + page {
            self.pos.top = self.pos.cursor + 1 - page;
        }
        self.pos.top = self.pos.top.min((self.count() + 1).saturating_sub(page));
    }
    pub fn scroll(&mut self, delta: isize, page: usize) {
        self.pos.top = self
            .pos
            .top
            .saturating_add_signed(delta)
            .min((self.count() + 1).saturating_sub(page.max(1)))
    }
    pub fn cursor(&mut self, index: usize, extend: bool) {
        if extend && self.pos.anchor.is_none() {
            self.anchor();
        }
        self.pos.cursor = index.min(self.count());
        if extend {
            // The synthetic parent cannot be an anchor. When extending from
            // it, begin with the first valid item reached by this action.
            if self.pos.anchor.is_none() {
                self.anchor();
            }
            self.range();
        }
    }
    pub fn anchor(&mut self) {
        self.pos.anchor = self.row().map(|r| r.id.clone())
    }
    pub fn pin_start(&mut self) {
        self.anchor();
        self.pos.anchor_pinned = self.pos.anchor.is_some();
    }
    pub fn clear_marks(&mut self) {
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.pos.marked = Arc::default();
        self.pos.anchor = None;
        self.pos.anchor_pinned = false;
        self.pos.marked_bytes = Some(0);
    }
    pub fn finish_range(&mut self) {
        self.range();
        self.pos.anchor_pinned = false;
    }
    pub fn range(&mut self) {
        if let Some(start) = self.pos.anchor.as_ref().and_then(|id| self.view.pos(id)) {
            for i in start.min(self.pos.cursor)..=start.max(self.pos.cursor) {
                if let Some(r) = self.view.at(i) {
                    Arc::make_mut(&mut self.pos.marked).insert(r.id.clone());
                }
            }
            self.recount();
        }
    }
    pub fn toggle(&mut self, pos: usize) {
        if let Some(r) = self.view.at(pos) {
            if !Arc::make_mut(&mut self.pos.marked).remove(&r.id) {
                Arc::make_mut(&mut self.pos.marked).insert(r.id.clone());
            }
            if !self.pos.anchor_pinned {
                self.pos.anchor = Some(r.id.clone())
            }
            self.recount();
        }
    }
    pub fn mark_all(&mut self, invert: bool) {
        self.pos.marked = self
            .view
            .order
            .iter()
            .map(|&i| &self.view.catalog.rows[i].id)
            .filter(|s| !invert || !self.pos.marked.contains(*s))
            .cloned()
            .collect::<HashSet<_>>()
            .into();
        self.recount();
    }
    pub fn current_ids(&self, fallback: bool) -> Vec<String> {
        if self.pos.marked.is_empty() {
            return if fallback {
                self.row().into_iter().map(|r| r.id.clone()).collect()
            } else {
                Vec::new()
            };
        }
        if self.pos.marked.len() == 1 {
            return self.pos.marked.iter().cloned().collect();
        }
        self.view
            .order
            .iter()
            .map(|&i| &self.view.catalog.rows[i].id)
            .filter(|s| self.pos.marked.contains(*s))
            .cloned()
            .collect()
    }
    pub fn selection(&self, scope: Scope) -> Result<Selection> {
        let mut s = Selection {
            base: self.place().base.clone(),
            entries: Vec::new(),
        };
        let rows = || {
            self.view
                .order
                .iter()
                .map(|&i| &self.view.catalog.rows[i].id)
        };
        let relative_id = |id: &String| self.view.partial(id);
        s.entries = match scope {
            Scope::Selected if self.pos.marked.is_empty() => Vec::new(),
            Scope::Selected if self.pos.marked.len() == 1 => {
                self.pos.marked.iter().map(relative_id).collect()
            }
            Scope::Selected => rows()
                .filter(|id| self.pos.marked.contains(*id))
                .map(relative_id)
                .collect(),
            Scope::Current => self.row().into_iter().map(|r| relative_id(&r.id)).collect(),
            Scope::Folder if self.view.location.filter.is_some() => {
                rows().map(relative_id).collect()
            }
            Scope::Folder => return Ok(s),
            Scope::Archive => return Ok(Selection::all()),
            Scope::Resolve(_) => return Err(Error::option("extract.policy_scope")),
        };
        if s.entries.is_empty() {
            return Err(Error::option("hint.range"));
        }
        Ok(s)
    }
    /// Snapshot the exact IDs, even when all rows are checked. Only the
    /// count and examples can take a shortcut on a validated, unfiltered root.
    pub fn extraction_scope(&self, scope: Scope) -> Result<ExtractionScope> {
        let archive = self
            .archive()
            .ok_or_else(|| Error::option("error.archive"))?;
        let selection = self.selection(scope)?;
        if let Some(reason) = &self.view.catalog.unsafe_reason {
            if selection.entries.is_empty() {
                return Err(reason.clone());
            }
            return Ok(ExtractionScope {
                scope,
                selection: Arc::new(selection),
                summary: None,
            });
        }
        let complete = selection.base.is_empty()
            && (selection.entries.is_empty()
                || (self.view.location.filter.is_none()
                    && selection.entries.len() == self.count()));
        let summary = if complete {
            Some(MappingSummary::all(archive))
        } else if !selection.entries.is_empty()
            && (self.view.dirs == 0
                || (scope == Scope::Current && self.row().is_some_and(|r| !r.dir)))
        {
            // Visible files have no descendants. In a recursive filter with
            // visible folders a parent and a child may overlap, so use the
            // same full mapping pass as extraction in that case.
            Some(MappingSummary {
                count: selection.entries.len(),
                examples: selection.entries.iter().take(3).cloned().collect(),
            })
        } else {
            None
        };
        Ok(ExtractionScope {
            scope,
            selection: Arc::new(selection),
            summary,
        })
    }
}

pub struct ExtractionScope {
    pub scope: Scope,
    pub selection: Arc<Selection>,
    pub summary: Option<MappingSummary>,
}
impl ExtractionScope {
    pub fn archive(a: &Archive) -> Self {
        Self {
            scope: Scope::Archive,
            selection: Arc::new(Selection::all()),
            summary: Some(MappingSummary::all(a)),
        }
    }
    pub fn label(&self) -> &'static str {
        crate::Language::Chinese.text(self.label_id())
    }
    pub fn label_id(&self) -> &'static str {
        if self.scope == Scope::Folder && !self.selection.entries.is_empty() {
            "form.results"
        } else {
            self.scope.label_id()
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    Selected,
    Current,
    Folder,
    Archive,
    Resolve(MemberPolicy),
}
impl Scope {
    pub fn name(self) -> &'static str {
        crate::Language::Chinese.text(self.label_id())
    }
    pub fn label_id(self) -> &'static str {
        match self {
            Self::Selected => "form.selected",
            Self::Current => "form.current",
            Self::Folder => "form.folder",
            Self::Archive => "form.archive",
            Self::Resolve(policy) => policy.label(),
        }
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;

    #[test]
    fn changing_sources_retires_metadata_but_keeps_parent_decoders() {
        let mut browser = Browser::default();
        for n in 0..1000 {
            let source = PathBuf::from(format!("archive-{n}.zip"));
            browser.disk_roots.insert(source.clone(), DiskRoot(n));
            browser
                .sorts
                .insert((source.clone(), vec![]), Sort::default());
            let mut place = Place::disk(&source);
            place.chain.push("inner.zip".into());
            browser.remember_encodings(&place, vec!["gbk".into(), "cp932".into()]);
            browser.view.location.place = place;
            browser.prune_metadata();
        }
        assert!(browser.disk_roots.len() <= 320);
        assert!(browser.sorts.len() <= 320);
        assert!(browser.encodings.len() <= 640);
        assert_eq!(browser.encodings_for(browser.place()).len(), 2);
        assert!(
            browser
                .encodings_for(&Place::disk("archive-0.zip"))
                .is_empty()
        );
    }
}
