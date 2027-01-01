//! 前台批次和后台执行共用的、无口令的操作计划。
use crate::*;
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
#[cfg(any(windows, target_os = "linux"))]
pub mod completion;
#[cfg(feature = "integration")]
pub mod desktop;
#[cfg(any(windows, target_os = "linux"))]
pub(crate) mod journal;
#[cfg(any(windows, target_os = "linux"))]
mod reservation;
#[cfg(any(windows, target_os = "linux"))]
pub use reservation::foreground;
#[cfg(any(windows, target_os = "linux"))]
pub(crate) use reservation::reserve;
#[cfg(any(windows, target_os = "linux"))]
mod service;
#[cfg(target_os = "linux")]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
mod windows_acl;
#[cfg(any(windows, target_os = "linux"))]
pub use service::{jobs, jobs_interactive, submit, worker};

#[cfg(feature = "integration")]
pub(crate) fn integration_root(create: bool) -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    use unix as platform;
    #[cfg(windows)]
    use windows as platform;

    let root = platform::state_path()?;
    if !create && !root.try_exists()? {
        return Ok(root);
    }
    platform::private(root)
}

/// A hint for opening F8. Never create a directory or start a worker just
/// to show local history. The worker still verifies the store before use.
#[cfg(any(windows, target_os = "linux"))]
pub fn has_records() -> Result<bool> {
    #[cfg(target_os = "linux")]
    use unix::state_path;
    #[cfg(windows)]
    use windows::state_path;
    let dir = state_path()?.join("jobs-v1");
    #[cfg(target_os = "linux")]
    directories::Area::State.inspect(&dir, true)?;
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        #[cfg(target_os = "linux")]
        Err(e) => return Err(directories::Area::State.error(&dir, e.into())),
        #[cfg(windows)]
        Err(e) => return Err(Error::io(e, &dir)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| Error::io(e, &dir))?;
        if entry.path().extension() == Some("json".as_ref()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Export a fresh projection, never the job database, a live collision or
/// untrusted engine output. Publish through the same no-clobber transaction
/// used for other sidecars.
#[cfg(any(windows, target_os = "linux"))]
pub fn export_failures(id: &str, path: &Path) -> Result<usize> {
    use serde_json::json;
    let job = jobs("show", id, "", "", None)?;
    let items = job["children"]
        .as_array()
        .ok_or_else(|| Error::option("service.protocol"))?;
    let failures = items
        .iter()
        .filter(|child| {
            matches!(
                child["status"].as_str(),
                Some("failed" | "interrupted" | "cancelled" | "partial" | "skipped")
            )
        })
        .map(|child| {
            json!({"child":child["id"],"status":child["status"],
                            "source":child["source"],"dest":child["dest"],"bytes":child["bytes"],
                            "retryable":child["retryable"]})
        })
        .collect::<Vec<_>>();
    if failures.is_empty() {
        return Err(Error::option("jobs.no_failures"));
    }
    let content = serde_json::to_vec_pretty(&json!({"job_id":id,"failures":failures}))
        .map_err(std::io::Error::other)?;
    save_sidecar(path, None, &content)?;
    Ok(failures.len())
}

// 不把已解密的目录名保存在任务库中。重开同一来源后，从有界索引恢复选择。
#[derive(Clone, Default, Serialize, Deserialize)]
struct SelectionIds {
    base: Option<String>,
    entries: Vec<String>,
}
fn name_id(name: &str) -> String {
    sha256_hex(name.as_bytes())
}
impl SelectionIds {
    fn new(s: &Selection) -> Self {
        Self {
            base: (!s.base.is_empty()).then(|| name_id(&s.base)),
            entries: s.entries.iter().map(|n| name_id(n)).collect(),
        }
    }
    fn resolve(&self, a: &Archive, c: &Control) -> Result<Selection> {
        if self.base.is_none() && self.entries.is_empty() {
            return Ok(Selection::all());
        }
        let missing = || Error::msg(Code::MissingEntry, "plan.selection");
        let mut base = String::new();
        if let Some(id) = &self.base {
            'search: for e in &a.entries {
                c.check()?;
                let mut path = e.path.as_str();
                while !path.is_empty() {
                    if name_id(path) == *id {
                        base = path.into();
                        break 'search;
                    }
                    path = parent_entry(path);
                }
            }
            if base.is_empty() {
                return Err(missing());
            }
        }
        let mut wanted: HashSet<_> = self.entries.iter().cloned().collect();
        let mut entries = vec![];
        for e in &a.entries {
            if wanted.is_empty() {
                break;
            }
            c.check()?;
            if !is_below(&e.path, &base) {
                continue;
            }
            let mut path = if base.is_empty() {
                &e.path[..]
            } else {
                &e.path[base.len() + 1..]
            };
            while !path.is_empty() {
                if wanted.remove(&name_id(path)) {
                    entries.push(path.into())
                }
                path = parent_entry(path);
            }
        }
        if !wanted.is_empty() {
            return Err(missing());
        }
        Ok(Selection { base, entries })
    }
}
#[derive(Clone, Serialize, Deserialize)]
enum SmartBinding {
    Ready([u8; 32]),
    // A completed request can own the occupied target. The worker only
    // accepts a matching request ID, never queues the occupied plan.
    Occupied([u8; 32]),
    Numbered([u8; 32], PathBuf),
    Unavailable,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    value == &T::default()
}

#[derive(Clone, Serialize, Deserialize)]
enum Operation {
    Create {
        sources: Vec<PathBuf>,
        format: Format,
        level: Level,
        dictionary: Option<u64>,
        volume: Option<u64>,
        encrypt_names: bool,
        encrypted: bool,
        recovery_percent: Option<u8>,
        solid: bool,
        cache_dir: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "is_default")]
        algorithm: Algorithm,
        #[serde(default, skip_serializing_if = "is_default")]
        threads: Option<u32>,
        #[serde(default, skip_serializing_if = "is_default")]
        recovery_volumes: Option<u16>,
        #[serde(default, skip_serializing_if = "is_default")]
        sfx: bool,
        #[serde(default, skip_serializing_if = "is_default")]
        test_after: bool,
        #[serde(default, skip_serializing_if = "is_default")]
        include: Vec<String>,
        #[serde(default, skip_serializing_if = "is_default")]
        exclude: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_rar: Option<PathBuf>,
    },
    Test,
    Extract {
        selection: SelectionIds,
        conflict: Conflict,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        smart: Option<SmartBinding>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        encoding: Option<String>,
    },
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Plan {
    pub source: PathBuf,
    pub dest: Option<PathBuf>,
    pub members: Vec<PathBuf>,
    pub bytes: Option<u64>,
    pub diagnostic: Option<String>,
    #[serde(skip)]
    pub diagnostic_info: Option<Error>,
    #[serde(default)]
    pub skip: bool,
    op: Operation,
    identities: Vec<String>,
}
fn identity(p: &Path) -> Result<String> {
    let (m, _s) = stamped_metadata(p)?;
    if !m.is_file() && !m.is_dir() {
        return Err(Error::msg(Code::UnsafePath, "plan.link").at(p));
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(format!(
            "{}:{}:{:?}:{:?}",
            _s.id, _s.size, _s.modified, _s.changed
        ))
    }
    #[cfg(target_os = "linux")]
    Ok(format!(
        "{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.ctime(),
        m.ctime_nsec()
    ))
}
impl Plan {
    pub fn create(output: PathBuf, sources: Vec<PathBuf>, o: &CreateOptions) -> Result<Self> {
        Self::create_with(output, sources, o, &Control::default())
    }
    pub fn create_with(
        output: PathBuf,
        sources: Vec<PathBuf>,
        o: &CreateOptions,
        c: &Control,
    ) -> Result<Self> {
        let output = normal(&output)?;
        o.validate(&output)?;
        NameFilter::new(&o.include, &o.exclude)?;
        let sources = sources
            .iter()
            .map(|p| {
                c.check()?;
                normal(p)
            })
            .collect::<Result<Vec<_>>>()?;
        let source = sources
            .first()
            .ok_or_else(|| Error::option("error.source"))?
            .clone();
        let mut plan = Self {
            source,
            dest: Some(output),
            members: sources.clone(),
            bytes: None,
            diagnostic: None,
            diagnostic_info: None,
            skip: false,
            identities: vec![],
            op: Operation::Create {
                sources,
                format: o.format,
                level: o.level,
                dictionary: o.dictionary,
                volume: o.volume,
                encrypt_names: o.encrypt_names,
                encrypted: o.password.is_some(),
                recovery_percent: o.recovery_percent,
                solid: o.solid,
                algorithm: o.algorithm,
                threads: o.threads,
                recovery_volumes: o.recovery_volumes,
                sfx: o.sfx,
                test_after: o.test_after,
                include: o.include.clone(),
                exclude: o.exclude.clone(),
                expected_rar: (o.format == Format::Rar)
                    .then(rar::selected_path)
                    .transpose()?,
                cache_dir: o.cache_dir.as_deref().map(normal).transpose()?,
            },
        };
        plan.refresh_with(c)?;
        Ok(plan)
    }
    pub fn read(path: PathBuf, req: Option<&ExtractRequest>) -> Result<Self> {
        Self::read_with(path, req, &Control::default())
    }
    pub fn read_with(path: PathBuf, req: Option<&ExtractRequest>, c: &Control) -> Result<Self> {
        let source = normal(&path)?;
        if let Some(r) = req {
            if !r.selection.base.is_empty() {
                relative(&r.selection.base)?;
            }
            for n in &r.selection.entries {
                c.check()?;
                relative(n)?;
            }
        }
        let mut plan = Self {
            source,
            dest: req.map(|r| normal(&r.dest)).transpose()?,
            members: vec![],
            bytes: None,
            diagnostic: None,
            diagnostic_info: None,
            skip: false,
            identities: vec![],
            op: req.map_or(Operation::Test, |r| Operation::Extract {
                selection: SelectionIds::new(&r.selection),
                conflict: r.conflict,
                smart: None,
                encoding: None,
            }),
        };
        if let Err(e) = plan.refresh_with(c) {
            c.check()?;
            plan.diagnostic = Some(e.message.clone());
            plan.diagnostic_info = Some(e);
        }
        Ok(plan)
    }
    /// Keep the previewed target and encoding, never the decrypted index.
    pub fn from_archive(
        a: &Archive,
        request: &ExtractRequest,
        layout: Option<&SmartPlan>,
        c: &Control,
    ) -> Result<Self> {
        if !a.chain.is_empty() || (layout.is_some() && a.header_encrypted) {
            return Err(Error::msg(Code::Unsupported, "plan.smart_private"));
        }
        let mut plan = Self::read_with(a.path.clone(), Some(request), c)?;
        if let Some(error) = plan.diagnostic_info.take() {
            return Err(error);
        }
        if let Some(layout) = layout {
            layout.verify_binding(a, request, None, c)?;
        } else {
            a.check_source_with(c)?;
        }
        if let Operation::Extract {
            smart, encoding, ..
        } = &mut plan.op
        {
            *encoding = (a.zip_encoding() != "auto").then(|| a.zip_encoding().to_owned());
            if let Some(layout) = layout {
                *smart = Some(if layout.collisions().is_empty() {
                    SmartBinding::Ready(layout.fingerprint())
                } else {
                    SmartBinding::Occupied(layout.fingerprint())
                });
                plan.dest = Some(layout.target().to_owned());
            }
        }
        Ok(plan)
    }

    /// Bind an explicit user adjustment, even when the batch originally
    /// chose an automatic suffix. A retry must respect this exact path.
    pub fn set_destination(&mut self, target: Option<PathBuf>) {
        if self.dest != target
            && let Operation::Extract {
                smart: Some(binding),
                ..
            } = &mut self.op
            && let SmartBinding::Numbered(id, _) = binding
        {
            *binding = SmartBinding::Ready(*id);
        }
        self.dest = target;
    }

    fn smart_layout(
        &self,
        a: &Archive,
        selection: Selection,
        conflict: Conflict,
        binding: &SmartBinding,
        c: &Control,
    ) -> Result<(SmartPlan, ExtractRequest)> {
        let expected = match binding {
            SmartBinding::Ready(id) | SmartBinding::Numbered(id, _) => id,
            SmartBinding::Occupied(_) => {
                return Err(Error::conflict(
                    self.dest
                        .as_ref()
                        .ok_or_else(|| Error::option("plan.target"))?,
                ));
            }
            SmartBinding::Unavailable => {
                return Err(Error::msg(Code::Changed, "extract.smart_stale").at(&a.path));
            }
        };
        let target = self
            .dest
            .as_deref()
            .ok_or_else(|| Error::option("plan.target"))?;
        let parent = target
            .parent()
            .ok_or_else(|| Error::option("plan.target"))?;
        let req = ExtractRequest {
            selection,
            dest: parent.to_owned(),
            conflict,
        };
        let mut layout = SmartPlan::new(a, &req, None, &[], c)?;
        if &layout.fingerprint() != expected {
            return Err(Error::msg(Code::Changed, "extract.smart_stale").at(&a.path));
        }
        if layout.target() != target {
            layout.set_target(target, c)?;
        }
        if !layout.collisions().is_empty() {
            return Err(Error::conflict(layout.target()));
        }
        Ok((layout, req))
    }

    pub fn preview_mappings(&self, a: &Archive, c: &Control) -> Result<Vec<Mapping>> {
        let Operation::Extract {
            selection,
            conflict,
            smart,
            ..
        } = &self.op
        else {
            return Err(Error::option("plan.target"));
        };
        let selected = selection.resolve(a, c)?;
        if let Some(expected) = smart {
            let (layout, _) = self.smart_layout(a, selected, *conflict, expected, c)?;
            return Ok(layout.into_mappings());
        }
        crate::extract::map_with_control(a, &selected, Some(c))
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn refresh(&mut self) -> Result<()> {
        self.refresh_with(&Control::default())
    }
    fn refresh_with(&mut self, c: &Control) -> Result<()> {
        if !matches!(self.op, Operation::Create { .. }) {
            if !self
                .source
                .symlink_metadata()
                .map_err(|e| Error::io(e, &self.source))?
                .is_file()
            {
                return Err(Error::msg(Code::UnsafePath, "plan.regular"));
            }
            self.members = crate::paths::volumes(&self.source, c)?;
            self.source = self
                .members
                .first()
                .ok_or_else(|| Error::msg(Code::MissingVolume, "plan.first"))?
                .clone();
        }
        self.identities = self
            .members
            .iter()
            .map(|p| {
                c.check()?;
                identity(p)
            })
            .collect::<Result<_>>()?;
        self.bytes = self.members.iter().try_fold(0u64, |sum, p| {
            c.check().ok()?;
            let m = p.metadata().ok()?;
            if m.is_file() {
                sum.checked_add(m.len())
            } else {
                None
            }
        });
        c.check()?;
        self.diagnostic = None;
        self.diagnostic_info = None;
        Ok(())
    }
}
pub fn run(plan: &Plan, password: Option<&str>, c: &Control) -> Result<Report> {
    c.check()?;
    let mut current = plan.clone();
    current.refresh_with(c)?;
    if plan.identities != current.identities || plan.members != current.members {
        return Err(Error::msg(Code::Changed, "plan.changed"));
    }
    let target = || {
        plan.dest
            .clone()
            .ok_or_else(|| Error::option("plan.target"))
    };
    if let Operation::Create {
        sources,
        format,
        level,
        dictionary,
        volume,
        encrypt_names,
        encrypted,
        recovery_percent,
        solid,
        cache_dir,
        algorithm,
        threads,
        recovery_volumes,
        sfx,
        test_after,
        include,
        exclude,
        expected_rar,
    } = &plan.op
    {
        if *encrypted && password.is_none() {
            return Err(Error::msg(Code::PasswordRequired, "plan.password"));
        }
        return create_checked(
            &target()?,
            sources,
            &CreateOptions {
                format: *format,
                level: *level,
                dictionary: *dictionary,
                volume: *volume,
                password: password.map(|s| Secret::new(s.into())),
                encrypt_names: *encrypt_names,
                recovery_percent: *recovery_percent,
                solid: *solid,
                cache_dir: cache_dir.clone(),
                algorithm: *algorithm,
                threads: *threads,
                recovery_volumes: *recovery_volumes,
                sfx: *sfx,
                test_after: *test_after,
                include: include.clone(),
                exclude: exclude.clone(),
            },
            c,
            expected_rar.as_deref(),
        );
    }
    let a = list(&plan.source, password, c)?;
    if let Operation::Extract {
        selection,
        conflict,
        smart,
        encoding,
    } = &plan.op
    {
        let a = a.decoded(encoding.as_deref().unwrap_or("auto"), c)?;
        let selection = selection.resolve(&a, c)?;
        if let Some(expected) = smart {
            let (layout, req) = plan.smart_layout(&a, selection, *conflict, expected, c)?;
            return layout.execute(&a, &req, None, password, c);
        }
        extract(
            &a,
            &ExtractRequest {
                selection,
                dest: target()?,
                conflict: *conflict,
            },
            password,
            c,
        )
    } else {
        test(&a, password, c)?;
        Ok(Report {
            warnings: a.warnings,
            ..Report::default()
        })
    }
}

pub fn batch(
    paths: Vec<PathBuf>,
    dest: Option<PathBuf>,
    layout: &str,
    scan: bool,
    recursive: bool,
    conflict: Conflict,
    c: &Control,
) -> Result<Vec<Plan>> {
    let root = dest.as_deref().map(normal).transpose()?;
    let mut inputs = vec![];
    let mut visited = HashSet::new();
    let mut scanned = 0usize;
    for p in paths {
        let p = normal(&p)?;
        if !p.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            inputs.push((p, PathBuf::new()));
            continue;
        }
        if !scan && !recursive {
            return Err(Error::option("plan.scan"));
        }
        let dev = stamp(&p)?.id >> 64;
        let mut dirs = vec![p.clone()];
        while let Some(dir) = dirs.pop() {
            c.check()?;
            let guard = DirGuard::take(&dir, false)?;
            #[cfg(target_os = "linux")]
            let (id, anchor) = (file_identity(guard.leaf(), &dir)?, guard.anchor());
            #[cfg(not(target_os = "linux"))]
            let (id, anchor) = (stamp(&dir)?.id, dir.clone());
            if !visited.insert(id) {
                continue;
            }
            if dir
                .strip_prefix(&p)
                .is_ok_and(|r| r.components().count() > 128)
            {
                return Err(Error::msg(Code::Limit, "plan.depth").at(&dir));
            }
            let rd = match fs::read_dir(anchor) {
                Ok(rd) => rd,
                Err(_) => {
                    inputs.push((dir, PathBuf::new()));
                    continue;
                }
            };
            for entry in rd {
                c.check()?;
                scanned += 1;
                if scanned > 100_000 {
                    return Err(Error::msg(Code::Limit, "plan.limit"));
                }
                let entry = entry?;
                let f = dir.join(entry.file_name());
                if root.as_ref() == Some(&f)
                    || f.file_name()
                        .is_some_and(|n| n.as_encoded_bytes().starts_with(b".taba-"))
                {
                    continue;
                }
                if let Ok(m) = entry.metadata()
                    && m.is_dir()
                    && !reparse(&m)
                {
                    if recursive && stamp(&f)?.id >> 64 == dev {
                        dirs.push(f)
                    }
                    continue;
                }
                inputs.push((f, dir.strip_prefix(&p).unwrap_or(Path::new("")).to_owned()));
            }
            #[cfg(target_os = "linux")]
            guard.verify(&dir)?;
            #[cfg(not(target_os = "linux"))]
            if stamp(&dir)?.id != id {
                return Err(Error::msg(Code::Changed, "plan.changed").at(&dir));
            }
            drop(guard);
        }
    }
    inputs.sort();
    let mut seen = HashSet::new();
    let mut fragments = HashSet::new();
    let mut targets = HashSet::new();
    let mut suffixes = HashMap::<String, usize>::new();
    let mut plans = vec![];
    for (p, relative) in inputs {
        c.check()?;
        if seen.contains(&p) {
            continue;
        }
        let mut plan = Plan::read_with(p, None, c)?;
        if plan.diagnostic.is_some()
            && let Some(key) = crate::rar_group::fragment_key(&plan.source)
            && !fragments.insert(key)
        {
            continue;
        }
        if !seen.insert(plan.source.clone()) {
            continue;
        }
        seen.extend(plan.members.iter().cloned());
        if plan.diagnostic.is_none()
            && Format::for_path(&plan.source).is_none()
            && !Format::executable_hint(&plan.source)
        {
            use std::io::Read;
            let mut header = [0; 8];
            let read = open_snapshot(&plan.source, &stamp(&plan.source)?)?.read(&mut header);
            if read.is_ok()
                && !header.starts_with(b"PK")
                && !header.starts_with(b"7z\xbc\xaf\x27\x1c")
                && !header.starts_with(b"Rar!\x1a\x07")
            {
                plan.skip = true;
                let error = Error::msg(Code::Unsupported, "plan.skipped");
                plan.diagnostic = Some(error.message.clone());
                plan.diagnostic_info = Some(error);
                plans.push(plan);
                continue;
            }
        }
        if let Some(root) = &root {
            if layout == "smart" {
                // Bind each child to its own explicit, unoccupied destination. A
                // second run must not select a different name behind the preview.
                let preview = (|| -> Result<(SmartPlan, PathBuf)> {
                    if let Some(e) = &plan.diagnostic_info {
                        return Err(e.clone());
                    }
                    let a = list(&plan.source, None, c)?;
                    let req = ExtractRequest {
                        selection: Selection::all(),
                        dest: root.clone(),
                        conflict,
                    };
                    let mut next = SmartPlan::new(&a, &req, None, &[], c)?;
                    let base = next.target().to_owned();
                    let next_index = suffixes.entry(key(&base.to_string_lossy())).or_insert(1);
                    while !next.collisions().is_empty()
                        || !targets.insert(key(&next.target().to_string_lossy()))
                    {
                        c.check()?;
                        *next_index += 1;
                        if *next_index > 100_000 {
                            return Err(Error::msg(Code::Limit, "plan.limit"));
                        }
                        let mut candidate = base.as_os_str().to_owned();
                        candidate.push(format!(" ({next_index})"));
                        next.set_target(PathBuf::from(candidate), c)?;
                    }
                    Ok((next, base))
                })();
                let digest = match preview {
                    Ok((next, suggested)) => {
                        plan.dest = Some(next.target().to_owned());
                        SmartBinding::Numbered(next.fingerprint(), suggested)
                    }
                    Err(e) if e.code == Code::Cancelled => return Err(e),
                    Err(e) => {
                        plan.diagnostic = Some(e.message.clone());
                        plan.diagnostic_info = Some(e);
                        // Never downgrade an unavailable smart plan to a strict
                        // extraction or a successful test on a later retry.
                        SmartBinding::Unavailable
                    }
                };
                plan.op = Operation::Extract {
                    selection: SelectionIds::default(),
                    conflict,
                    smart: Some(digest),
                    encoding: None,
                };
                plans.push(plan);
                continue;
            }
            let beside = suggest_dest(&plan.source);
            let name = beside
                .file_name()
                .ok_or_else(|| Error::option("plan.name"))?;
            let base = match layout {
                "per-archive" => root.join(name),
                "beside" => beside,
                "preserve" => root.join(relative).join(name),
                "merge" => root.clone(),
                _ => return Err(Error::option("plan.layout")),
            };
            let mut dest = base.clone();
            let mut i = 1;
            while layout != "merge" && !targets.insert(key(&dest.to_string_lossy())) {
                c.check()?;
                i += 1;
                let mut s = base.as_os_str().to_owned();
                s.push(format!(" ({i})"));
                dest = s.into();
            }
            plan.dest = Some(dest);
            plan.op = Operation::Extract {
                selection: SelectionIds::default(),
                conflict,
                smart: None,
                encoding: None,
            };
        }
        plans.push(plan);
    }
    if plans.is_empty() {
        return Err(Error::option("plan.empty"));
    }
    Ok(plans)
}
