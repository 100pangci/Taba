//! Batch extraction plans, background submission helpers and the preview form.
use crate::interaction::{POLICIES, conflict_choice};
use crate::*;

#[derive(Clone, Debug)]
pub(crate) struct PlanInfo {
    pub source: PathBuf,
    pub members: Vec<PathBuf>,
    pub selected: bool,
    pub summary: Vec<Message>,
    pub dest: Option<PathBuf>,
    pub bytes: Option<u64>,
    pub diagnostic: Option<String>,
}

#[cfg(target_os = "linux")]
#[derive(Clone)]
pub(crate) struct BatchPlans {
    pub plans: Vec<taba_core::queue::Plan>,
    pub infos: Vec<PlanInfo>,
}
#[cfg(not(target_os = "linux"))]
#[derive(Clone)]
pub(crate) struct BatchPlans {
    pub infos: Vec<PlanInfo>,
}

#[cfg(target_os = "linux")]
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
                diagnostic: p.diagnostic.clone(),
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

#[cfg(target_os = "linux")]
pub(crate) use limits::*;
#[cfg(target_os = "linux")]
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
                return Err(Error::new(
                    Code::Limit,
                    format!("批次压缩包数量 {} 超过上限 {MAX_ARCHIVES}", self.archives),
                ));
            }
            Ok(())
        }
        pub(crate) fn add_members(&mut self, count: usize, bytes: Option<u64>) -> Result<()> {
            self.members = self.members.saturating_add(count);
            if self.members > MAX_MEMBERS {
                return Err(Error::new(
                    Code::Limit,
                    format!("批次分卷总数 {} 超过上限 {MAX_MEMBERS}", self.members),
                ));
            }
            if let Some(bytes) = bytes {
                self.source_bytes = self.source_bytes.saturating_add(bytes);
                if self.source_bytes > MAX_SOURCE_BYTES {
                    return Err(Error::new(
                        Code::Limit,
                        format!(
                            "批次来源总大小 {} 超过上限 {}",
                            size(self.source_bytes),
                            size(MAX_SOURCE_BYTES)
                        ),
                    ));
                }
            }
            Ok(())
        }
        pub(crate) fn add_entries(&mut self, count: u64, expanded: Option<u64>) -> Result<()> {
            self.entries = self.entries.saturating_add(count);
            if self.entries > MAX_ENTRIES {
                return Err(Error::new(
                    Code::Limit,
                    format!("批次总条目 {} 超过上限 {MAX_ENTRIES}", self.entries),
                ));
            }
            if let Some(expanded) = expanded {
                self.expanded_bytes = self.expanded_bytes.saturating_add(expanded);
                if self.expanded_bytes > MAX_EXPANDED_BYTES {
                    return Err(Error::new(
                        Code::Limit,
                        format!(
                            "批次预计展开总量 {} 超过上限 {}",
                            size(self.expanded_bytes),
                            size(MAX_EXPANDED_BYTES)
                        ),
                    ));
                }
            }
            Ok(())
        }
        pub(crate) fn add_target(&mut self) -> Result<()> {
            self.targets = self.targets.saturating_add(1);
            if self.targets > MAX_TARGETS {
                return Err(Error::new(
                    Code::Limit,
                    format!("批次输出映射超过 {MAX_TARGETS} 项，请分批处理"),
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
                info.diagnostic = Some("与前面的分卷组重复，已去重".into());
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
    pub key: Option<BatchKey>,
    pub control: Option<Control>,
    pub rx: Option<mpsc::Receiver<Result<BatchPlans>>>,
    pub plans: Option<BatchPlans>,
    pub error: Option<String>,
    pub pending: bool,
}

impl BatchState {
    pub fn new() -> Self {
        Self {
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

const LAYOUT_LABELS: [&str; 4] = ["batch.each", "batch.relative", "batch.merge", "batch.same"];
pub(crate) fn layout_names() -> [&'static str; 4] {
    LAYOUT_LABELS.map(|key| Language::Chinese.text(key))
}

fn byte_summary(bytes: Option<u64>) -> Argument {
    bytes.map_or(Argument::Text("form.unknown"), |n| Argument::Raw(size(n)))
}
pub(crate) const LAYOUTS: [&str; 4] = ["per-archive", "preserve", "merge", "beside"];

pub(crate) fn parse_key(d: &Dialog, paths: &[PathBuf]) -> Result<BatchKey> {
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
    let text = d.get("path");
    if text.is_empty() {
        return Err(Error::invalid("请填写目的地"));
    }
    let dest = normal(&resolve_input(&d.directory, text))?;
    let index = d.index("layout");
    let layout = LAYOUTS
        .get(index)
        .ok_or_else(|| Error::invalid("未知目录布局"))?
        .to_string();
    let conflict = POLICIES
        .get(d.index("conflict"))
        .copied()
        .ok_or_else(|| Error::invalid("未知冲突处理方式"))?;
    Ok(BatchKey {
        paths: paths.to_vec(),
        dest: Some(dest),
        layout,
        scan: d.index("scan") == 1,
        recursive: d.index("recursive") == 1,
        conflict,
    })
}

fn preview_plans(key: &BatchKey, c: &Control) -> Result<BatchPlans> {
    #[cfg(target_os = "linux")]
    {
        let plans = taba_core::queue::batch(
            key.paths.clone(),
            key.dest.clone(),
            &key.layout,
            key.scan,
            key.recursive,
            key.conflict,
            c,
        )?;
        let mut batch = BatchPlans::from_core(plans);
        let mut mapped = std::collections::HashSet::new();
        let mut budget = Budget::default();
        for info in &mut batch.infos {
            c.check()?;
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
                    info.diagnostic = Some(if e.code == Code::PasswordRequired {
                        "加密文件头，等待密码确认".into()
                    } else {
                        e.message
                    });
                    continue;
                }
            };
            if let Err(e) = validate_index_with_control(&archive, c) {
                if e.code == Code::Cancelled {
                    return Err(e);
                }
                info.diagnostic = Some(e.message);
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
                if let Some(dest) = &info.dest {
                    let target = dest.join(&e.path);
                    budget.add_target()?;
                    if !mapped.insert(target.clone()) || target.symlink_metadata().is_ok() {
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
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (key, c);
        Err(Error::new(Code::Unsupported, "批处理队列仅支持 Linux"))
    }
}

pub(crate) fn submit_plans(
    plans: &BatchPlans,
    key: Option<String>,
    password: Option<&str>,
) -> Result<serde_json::Value> {
    #[cfg(target_os = "linux")]
    {
        taba_core::queue::submit(plans.plans.clone(), key, password)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (plans, key, password);
        Err(Error::new(Code::Unsupported, "后台任务队列仅支持 Linux"))
    }
}

pub(crate) fn submit_create(
    output: PathBuf,
    sources: Vec<PathBuf>,
    options: &CreateOptions,
    password: Option<&str>,
) -> Result<serde_json::Value> {
    #[cfg(target_os = "linux")]
    {
        let plan = taba_core::queue::Plan::create(output, sources, options)?;
        taba_core::queue::submit(vec![plan], None, password)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (output, sources, options, password);
        Err(Error::new(Code::Unsupported, "后台任务队列仅支持 Linux"))
    }
}

pub(crate) fn submit_read(
    path: PathBuf,
    request: &ExtractRequest,
    password: Option<&str>,
) -> Result<serde_json::Value> {
    #[cfg(target_os = "linux")]
    {
        let plan = taba_core::queue::Plan::read(path, Some(request))?;
        taba_core::queue::submit(vec![plan], None, password)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, request, password);
        Err(Error::new(Code::Unsupported, "后台任务队列仅支持 Linux"))
    }
}

pub(crate) fn run_plans(plans: &BatchPlans, password: Option<&str>, c: &Control) -> Result<Report> {
    #[cfg(target_os = "linux")]
    {
        let mut report = Report::default();
        let dests: Vec<Option<PathBuf>> = plans.plans.iter().map(|p| p.dest.clone()).collect();
        // 祖先输出先于后代执行；待密码或冲突的项只记失败并继续处理其余项，
        // 相当于让出执行槽，避免阻塞同批中互不重叠的输出。
        for index in safe_order(&dests) {
            let plan = &plans.plans[index];
            c.check()?;
            if plan.skip {
                report.skipped.push(plan.source.display().to_string());
                continue;
            }
            match taba_core::queue::run(plan, password, c) {
                Ok(r) => {
                    if plan.dest.is_none() {
                        report.completed.push(plan.source.display().to_string());
                    }
                    report.warnings = report.warnings.max(r.warnings);
                    report.completed.extend(r.completed);
                    report.created_parents.extend(r.created_parents);
                    report.skipped.extend(r.skipped);
                    report.renamed.extend(r.renamed);
                    report.failed.extend(r.failed);
                    if r.compression.is_some() {
                        report.compression = r.compression;
                    }
                }
                Err(e) => {
                    if e.code == Code::Cancelled && e.partial.is_none() {
                        return Err(e);
                    }
                    if let Some(r) = e.partial {
                        report.warnings = report.warnings.max(r.warnings);
                        report.completed.extend(r.completed);
                        report.created_parents.extend(r.created_parents);
                        report.skipped.extend(r.skipped);
                        report.renamed.extend(r.renamed);
                        report.failed.extend(r.failed);
                    }
                    let note = match e.code {
                        Code::PasswordRequired | Code::WrongPassword => {
                            "需要密码，已让出继续处理其他项"
                        }
                        Code::Conflict => "存在冲突，已让出继续处理其他项",
                        _ => "",
                    };
                    let message = if note.is_empty() {
                        e.message
                    } else {
                        format!("{}（{note}）", e.message)
                    };
                    report
                        .failed
                        .push(format!("{}: {message}", plan.source.display()));
                }
            }
        }
        Ok(report)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (plans, password, c);
        Err(Error::new(Code::Unsupported, "批处理仅支持 Linux"))
    }
}

pub(crate) fn job_id(value: &serde_json::Value) -> Option<String> {
    value
        .get("job_id")
        .or_else(|| value.get("jobId"))
        .or_else(|| value.get("id"))
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

impl Ui {
    pub(super) fn batch_form(&mut self, paths: Vec<PathBuf>, test: bool) {
        let mut d = Dialog::new(
            Sheet::Batch {
                test,
                paths: paths.clone(),
            },
            if test {
                "批量测试"
            } else {
                "批量解压到"
            },
            &[Button::Ok, Button::Details, Button::Close],
        );
        let dir = self.current_dir();
        let policy = conflict_choice(self.prefs.conflict);
        d.fields = vec![
            Field::text("path", "目的地", dir.display().to_string()),
            Field::link("browse", Button::Browse),
            Field::choice("layout", "目录布局", layout_names(), 0),
            Field::check("scan", "扫描目录内容", true),
            Field::check("recursive", "递归扫描子目录", false),
            policy,
            Field::check("background", "后台提交（F8 管理）", false),
            Field::password("pass", "统一密码（可选）"),
        ];
        if test {
            d.fields
                .retain(|f| !matches!(f.id, "path" | "browse" | "layout" | "conflict"));
        }
        if !paths.iter().any(|p| p.is_dir()) {
            d.fields.retain(|f| !matches!(f.id, "scan" | "recursive"));
        }
        self.batch = Some(BatchState::new());
        self.push(d);
        self.refresh_batch();
    }

    pub(super) fn stop_batch(&mut self) {
        if let Some(b) = self.batch.as_mut() {
            b.cancel();
        }
        self.batch = None;
    }

    pub(super) fn refresh_batch(&mut self) {
        let Some(d) = self.dialogs.last() else {
            return;
        };
        let Sheet::Batch { paths, .. } = &d.sheet else {
            return;
        };
        let paths = paths.clone();
        let parsed = parse_key(d, &paths);
        let pending_key = self.batch.as_ref().and_then(|b| b.key.clone());
        match parsed {
            Ok(key) => {
                let need_start = pending_key.as_ref() != Some(&key)
                    || self
                        .batch
                        .as_ref()
                        .is_some_and(|b| b.rx.is_none() && b.plans.is_none() && b.error.is_none());
                if need_start {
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
                    self.readers.push(std::thread::spawn(move || {
                        let result = preview_plans(&work_key, &c);
                        let _ = tx.send(result);
                    }));
                }
            }
            Err(e) => {
                if let Some(b) = self.batch.as_mut() {
                    b.cancel();
                }
                if let Some(d) = self.dialogs.last_mut() {
                    d.error = e.message;
                }
                return;
            }
        }
        self.render_batch_lines();
    }

    pub(super) fn render_batch_lines(&mut self) {
        use Argument::{Diagnostic, Raw, Text};
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        let Sheet::Batch { paths, test } = &d.sheet else {
            return;
        };
        let (count, test) = (paths.len(), *test);
        d.lines.clear();
        d.messages.clear();
        d.error.clear();
        d.message(Message::new(
            "batch.sources",
            [("count", Raw(count.to_string()))],
        ));
        if test {
            d.message(Message::new("batch.test", []));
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
            d.error.clone_from(e);
            d.message(Message::new(
                "batch.failed",
                [("error", Diagnostic(e.clone()))],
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
                        [("error", Diagnostic(diagnostic.clone()))],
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
            Some(Err(mpsc::TryRecvError::Disconnected)) => Some(Err(Error::new(
                Code::Internal,
                "批处理计划工作线程意外退出",
            ))),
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
                b.error = Some("批处理计划已取消".into());
            }
            Err(e) => {
                b.plans = None;
                b.error = Some(e.message);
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
            #[cfg(target_os = "linux")]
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
            .ok_or_else(|| Error::invalid("请等待预览完成"))?;
        let mut d = Dialog::new(
            Sheet::BatchEdit,
            "逐包调整 · 每次确定保存当前项",
            &[Button::Ok, Button::Close],
        );
        d.fields = vec![
            Field::choice(
                "member",
                "压缩包",
                plans
                    .infos
                    .iter()
                    .enumerate()
                    .map(|(i, info)| format!("{} · {}", i + 1, info.source.display())),
                0,
            ),
            Field::check("included", "处理该压缩包", true),
        ];
        if plans.infos.iter().any(|i| i.dest.is_some()) {
            d.fields.push(Field::text("path", "单独目的地", ""));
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
                [("error", Argument::Diagnostic(diagnostic.clone()))],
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
        let plans = self
            .batch
            .as_mut()
            .and_then(|b| b.plans.as_mut())
            .ok_or_else(|| Error::invalid("批量计划不可用"))?;
        let index = d.index("member");
        let row = plans
            .infos
            .get_mut(index)
            .ok_or_else(|| Error::invalid("该子项已失效"))?;
        if row.dest.is_some() {
            if d.get("path").is_empty() {
                return Err(Error::invalid("请填写单独目的地"));
            }
            let dest = normal(&resolve_input(&d.directory, d.get("path")))?;
            if row.dest.as_ref() != Some(&dest) {
                row.dest = Some(dest);
                row.summary = vec![Message::new("task.mapping_changed", [])];
                #[cfg(target_os = "linux")]
                {
                    plans.plans[index].dest.clone_from(&row.dest);
                }
            }
        }
        row.selected = d.index("included") == 1;
        self.pop();
        self.render_batch_lines();
        Ok(())
    }
}
