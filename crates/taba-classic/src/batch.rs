//! Batch extraction plans, background submission helpers and the preview form.
use crate::interaction::{POLICIES, conflict_choice};
use crate::*;

#[derive(Clone, Debug)]
pub(crate) struct PlanInfo {
    pub source: PathBuf,
    pub members: Vec<PathBuf>,
    pub selected: bool,
    pub summary: Vec<String>,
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
        let infos = plans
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
        Self { plans, infos }
    }
}

impl BatchPlans {
    pub fn infos(&self) -> &[PlanInfo] {
        &self.infos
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

pub(crate) fn layout_names() -> [&'static str; 4] {
    [
        "每个压缩包单独目录",
        "保留相对目录",
        "全部合并到目的地",
        "与原包同目录",
    ]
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
        for info in &mut batch.infos {
            c.check()?;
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
                    total = total.and_then(|n| n.checked_add(e.size?));
                }
                if let Some(dest) = &info.dest {
                    let target = dest.join(&e.path);
                    if mapped.len() >= 200_000 {
                        return Err(Error::new(Code::Limit, "批量预览超过二十万项，请分批处理"));
                    }
                    if !mapped.insert(target.clone()) || target.symlink_metadata().is_ok() {
                        collisions += 1;
                    }
                    if info.summary.len() < 5 {
                        info.summary.push(format!("→ {}", target.display()))
                    }
                }
            }
            info.summary.insert(
                0,
                format!(
                    "{} 项 · 展开 {} · 可能冲突 {collisions} 项",
                    archive.entries.len(),
                    total.map(size).unwrap_or_else(|| "未知".into())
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
        for plan in &plans.plans {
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
                    report
                        .failed
                        .push(format!("{}: {}", plan.source.display(), e.message));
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
        let Some(d) = self.dialogs.last() else {
            return;
        };
        let Sheet::Batch { paths, .. } = &d.sheet else {
            return;
        };
        let paths = paths.clone();
        let layout = d.index("layout");
        let layout_name = layout_names().get(layout).copied().unwrap_or("未知");
        let conflict = POLICIES
            .get(d.index("conflict"))
            .copied()
            .unwrap_or(Conflict::Fail);
        let scan = d.index("scan") == 1;
        let recursive = d.index("recursive") == 1;
        let background = d.index("background") == 1;
        let mut lines = vec![
            format!("来源 {} 项", paths.len()),
            format!(
                "目的地 {}   ·   布局 {}   ·   冲突 {}",
                d.get("path"),
                layout_name,
                conflict.label()
            ),
            format!(
                "扫描 {}   ·   递归 {}   ·   {}",
                if scan { "开" } else { "关" },
                if recursive { "开" } else { "关" },
                if background {
                    "后台提交"
                } else {
                    "前台执行"
                }
            ),
        ];
        if matches!(d.sheet, Sheet::Batch { test: true, .. }) {
            lines[1] = "只测试，不写出解压文件".into();
        }
        let mut error = String::new();
        if let Some(b) = self.batch.as_ref() {
            if let Some(e) = &b.error {
                error = e.clone();
                lines.push(format!("计划失败：{e}"));
            } else if let Some(plans) = &b.plans {
                let infos = plans.infos();
                lines.push(format!(
                    "选中 {}/{} 个逻辑包，共 {} 卷",
                    infos.iter().filter(|i| i.selected).count(),
                    infos.len(),
                    infos.iter().map(|i| i.members.len()).sum::<usize>()
                ));
                for (i, info) in infos.iter().enumerate() {
                    if i >= 12 {
                        lines.push(format!("… 其余 {} 项", infos.len() - i));
                        break;
                    }
                    let dest = info
                        .dest
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "（内存测试）".into());
                    let size = info.bytes.map(size).unwrap_or_else(|| "–".into());
                    lines.push(format!(
                        "{} {}  →  {}  ·  {}",
                        if info.selected { "[x]" } else { "[ ]" },
                        info.source.display(),
                        dest,
                        size
                    ));
                    if let Some(line) = info.summary.first() {
                        lines.push(line.clone());
                    }
                    if let Some(diagnostic) = &info.diagnostic {
                        lines.push(format!("  注意  {diagnostic}"));
                    }
                }
            } else if b.pending || b.rx.is_some() {
                lines.push("正在生成批处理计划…  可继续编辑目的地或取消。".into());
            }
        }
        if let Some(d) = self.dialogs.last_mut() {
            d.lines = lines;
            d.error = error;
            d.wrap_lines(self.terminal);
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
        d.lines = vec![format!(
            "共 {} 卷 · 输入 {}",
            row.members.len(),
            row.bytes.map(size).unwrap_or_else(|| "未知".into())
        )];
        if let Some(diagnostic) = &row.diagnostic {
            d.lines.push(diagnostic.clone());
        }
        d.lines.extend(row.summary.iter().cloned());
        d.lines
            .extend(row.members.iter().map(|p| p.display().to_string()));
        d.wrap_lines(self.terminal);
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
                row.summary = vec!["目的地已调整，提交前将重新检查冲突".into()];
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
