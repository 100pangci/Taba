//! Batch extraction plans, background submission helpers and the preview form.
use crate::interaction::{POLICIES, conflict_choice};
use crate::*;

#[derive(Clone, Debug)]
pub(crate) struct PlanNotice(Error);
impl std::ops::Deref for PlanNotice {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0.message
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PlanInfo {
    pub source: PathBuf,
    pub members: Vec<PathBuf>,
    pub selected: bool,
    pub summary: Vec<Message>,
    pub dest: Option<PathBuf>,
    pub bytes: Option<u64>,
    pub diagnostic: Option<PlanNotice>,
}

#[derive(Clone)]
pub(crate) struct BatchPlans {
    pub plans: Vec<taba_core::queue::Plan>,
    pub infos: Vec<PlanInfo>,
}
impl BatchPlans {
    fn from_core(plans: Vec<taba_core::queue::Plan>) -> Self {
        let mut infos: Vec<PlanInfo> = plans
            .iter()
            .map(|p| PlanInfo {
                source: p.source.clone(),
                members: p.members.clone(),
                selected: true,
                summary: Vec::new(),
                dest: p.dest.clone(),
                bytes: p.bytes,
                diagnostic: p.diagnostic_info.clone().map(PlanNotice).or_else(|| {
                    p.diagnostic
                        .as_ref()
                        .map(|s| PlanNotice(Error::new(Code::Io, s)))
                }),
            })
            .collect();
        dedup_members(&mut infos);
        Self { plans, infos }
    }
}

impl BatchPlans {
    pub fn infos(&self) -> &[PlanInfo] {
        &self.infos
    }
}

pub(crate) use limits::*;
mod limits {
    use super::*;
    /// 批次级上限。核心扫描器限制单次扫描，这里再约束整批合计，且每次拒绝都
    /// 指出具体受限项（3.2：限制总条目、卷数、预计展开量并报告受限项）。
    pub(crate) const MAX_ARCHIVES: usize = 4_096;
    pub(crate) const MAX_MEMBERS: usize = 65_536;
    pub(crate) const MAX_ENTRIES: u64 = 2_000_000;
    pub(crate) const MAX_SOURCE_BYTES: u64 = 8 << 40;
    pub(crate) const MAX_EXPANDED_BYTES: u64 = 8 << 40;
    pub(crate) const MAX_TARGETS: usize = 200_000;

    #[derive(Default, Debug)]
    pub(crate) struct Budget {
        archives: usize,
        members: usize,
        entries: u64,
        source_bytes: u64,
        expanded_bytes: u64,
        targets: usize,
    }

    impl Budget {
        pub(crate) fn add_archive(&mut self) -> Result<()> {
            self.archives = self.archives.saturating_add(1);
            if self.archives > MAX_ARCHIVES {
                return Err(Error::localized(
                    Code::Limit,
                    "batch.limit_archives",
                    [
                        ("actual", self.archives.to_string()),
                        ("limit", MAX_ARCHIVES.to_string()),
                    ],
                ));
            }
            Ok(())
        }
        pub(crate) fn add_members(&mut self, count: usize, bytes: Option<u64>) -> Result<()> {
            self.members = self.members.saturating_add(count);
            if self.members > MAX_MEMBERS {
                return Err(Error::localized(
                    Code::Limit,
                    "batch.limit_volumes",
                    [
                        ("actual", self.members.to_string()),
                        ("limit", MAX_MEMBERS.to_string()),
                    ],
                ));
            }
            if let Some(bytes) = bytes {
                self.source_bytes = self.source_bytes.saturating_add(bytes);
                if self.source_bytes > MAX_SOURCE_BYTES {
                    return Err(Error::localized(
                        Code::Limit,
                        "batch.limit_input",
                        [
                            ("actual", size(self.source_bytes)),
                            ("limit", size(MAX_SOURCE_BYTES)),
                        ],
                    ));
                }
            }
            Ok(())
        }
        pub(crate) fn add_entries(&mut self, count: u64, expanded: Option<u64>) -> Result<()> {
            self.entries = self.entries.saturating_add(count);
            if self.entries > MAX_ENTRIES {
                return Err(Error::localized(
                    Code::Limit,
                    "batch.limit_entries",
                    [
                        ("actual", self.entries.to_string()),
                        ("limit", MAX_ENTRIES.to_string()),
                    ],
                ));
            }
            if let Some(expanded) = expanded {
                self.expanded_bytes = self.expanded_bytes.saturating_add(expanded);
                if self.expanded_bytes > MAX_EXPANDED_BYTES {
                    return Err(Error::localized(
                        Code::Limit,
                        "batch.limit_size",
                        [
                            ("actual", size(self.expanded_bytes)),
                            ("limit", size(MAX_EXPANDED_BYTES)),
                        ],
                    ));
                }
            }
            Ok(())
        }
        pub(crate) fn add_target(&mut self) -> Result<()> {
            self.targets = self.targets.saturating_add(1);
            if self.targets > MAX_TARGETS {
                return Err(Error::localized(
                    Code::Limit,
                    "batch.limit_targets",
                    [("limit", MAX_TARGETS.to_string())],
                ));
            }
            Ok(())
        }
    }

    /// 同一分卷组被多个卷分别选中时只保留首个逻辑包。名称只作候选，这里按
    /// 核心解析出的完整成员集合去重，避免重复解压同一组卷。
    pub(crate) fn dedup_members(infos: &mut [PlanInfo]) {
        let mut seen = std::collections::HashSet::new();
        for info in infos.iter_mut() {
            let duplicate = seen.contains(&info.source)
                || info.members.iter().any(|member| seen.contains(member));
            if duplicate {
                info.selected = false;
                info.diagnostic = Some(PlanNotice(Error::msg(
                    Code::Ambiguous,
                    "batch.skip_duplicates",
                )));
                continue;
            }
            seen.insert(info.source.clone());
            seen.extend(info.members.iter().cloned());
        }
    }

    /// `child` 是否严格位于 `parent` 之下（按路径分量比较，避免 `/a/out` 与
    /// `/a/output` 误判）。
    fn strictly_below(parent: &Path, child: &Path) -> bool {
        child != parent && child.starts_with(parent)
    }

    /// 依赖安全顺序：祖先输出根先于其后代执行，避免先解出的内容被后写入的
    /// 嵌套输出覆盖；相同目标、未知映射（内存测试）和无关项保持原相对顺序。
    pub(crate) fn safe_order(dests: &[Option<PathBuf>]) -> Vec<usize> {
        let n = dests.len();
        let mut ancestors: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, child) in dests.iter().enumerate() {
            let Some(child) = child.as_deref() else {
                continue;
            };
            for (j, parent) in dests.iter().enumerate() {
                if i == j {
                    continue;
                }
                if let Some(parent) = parent.as_deref()
                    && strictly_below(parent, child)
                {
                    ancestors[i].push(j);
                }
            }
        }
        let mut done = vec![false; n];
        let mut order = Vec::with_capacity(n);
        while order.len() < n {
            let next = (0..n)
                .find(|&i| !done[i] && ancestors[i].iter().all(|&a| done[a]))
                .or_else(|| (0..n).find(|&i| !done[i]));
            let Some(i) = next else { break };
            done[i] = true;
            order.push(i);
        }
        order
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BatchKey {
    pub paths: Vec<PathBuf>,
    pub dest: Option<PathBuf>,
    pub layout: String,
    pub scan: bool,
    pub recursive: bool,
    pub conflict: Conflict,
}

pub(crate) struct BatchState {
    fixed_layout: Option<String>,
    pub key: Option<BatchKey>,
    pub control: Option<Control>,
    pub rx: Option<mpsc::Receiver<Result<BatchPlans>>>,
    pub plans: Option<BatchPlans>,
    pub error: Option<Error>,
    pub pending: bool,
}

impl BatchState {
    pub fn new() -> Self {
        Self::with_layout(None)
    }
    fn with_layout(layout: Option<&str>) -> Self {
        Self {
            fixed_layout: layout.map(str::to_owned),
            key: None,
            control: None,
            rx: None,
            plans: None,
            error: None,
            pending: false,
        }
    }
    pub fn cancel(&mut self) {
        if let Some(c) = self.control.take() {
            c.cancel();
            c.finish(Phase::Cancelled);
        }
        self.rx = None;
        self.plans = None;
        self.error = None;
        self.pending = false;
        self.key = None;
    }
}

const LAYOUT_LABELS: [&str; 5] = [
    "batch.each",
    "batch.relative",
    "batch.merge",
    "batch.same",
    "form.smart",
];

#[cfg(feature = "integration")]
#[derive(Clone, Copy)]
pub(super) enum LaunchBatchMode {
    Here,
    Named,
    Editable,
}

#[cfg(feature = "integration")]
impl LaunchBatchMode {
    fn layout(self) -> Option<&'static str> {
        match self {
            Self::Here => Some("here"),
            Self::Named => Some("beside"),
            Self::Editable => None,
        }
    }
}

pub(crate) fn layout_names() -> [&'static str; 5] {
    LAYOUT_LABELS
}

fn byte_summary(bytes: Option<u64>) -> Argument {
    bytes.map_or(Argument::Text("form.unknown"), |n| Argument::Raw(size(n)))
}
pub(crate) const LAYOUTS: [&str; 5] = ["per-archive", "preserve", "merge", "beside", "smart"];

pub(crate) fn parse_key(
    d: &Dialog,
    paths: &[PathBuf],
    fixed_layout: Option<&str>,
) -> Result<BatchKey> {
    if matches!(d.sheet, Sheet::Batch { test: true, .. }) {
        return Ok(BatchKey {
            paths: paths.to_vec(),
            dest: None,
            layout: LAYOUTS[0].into(),
            scan: d.index("scan") == 1,
            recursive: d.index("recursive") == 1,
            conflict: Conflict::Fail,
        });
    }
    if let Some(layout) = fixed_layout {
        let conflict = POLICIES
            .get(d.index("conflict"))
            .copied()
            .ok_or_else(|| Error::option("batch.unknown_conflict"))?;
        return Ok(BatchKey {
            paths: paths.to_vec(),
            dest: None,
            layout: layout.to_owned(),
            scan: false,
            recursive: false,
            conflict,
        });
    }
    let text = d.get("path");
    if text.is_empty() {
        return Err(Error::option("batch.goal"));
    }
    let dest = normal(&resolve_input(&d.directory, text))?;
    let index = d.index("layout");
    let layout = LAYOUTS
        .get(index)
        .ok_or_else(|| Error::option("batch.unknown_layout"))?
        .to_string();
    let conflict = POLICIES
        .get(d.index("conflict"))
        .copied()
        .ok_or_else(|| Error::option("batch.unknown_conflict"))?;
    Ok(BatchKey {
        paths: paths.to_vec(),
        dest: Some(dest),
        layout,
        scan: d.index("scan") == 1,
        recursive: d.index("recursive") == 1,
        conflict,
    })
}

fn preview_plans(key: &BatchKey, edited: Option<BatchPlans>, c: &Control) -> Result<BatchPlans> {
    let mut batch = match edited {
        Some(batch) => batch,
        None => {
            let fixed = key.dest.is_none() && matches!(key.layout.as_str(), "here" | "beside");
            let core_layout = if fixed { "beside" } else { &key.layout };
            // The core uses a missing destination for tests. Fixed shell
            // layouts still need extraction operations, one per source.
            let destination = if fixed {
                Some(
                    key.paths
                        .first()
                        .and_then(|p| p.parent())
                        .ok_or_else(|| Error::option("plan.name"))?
                        .to_owned(),
                )
            } else {
                key.dest.clone()
            };
            let mut plans = taba_core::queue::batch(
                key.paths.clone(),
                destination,
                core_layout,
                key.scan,
                key.recursive,
                key.conflict,
                c,
            )?;
            if fixed {
                for plan in &mut plans {
                    let destination = if key.layout == "here" {
                        plan.source
                            .parent()
                            .ok_or_else(|| Error::option("plan.name"))?
                            .to_owned()
                    } else {
                        suggest_dest(&plan.source)
                    };
                    plan.set_destination(Some(destination));
                }
                let order: std::collections::HashMap<_, _> = key
                    .paths
                    .iter()
                    .enumerate()
                    .map(|(i, path)| (path, i))
                    .collect();
                plans.sort_by_key(|plan| {
                    std::iter::once(&plan.source)
                        .chain(&plan.members)
                        .filter_map(|path| order.get(path).copied())
                        .min()
                        .unwrap_or(usize::MAX)
                });
            }
            BatchPlans::from_core(plans)
        }
    };
    let mut mapped = std::collections::HashSet::new();
    let mut budget = Budget::default();
    for (info, plan) in batch.infos.iter_mut().zip(&batch.plans) {
        c.check()?;
        info.summary.clear();
        if !info.selected {
            continue;
        }
        budget.add_archive()?;
        budget.add_members(info.members.len(), info.bytes)?;
        if info.diagnostic.is_some() {
            continue;
        }
        // 不把口令或解密后的目录索引复制到计划中。加密头交给任务重新核对。
        let archive = match list(&info.source, None, c) {
            Ok(a) => a,
            Err(e) if e.code == Code::Cancelled => return Err(e),
            Err(e) => {
                info.diagnostic = Some(PlanNotice(if e.code == Code::PasswordRequired {
                    Error::msg(e.code, "batch.headers")
                } else {
                    e
                }));
                continue;
            }
        };
        if let Err(e) = validate_index_with_control(&archive, c) {
            if e.code == Code::Cancelled {
                return Err(e);
            }
            info.diagnostic = Some(PlanNotice(e));
            continue;
        }
        let mut collisions = 0;
        let mut total = Some(0u64);
        for e in &archive.entries {
            c.check()?;
            if !e.dir() {
                total = match (total, e.size) {
                    (Some(n), Some(s)) => n.checked_add(s),
                    _ => None,
                };
            }
        }
        if let Some(dest) = &info.dest {
            let paths = match plan.preview_mappings(&archive, c) {
                Ok(paths) => paths,
                Err(e) if e.code == Code::Cancelled => return Err(e),
                Err(e) => {
                    info.diagnostic = Some(PlanNotice(e));
                    continue;
                }
            };
            for item in paths {
                let target = dest.join(item.output);
                budget.add_target()?;
                if !mapped.insert(taba_core::key(&target.to_string_lossy()))
                    || target.symlink_metadata().is_ok()
                {
                    collisions += 1;
                }
                if info.summary.len() < 5 {
                    info.summary.push(Message::new(
                        "batch.path",
                        [("path", Argument::Raw(target.display().to_string()))],
                    ))
                }
            }
        }
        budget.add_entries(archive.entries.len() as u64, total)?;
        info.summary.insert(
            0,
            Message::new(
                "batch.summary",
                [
                    ("entries", Argument::Count("entries", archive.entries.len())),
                    ("size", byte_summary(total)),
                    ("collisions", Argument::Raw(collisions.to_string())),
                ],
            ),
        );
    }
    Ok(batch)
}

#[derive(Default)]
pub(super) struct BatchReport {
    pub report: Report,
    pub issues: Vec<Message>,
    cancelled: bool,
}
impl BatchReport {
    pub fn phase(&self) -> Phase {
        if self.cancelled {
            Phase::Cancelled
        } else if !self.issues.is_empty() || self.report.is_partial() {
            Phase::Partial
        } else {
            Phase::Completed
        }
    }

    fn merge(&mut self, r: Report) {
        let report = &mut self.report;
        report.warnings |= r.warnings;
        report.completed.extend(r.completed);
        report.created_parents.extend(r.created_parents);
        report.skipped.extend(r.skipped);
        report.renamed.extend(r.renamed);
        report.failed.extend(r.failed);
        if r.compression.is_some() {
            report.compression = r.compression;
        }
    }
}

pub(super) fn issue(path: &Path, mut error: Error) -> Message {
    let source = path.display().to_string();
    if error.path.as_ref() == Some(&source) {
        error.path = None;
    }
    let note = match error.code {
        Code::PasswordRequired | Code::WrongPassword => Some(Message::text("batch.next")),
        Code::Conflict => Some(Message::text("batch.waiting")),
        _ => None,
    };
    let mut cause = vec![Message::error(error)];
    cause.extend(note);
    Message::new(
        "batch.issue",
        [
            ("source", Argument::Raw(source)),
            ("reason", Argument::Series(cause, " · ")),
        ],
    )
}

pub(crate) fn run_plans(
    plans: &BatchPlans,
    password: Option<&str>,
    c: &Control,
) -> Result<BatchReport> {
    {
        let mut batch = BatchReport::default();
        let dests: Vec<Option<PathBuf>> = plans.plans.iter().map(|p| p.dest.clone()).collect();
        // 祖先输出先于后代执行；待密码或冲突的项只记失败并继续处理其余项，
        // 相当于让出执行槽，避免阻塞同批中互不重叠的输出。
        for index in safe_order(&dests) {
            let plan = &plans.plans[index];
            // A cancellation on a later child must not erase the inventory
            // already published by earlier children of this foreground job.
            if c.check().is_err() {
                batch.cancelled = true;
                break;
            }
            if plan.skip {
                batch.report.skipped.push(plan.source.display().to_string());
                continue;
            }
            match taba_core::queue::run(plan, password, c) {
                Ok(r) => {
                    if plan.dest.is_none() {
                        batch
                            .report
                            .completed
                            .push(plan.source.display().to_string());
                    }
                    batch.merge(r);
                }
                Err(mut error) => {
                    if let Some(report) = error.partial.take() {
                        batch.merge(*report);
                    }
                    if error.code == Code::Cancelled {
                        batch.cancelled = true;
                        break;
                    }
                    batch.issues.push(issue(&plan.source, error));
                }
            }
        }
        Ok(batch)
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn job_id(value: &serde_json::Value) -> Option<String> {
    value
        .get("job_id")
        .or_else(|| value.get("jobId"))
        .or_else(|| value.get("id"))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

impl Ui {
    pub(super) fn batch_form(&mut self, paths: Vec<PathBuf>, test: bool, directories: bool) {
        self.show_batch_form(paths, test, directories, None, None, false);
    }

    #[cfg(feature = "integration")]
    pub(super) fn integration_batch_form(
        &mut self,
        paths: Vec<PathBuf>,
        mode: LaunchBatchMode,
        destination: PathBuf,
    ) {
        self.show_batch_form(paths, false, false, mode.layout(), Some(destination), true);
    }

    fn show_batch_form(
        &mut self,
        paths: Vec<PathBuf>,
        test: bool,
        directories: bool,
        fixed_layout: Option<&str>,
        initial_dest: Option<PathBuf>,
        external: bool,
    ) {
        let mut d = Dialog::named(
            Sheet::Batch { test, paths },
            if test { "menu.tests" } else { "menu.batch" },
            &[Button::Ok, Button::Details, Button::Close],
        );
        if test {
            d.fields = Vec::new();
            if directories {
                d.fields.push(Field::check("scan", "batch.scan", true));
                d.fields
                    .push(Field::check("recursive", "batch.recurse", false));
            }
        } else if fixed_layout.is_none() {
            let dir = initial_dest.unwrap_or_else(|| self.current_dir());
            d.fields = vec![
                Field::text("path", "form.dest", dir.display().to_string()),
                Field::link("browse", Button::Browse),
                Field::choice("layout", "batch.layout", layout_names(), 0),
            ];
            if directories {
                d.fields.push(Field::check("scan", "batch.scan", true));
                d.fields
                    .push(Field::check("recursive", "batch.recurse", false));
            }
        } else {
            d.fields = Vec::new();
        }
        if !test {
            let conflict = if external {
                Conflict::Fail
            } else {
                self.prefs.conflict
            };
            d.fields.push(conflict_choice(conflict));
        }
        #[cfg(any(windows, target_os = "linux"))]
        d.fields.push(Field::check("background", "form.bg", false));
        d.fields.push(Field::password("pass", "batch.common"));
        d.binding.source = if external {
            None
        } else {
            self.browser.snapshot(false)
        };
        self.batch = Some(BatchState::with_layout(fixed_layout));
        self.push(d);
        self.refresh_batch();
    }

    pub(super) fn stop_batch(&mut self) {
        if let Some(b) = self.batch.as_mut() {
            b.cancel();
        }
        self.batch = None;
    }

    fn begin_batch_review(&mut self, key: BatchKey, edited: Option<BatchPlans>) {
        if let Some(b) = self.batch.as_mut() {
            b.cancel();
        }
        let state = self.batch.get_or_insert_with(BatchState::new);
        let control = Control::default();
        let (tx, rx) = mpsc::channel();
        let work_key = key.clone();
        let c = control.clone();
        state.key = Some(key);
        state.control = Some(control);
        state.rx = Some(rx);
        state.plans = None;
        state.error = None;
        state.pending = true;
        self.readers.latest(ReadKind::Batch, move || {
            if c.check().is_err() {
                return;
            }
            let result = preview_plans(&work_key, edited, &c);
            let _ = tx.send(result);
        });
    }

    pub(super) fn refresh_batch(&mut self) {
        let Some(d) = self.dialogs.last() else {
            return;
        };
        let Sheet::Batch { paths, .. } = &d.sheet else {
            return;
        };
        let paths = paths.clone();
        let fixed_layout = self
            .batch
            .as_ref()
            .and_then(|batch| batch.fixed_layout.as_deref());
        let parsed = parse_key(d, &paths, fixed_layout);
        let pending_key = self.batch.as_ref().and_then(|b| b.key.clone());
        match parsed {
            Ok(key) => {
                let need_start = pending_key.as_ref() != Some(&key)
                    || self
                        .batch
                        .as_ref()
                        .is_some_and(|b| b.rx.is_none() && b.plans.is_none() && b.error.is_none());
                if need_start {
                    self.begin_batch_review(key, None);
                }
            }
            Err(e) => {
                if let Some(b) = self.batch.as_mut() {
                    b.cancel();
                }
                if let Some(d) = self.dialogs.last_mut() {
                    d.set_problem(self.prefs.language.current(), Message::error(e));
                }
                return;
            }
        }
        self.render_batch_lines();
    }

    pub(super) fn render_batch_lines(&mut self) {
        use Argument::{Raw, Text};
        let lang = self.language();
        let fixed_layout = self
            .batch
            .as_ref()
            .and_then(|batch| batch.fixed_layout.as_deref())
            .map(|layout| match layout {
                "here" => "integration.here",
                "beside" => "integration.named",
                _ => "form.unknown",
            });
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        let Sheet::Batch { paths, test } = &d.sheet else {
            return;
        };
        let (count, test) = (paths.len(), *test);
        d.lines.clear();
        d.messages.clear();
        d.clear_problem();
        d.message(Message::new(
            "batch.sources",
            [("count", Raw(count.to_string()))],
        ));
        if test {
            d.message(Message::new("batch.test", []));
        } else if let Some(layout) = fixed_layout {
            d.message(Message::text(layout));
        } else {
            let layout = LAYOUT_LABELS
                .get(d.index("layout"))
                .copied()
                .unwrap_or("form.unknown");
            let conflict = POLICIES
                .get(d.index("conflict"))
                .copied()
                .unwrap_or(Conflict::Fail);
            d.message(Message::new(
                "batch.target",
                [
                    ("path", Raw(d.get("path").to_owned())),
                    ("layout", Text(layout)),
                    ("conflict", Text(conflict.label_id())),
                ],
            ));
        }
        let switch = |id| {
            Text(if d.index(id) == 1 {
                "form.on"
            } else {
                "form.off"
            })
        };
        d.message(Message::new(
            "batch.behavior",
            [
                ("scan", switch("scan")),
                ("recursive", switch("recursive")),
                (
                    "mode",
                    Text(if d.index("background") == 1 {
                        "batch.background"
                    } else {
                        "batch.foreground"
                    }),
                ),
            ],
        ));
        let Some(b) = &self.batch else { return };
        if let Some(e) = &b.error {
            d.set_problem(lang, Message::error(e.clone()));
            d.message(Message::new(
                "batch.failed",
                [("error", Argument::Error(Box::new(e.clone())))],
            ));
        } else if let Some(plans) = &b.plans {
            let infos = plans.infos();
            let volumes = infos.iter().map(|i| i.members.len()).sum::<usize>();
            let selected = infos.iter().filter(|i| i.selected).count();
            d.message(Message::new(
                "batch.selection",
                [
                    ("selected", Raw(selected.to_string())),
                    ("archives", Raw(infos.len().to_string())),
                    ("volumes", Raw(volumes.to_string())),
                ],
            ));
            for (i, info) in infos.iter().enumerate() {
                if i >= 12 {
                    d.message(Message::new(
                        "batch.more",
                        [("count", Raw((infos.len() - i).to_string()))],
                    ));
                    break;
                }
                let dest = info
                    .dest
                    .as_ref()
                    .map_or(Text("task.test_memory"), |p| Raw(p.display().to_string()));
                d.message(Message::new(
                    "batch.mapping",
                    [
                        (
                            "mark",
                            Raw(if info.selected { "[x]" } else { "[ ]" }.into()),
                        ),
                        ("source", Raw(info.source.display().to_string())),
                        ("dest", dest),
                        (
                            "size",
                            Raw(info.bytes.map(size).unwrap_or_else(|| "–".into())),
                        ),
                    ],
                ));
                if let Some(line) = info.summary.first() {
                    d.message(line.clone());
                }
                if let Some(diagnostic) = &info.diagnostic {
                    d.message(Message::new(
                        "batch.notice",
                        [("error", Argument::Error(Box::new(diagnostic.0.clone())))],
                    ));
                }
            }
        } else if b.pending || b.rx.is_some() {
            d.message(Message::new("batch.plan", []));
        }
    }

    pub(super) fn poll_batch(&mut self) {
        let Some(b) = self.batch.as_mut() else {
            return;
        };
        let reply = match b.rx.as_ref().map(|rx| rx.try_recv()) {
            None => return,
            Some(Ok(v)) => Some(v),
            Some(Err(mpsc::TryRecvError::Empty)) => None,
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                Some(Err(Error::msg(Code::Internal, "batch.worker")))
            }
        };
        let Some(result) = reply else {
            return;
        };
        if let Some(control) = b.control.take() {
            control.finish(match &result {
                Ok(_) => Phase::Completed,
                Err(e) if e.code == Code::Cancelled => Phase::Cancelled,
                Err(_) => Phase::Failed,
            });
        }
        b.rx = None;
        b.pending = false;
        match result {
            Ok(plans) => {
                b.plans = Some(plans);
                b.error = None;
            }
            Err(e) if e.code == Code::Cancelled => {
                b.plans = None;
                b.error = Some(Error::msg(Code::Cancelled, "batch.stopped"));
            }
            Err(e) => {
                b.plans = None;
                b.error = Some(e);
            }
        }
        self.dirty = true;
        if self
            .dialogs
            .last()
            .is_some_and(|d| matches!(d.sheet, Sheet::Batch { .. }))
        {
            self.render_batch_lines();
        }
    }

    pub(crate) fn batch_ready(&self) -> bool {
        self.batch
            .as_ref()
            .is_some_and(|b| b.plans.is_some() && b.rx.is_none())
    }

    pub(crate) fn batch_plans(&self) -> Option<BatchPlans> {
        let original = self.batch.as_ref()?.plans.as_ref()?;
        Some(BatchPlans {
            infos: original
                .infos
                .iter()
                .filter(|i| i.selected)
                .cloned()
                .collect(),
            plans: original
                .plans
                .iter()
                .zip(&original.infos)
                .filter(|(_, i)| i.selected)
                .map(|(p, _)| p.clone())
                .collect(),
        })
    }
    pub(super) fn batch_edit(&mut self) -> Result<()> {
        let plans = self
            .batch
            .as_ref()
            .and_then(|b| b.plans.as_ref())
            .ok_or_else(|| Error::option("form.wait_preview"))?;
        let mut d = Dialog::named(
            Sheet::BatchEdit,
            "batch.single",
            &[Button::Ok, Button::Close],
        );
        d.fields = vec![
            Field::choice(
                "member",
                "kind.archive",
                plans
                    .infos
                    .iter()
                    .enumerate()
                    .map(|(i, info)| format!("{} · {}", i + 1, info.source.display())),
                0,
            ),
            Field::check("included", "batch.enabled", true),
        ];
        if self.batch.as_ref().is_none_or(|b| b.fixed_layout.is_none())
            && plans.infos.iter().any(|i| i.dest.is_some())
        {
            d.fields.push(Field::text("path", "batch.distinct", ""));
            d.fields.push(Field::link("browse", Button::Browse));
        }
        self.push(d);
        self.populate_batch_edit();
        Ok(())
    }
    pub(super) fn populate_batch_edit(&mut self) {
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        let Some(row) = self
            .batch
            .as_ref()
            .and_then(|b| b.plans.as_ref())
            .and_then(|p| p.infos.get(d.index("member")))
        else {
            return;
        };
        d.fields[1].value = Value::Check(row.selected);
        if let Some(target) = &row.dest {
            d.set("path", target.display().to_string());
        }
        d.lines.clear();
        d.messages.clear();
        d.message(Message::new(
            "batch.inputs",
            [
                ("volumes", Argument::Raw(row.members.len().to_string())),
                ("size", byte_summary(row.bytes)),
            ],
        ));
        if let Some(diagnostic) = &row.diagnostic {
            d.message(Message::new(
                "batch.notice",
                [("error", Argument::Error(Box::new(diagnostic.0.clone())))],
            ));
        }
        for message in &row.summary {
            d.message(message.clone());
        }
        d.lines
            .extend(row.members.iter().map(|p| p.display().to_string()));
    }
    pub(super) fn apply_batch_edit(&mut self) -> Result<()> {
        let d = self.dialogs.last().unwrap();
        let state = self
            .batch
            .as_mut()
            .ok_or_else(|| Error::option("batch.unavailable_alt"))?;
        let key = state
            .key
            .as_ref()
            .ok_or_else(|| Error::option("batch.unavailable_alt"))?;
        let plans = state
            .plans
            .as_mut()
            .ok_or_else(|| Error::option("batch.unavailable_alt"))?;
        let index = d.index("member");
        let row = plans
            .infos
            .get(index)
            .ok_or_else(|| Error::option("queue.child_stale"))?;
        let selected = d.index("included") == 1;
        let dest = if state.fixed_layout.is_some() {
            row.dest.clone()
        } else if row.dest.is_some() {
            if d.get("path").is_empty() {
                return Err(Error::option("batch.enter"));
            }
            let dest = normal(&resolve_input(&d.directory, d.get("path")))?;
            if key.layout == "smart" && selected {
                if dest.parent() != key.dest.as_deref() {
                    return Err(Error::option("extract.smart_parent").at(&dest));
                }
                let candidate = taba_core::key(&dest.to_string_lossy());
                if plans.infos.iter().enumerate().any(|(other, info)| {
                    other != index
                        && info.selected
                        && info
                            .dest
                            .as_deref()
                            .is_some_and(|p| taba_core::key(&p.to_string_lossy()) == candidate)
                }) {
                    return Err(Error::conflict(&dest));
                }
            }
            Some(dest)
        } else {
            None
        };
        if row.dest != dest || row.selected != selected {
            // Preserve the source identities, include choices and exact destinations
            // from the original plan. Only recompute member mappings and conflicts.
            let key = key.clone();
            let mut edited = state.plans.take().unwrap();
            edited.plans[index].set_destination(dest.clone());
            edited.infos[index].dest = dest;
            edited.infos[index].selected = selected;
            for (info, plan) in edited.infos.iter_mut().zip(&edited.plans) {
                info.diagnostic = plan.diagnostic_info.clone().map(PlanNotice);
            }
            self.begin_batch_review(key, Some(edited));
        }
        self.pop();
        self.render_batch_lines();
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
