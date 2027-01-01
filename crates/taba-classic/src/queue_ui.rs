//! Background job manager (F8). Reads the persistent job service on
//! every open and while the manager stays visible, so a restarted front end
//! reconnects to existing jobs instead of keeping a stale local table.
use crate::*;
use serde_json::Value as Json;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug, Default)]
pub(crate) struct QueueChild {
    pub id: String,
    pub source: PathBuf,
    pub dest: Option<PathBuf>,
    pub status: String,
    pub request_id: Option<String>,
    pub error: Option<String>,
    pub result: Option<Json>,
    pub review: Vec<String>,
    pub verification: Option<(u64, u64, bool)>,
    pub stage: Option<String>,
    pub phase: Option<String>,
    pub stage_id: Option<String>,
    pub phase_id: Option<String>,
    pub item: String,
    pub item_done: Option<u64>,
    pub item_total: Option<u64>,
    pub remaining: Option<u64>,
    pub ratio: Option<f64>,
    pub retryable: bool,
    pub pause_blocked: bool,
    pub bytes: Option<u64>,
    pub pause_reason: Option<&'static str>,
    pub done: Option<u64>,
    pub total: Option<u64>,
    pub rate: Option<f64>,
    pub elapsed: Option<u64>,
    pub collision: Option<Json>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct QueueJob {
    pub job_id: String,
    pub request_id: Option<String>,
    pub attempt: u32,
    pub created: u64,
    pub status: String,
    pub recovery: Option<String>,
    pub restored: bool,
    pub children: Vec<QueueChild>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct QueueCompletion {
    pub job_id: String,
    pub action: String,
    pub seconds: u64,
    pub remaining: Option<u64>,
    pub state: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct QueueDashboard {
    pub jobs: Vec<QueueJob>,
    pub parallelism: usize,
    pub invalid_records: usize,
    pub completion: Option<QueueCompletion>,
}

#[derive(Clone, Debug)]
pub(crate) struct QueueRow {
    pub job_id: String,
    pub child_id: Option<String>,
    pub child_index: Option<usize>,
    pub retryable: bool,
    pub pause_blocked: bool,
    pub status: String,
    pub request_id: Option<String>,
    pub source: Option<PathBuf>,
    pub dest: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum QueueSort {
    #[default]
    Time,
    Status,
    Size,
}

fn path_value(v: Option<&Json>) -> Option<PathBuf> {
    v.and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}
fn str_value(v: Option<&Json>) -> Option<String> {
    v.and_then(Json::as_str).map(str::to_owned)
}
fn u64_value(v: Option<&Json>) -> Option<u64> {
    v.and_then(Json::as_u64)
}
fn id_string(v: Option<&Json>) -> Option<String> {
    let v = v?;
    if let Some(s) = v.as_str() {
        Some(s.to_owned())
    } else {
        v.as_u64().map(|n| n.to_string())
    }
}

impl QueueChild {
    fn from_json(v: &Json) -> Option<Self> {
        let id = id_string(v.get("id"))?;
        let source = path_value(v.get("source")).unwrap_or_default();
        let dest = path_value(v.get("dest"));
        let status = str_value(v.get("status")).unwrap_or_default();
        Some(Self {
            id,
            verification: match v.get("verification") {
                None => None,
                Some(check) => Some((
                    check["confirmed"].as_u64()?,
                    check["unresolved"].as_u64()?,
                    check["incomplete"].as_bool()?,
                )),
            },
            source,
            dest,
            status,
            request_id: str_value(v.get("request_id")),
            error: str_value(v.get("error")),
            result: v.get("result").filter(|r| !r.is_null()).cloned(),
            review: match v.get("review") {
                None => Vec::new(),
                Some(items) => items
                    .as_array()?
                    .iter()
                    .map(|value| value.as_str().map(taba_core::safe_text))
                    .collect::<Option<Vec<_>>>()?,
            },
            stage: str_value(v.get("stage")),
            phase: str_value(v.get("phase")),
            stage_id: str_value(v.get("stage_id")),
            phase_id: str_value(v.get("phase_id")),
            item: str_value(v.get("item")).unwrap_or_default(),
            item_done: u64_value(v.get("item_done")),
            item_total: u64_value(v.get("item_total")),
            remaining: u64_value(v.get("remaining")),
            ratio: v.get("ratio").and_then(Json::as_f64),
            retryable: v.get("retryable").and_then(Json::as_bool).unwrap_or(false),
            pause_blocked: v
                .get("pause_blocked")
                .and_then(Json::as_bool)
                .unwrap_or(false),
            pause_reason: match v.get("pause_reason").and_then(Json::as_str) {
                Some("runner.pause") => Some("runner.pause"),
                _ => None,
            },
            bytes: u64_value(v.get("bytes")),
            done: u64_value(v.get("done")),
            total: u64_value(v.get("total")),
            rate: v.get("rate").and_then(Json::as_f64),
            elapsed: u64_value(v.get("elapsed")),
            collision: v.get("collision").filter(|r| !r.is_null()).cloned(),
        })
    }
}

impl QueueJob {
    fn from_json(v: &Json) -> Option<Self> {
        let job_id = str_value(v.get("job_id"))?;
        let children = v
            .get("children")?
            .as_array()?
            .iter()
            .map(QueueChild::from_json)
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            job_id,
            request_id: str_value(v.get("request_id")),
            attempt: u64_value(v.get("attempt")).unwrap_or(1) as u32,
            created: u64_value(v.get("created")).unwrap_or(0),
            status: str_value(v.get("status")).unwrap_or_default(),
            recovery: str_value(v.get("recovery")),
            restored: v.get("restored").and_then(Json::as_bool).unwrap_or(false),
            children,
        })
    }
}

impl QueueDashboard {
    pub(super) fn from_json(v: &Json) -> Result<Self> {
        let rows = v
            .get("jobs")
            .and_then(Json::as_array)
            .ok_or_else(|| Error::msg(Code::Internal, "queue.invalid"))?;
        let parallelism = v
            .get("parallelism")
            .and_then(Json::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=8).contains(n))
            .ok_or_else(|| Error::msg(Code::Internal, "queue.invalid"))?;
        let completion = v
            .get("completion")
            .filter(|value| !value.is_null())
            .and_then(|value| {
                Some(QueueCompletion {
                    job_id: str_value(value.get("job_id"))?,
                    action: str_value(value.get("action"))?,
                    seconds: u64_value(value.get("seconds"))?,
                    remaining: u64_value(value.get("remaining")),
                    state: str_value(value.get("state"))?,
                })
            });
        Ok(Self {
            jobs: rows
                .iter()
                .map(QueueJob::from_json)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| Error::msg(Code::Internal, "queue.invalid"))?,
            parallelism,
            invalid_records: v
                .get("invalid_records")
                .and_then(Json::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0),
            completion,
        })
    }
}

fn status_id(status: &str) -> &'static str {
    match status {
        "queued" => "task.queued",
        "running" => "task.running",
        "password" => "phase.password",
        "conflict" => "task.conflict",
        "completed" => "task.done",
        "cancelled" => "phase.stopped",
        "failed" => "phase.error",
        "interrupted" => "task.interrupted",
        "partial" => "phase.partial",
        "pausing" => "task.pausing",
        "paused" => "phase.paused",
        "waiting" => "task.wait",
        _ => "form.unknown",
    }
}
fn pending(status: &str) -> bool {
    matches!(
        status,
        "queued" | "running" | "password" | "conflict" | "pausing" | "paused"
    )
}
fn recovery_id(recovery: &str) -> &'static str {
    match recovery {
        "worker_lost" => "queue.recovery.worker_lost",
        "reboot" => "queue.recovery.reboot",
        "unknown" => "queue.recovery.unknown",
        _ => "queue.recovery.unknown",
    }
}
fn queue_sort_id(sort: QueueSort) -> &'static str {
    match sort {
        QueueSort::Time => "queue.sort_time",
        QueueSort::Status => "queue.sort_status",
        QueueSort::Size => "queue.sort_size",
    }
}

fn completion_action_id(action: &str) -> &'static str {
    match action {
        "notify" => "queue.action.notify",
        "poweroff" => "queue.action.poweroff",
        "hibernate" => "queue.action.hibernate",
        _ => "queue.action.unknown",
    }
}

fn completion_state_id(state: &str) -> &'static str {
    match state {
        "armed" => "queue.state.armed",
        "countdown" => "queue.state.countdown",
        "cancelled" => "queue.state.cancelled",
        "done" => "task.done",
        "failed" => "queue.state.failed",
        _ => "queue.state.unknown",
    }
}

fn arm_action(index: usize) -> Option<&'static str> {
    match index {
        1 => Some("notify"),
        2 => Some("poweroff"),
        3 => Some("hibernate"),
        _ => None,
    }
}

fn update_action_menu(dialog: &mut Dialog, completion: Option<&QueueCompletion>) {
    let focus = dialog.button();
    dialog.lines.clear();
    dialog.messages.clear();
    dialog.buttons.retain(|b| *b != Button::Later);
    if let Some(completion) = completion {
        dialog.message(completion_message(completion));
        if matches!(completion.state.as_str(), "armed" | "countdown") {
            // Leave Close at the end. Never move keyboard focus onto a
            // different command just because the countdown has changed.
            dialog
                .buttons
                .insert(dialog.buttons.len() - 1, Button::Later);
        }
    }
    if let Some(button) = focus {
        dialog.focus_button(if dialog.buttons.contains(&button) {
            button
        } else {
            Button::Close
        });
    }
}

fn completion_message(completion: &QueueCompletion) -> Message {
    match (completion.state.as_str(), completion.remaining) {
        ("countdown", Some(seconds)) => Message::new(
            "queue.completion_countdown",
            [
                (
                    "action",
                    Argument::Text(completion_action_id(&completion.action)),
                ),
                ("seconds", Argument::Raw(seconds.to_string())),
            ],
        ),
        ("armed", _) => Message::new(
            "queue.completion_armed",
            [(
                "action",
                Argument::Text(completion_action_id(&completion.action)),
            )],
        ),
        _ => Message::new(
            "queue.completion_status",
            [
                (
                    "action",
                    Argument::Text(completion_action_id(&completion.action)),
                ),
                (
                    "state",
                    Argument::Text(completion_state_id(&completion.state)),
                ),
            ],
        ),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum QueueKeyAction {
    History,
    Manager,
    Sort,
    Actions,
    TogglePause,
    Enter(Button),
    TaskAction(Button),
}

fn queue_key_action(
    key: &str,
    manager_open: bool,
    focused_button: Option<Button>,
) -> Option<QueueKeyAction> {
    if manager_open {
        match key {
            "m" => Some(QueueKeyAction::History),
            "escape" => Some(QueueKeyAction::Enter(Button::Ok)),
            "enter" => Some(QueueKeyAction::Enter(
                focused_button.unwrap_or(Button::Details),
            )),
            "r" => Some(QueueKeyAction::TaskAction(Button::Refresh)),
            "s" => Some(QueueKeyAction::Sort),
            "a" => Some(QueueKeyAction::Actions),
            "space" => Some(QueueKeyAction::TogglePause),
            "c" => Some(QueueKeyAction::TaskAction(Button::Cancel)),
            "t" => Some(QueueKeyAction::TaskAction(Button::Retry)),
            "p" => Some(QueueKeyAction::TaskAction(Button::Password)),
            "v" => Some(QueueKeyAction::TaskAction(Button::Resolve)),
            _ => None,
        }
    } else {
        match key {
            "m" => Some(QueueKeyAction::Manager),
            "enter" => focused_button.map(QueueKeyAction::Enter),
            _ => None,
        }
    }
}

fn fetch_dashboard() -> Result<QueueDashboard> {
    #[cfg(any(target_os = "linux", windows))]
    {
        QueueDashboard::from_json(&queue::jobs_interactive("dashboard", "", "", "", None)?)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        Err(Error::msg(Code::Unsupported, "queue.linux"))
    }
}

fn job_summary(job: &QueueJob, lang: Language) -> String {
    let mut s = lang.format(
        "queue.job",
        &[
            ("id", &job.job_id),
            ("status", lang.text(status_id(&job.status))),
            ("attempt", &job.attempt.max(1).to_string()),
        ],
    );
    if let Some(req) = &job.request_id {
        s.push_str(&format!(
            "  ·  {} {}",
            lang.text("queue.request"),
            short(req)
        ));
    }
    s.push_str(&format!(
        "  ·  {}",
        lang.count("entries", job.children.len())
    ));
    s
}
fn short(s: &str) -> String {
    if s.chars().count() > 12 {
        format!("{}…", s.chars().take(8).collect::<String>())
    } else {
        s.to_owned()
    }
}
fn fmt_bytes(n: u64) -> String {
    size(n)
}
impl QueueJob {
    /// The worker pauses a job, leaving the current item in "running" and
    /// later items in "queued". Keep stored statuses intact, including
    /// password and conflict requests which are still actionable.
    fn item_status<'a>(&'a self, child: &'a QueueChild) -> &'a str {
        match (self.status.as_str(), child.status.as_str()) {
            (s @ ("paused" | "pausing"), "running" | "queued") => s,
            (_, s) => s,
        }
    }
}
fn detail_progress_messages(child: &QueueChild) -> Vec<Message> {
    let mut messages = Vec::new();
    if !child.item.is_empty() {
        messages.push(Message::new(
            "queue.current_item",
            [("item", Argument::Raw(child.item.clone()))],
        ));
    }
    if let Some(done) = child.item_done {
        let progress = if let Some(total) = child
            .item_total
            .filter(|total| *total >= done && *total > 0)
        {
            Message::new(
                "queue.item_progress",
                [
                    ("done", Argument::Raw(size(done))),
                    ("total", Argument::Raw(size(total))),
                ],
            )
        } else {
            Message::new(
                "queue.item_unknown_total",
                [("done", Argument::Raw(size(done)))],
            )
        };
        messages.push(Message::new(
            "queue.item",
            [("progress", Argument::Series(vec![progress], ""))],
        ));
    }
    if let Some(seconds) = child.remaining {
        messages.push(Message::new(
            "queue.eta",
            [("seconds", Argument::Raw(seconds.max(1).to_string()))],
        ));
    }
    if let Some(ratio) = child.ratio {
        messages.push(Message::new(
            "queue.ratio",
            [("ratio", Argument::Raw(format!("{ratio:.1}%")))],
        ));
    }
    messages
}

fn child_summary(job: &QueueJob, child: &QueueChild, lang: Language) -> String {
    let dest = child
        .dest
        .as_ref()
        .map(|p| format!(" → {}", p.display()))
        .unwrap_or_else(|| format!("  ·  {}", lang.text("cmd.Test")));
    let mut s = format!(
        "    [{}] {}",
        child.id,
        lang.text(status_id(job.item_status(child))),
    );
    if !child.review.is_empty() {
        s.push_str(&format!(
            "  ·  {} {}",
            lang.text("queue.review"),
            child.review.len()
        ));
    }
    if matches!(child.status.as_str(), "running" | "paused" | "pausing") {
        if let (Some(done), Some(total)) = (child.done, child.total)
            && total > 0
        {
            s.push_str(&format!(
                "  ·  {:.1}%  {} / {}",
                done as f64 * 100.0 / total as f64,
                fmt_bytes(done),
                fmt_bytes(total)
            ));
        } else if let Some(bytes) = child.bytes.filter(|b| *b > 0) {
            s.push_str(&format!("  ·  {}", fmt_bytes(bytes)));
        }
        for message in detail_progress_messages(child) {
            s.push_str("  ·  ");
            s.push_str(&message.render(lang));
        }
        if let Some(stage) = &child.stage_id {
            s.push_str(&format!("  ·  {}", lang.text(stage)));
        } else if let Some(stage) = &child.stage {
            s.push_str(&format!("  ·  {}", lang.history_label(stage)));
        }
    }
    s.push_str(&format!("  {}{dest}", child.source.display()));
    if let Some(err) = &child.error {
        s.push_str(&format!("  ·  {}", lang.history_diagnostic(err)));
    }
    if let Some(result) = &child.result
        && let Some(obj) = result.as_object()
    {
        let completed = obj.get("completed").and_then(Json::as_u64).unwrap_or(0);
        let failed = obj.get("failed").and_then(Json::as_u64).unwrap_or(0);
        let skipped = obj.get("skipped").and_then(Json::as_u64).unwrap_or(0);
        s.push_str("  ·  ");
        s.push_str(&lang.format(
            "queue.summary",
            &[
                ("done", &completed.to_string()),
                ("failed", &failed.to_string()),
                ("skipped", &skipped.to_string()),
            ],
        ));
    }
    if child.status == "password" && child.request_id.is_some() {
        s.push_str("  ·  ");
        s.push_str(lang.text("queue.choose_password"));
    }
    if child.status == "conflict" && child.request_id.is_some() {
        s.push_str("  ·  ");
        s.push_str(lang.text("queue.choose_conflict"));
    }
    if child.pause_blocked {
        s.push_str("  ·  ");
        s.push_str(lang.text(child.pause_reason.unwrap_or("queue.pause_blocked")));
    }
    s
}

fn build_rows(jobs: &[QueueJob], sort: QueueSort, lang: Language) -> (Vec<String>, Vec<QueueRow>) {
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    let mut jobs = jobs.iter().collect::<Vec<_>>();
    match sort {
        QueueSort::Time => jobs.sort_by_key(|a| std::cmp::Reverse(a.created)),
        QueueSort::Status => jobs.sort_by(|a, b| {
            a.status
                .cmp(&b.status)
                .then_with(|| b.created.cmp(&a.created))
        }),
        QueueSort::Size => jobs.sort_by(|a, b| {
            let size = |job: &QueueJob| {
                job.children
                    .iter()
                    .map(|child| child.bytes.unwrap_or(0))
                    .fold(0, u64::saturating_add)
            };
            size(b)
                .cmp(&size(a))
                .then_with(|| b.created.cmp(&a.created))
        }),
    }
    for job in jobs {
        lines.push(clip(&job_summary(job, lang), 76));
        rows.push(QueueRow {
            job_id: job.job_id.clone(),
            child_id: None,
            child_index: None,
            retryable: job
                .children
                .iter()
                .any(|i| i.retryable && i.status != "cancelled")
                && !job
                    .children
                    .iter()
                    .any(|i| matches!(i.status.as_str(), "failed" | "interrupted") && !i.retryable),
            pause_blocked: job.children.iter().any(|item| item.pause_blocked),
            status: job.status.clone(),
            request_id: None,
            source: None,
            dest: None,
        });
        for (index, child) in job.children.iter().enumerate() {
            lines.push(clip(&child_summary(job, child, lang), 76));
            rows.push(QueueRow {
                job_id: job.job_id.clone(),
                child_id: Some(child.id.clone()),
                child_index: Some(index),
                retryable: child.retryable,
                pause_blocked: child.pause_blocked,
                status: job.item_status(child).to_owned(),
                request_id: child.request_id.clone(),
                source: Some(child.source.clone()),
                dest: child.dest.clone(),
            });
        }
    }
    (lines, rows)
}

/// Keep one list entry on one row. Wrapping would break the mapping between a
/// visible line and the job or child it represents.
fn clip(text: &str, cells: usize) -> String {
    if text.width() <= cells {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for g in text.graphemes(true) {
        let w = g.width();
        if used + w > cells.saturating_sub(1) {
            break;
        }
        out.push_str(g);
        used += w;
    }
    out.push('…');
    out
}

pub(super) struct QueueRead {
    token: u64,
    initial: bool,
    retry: Option<(String, String)>,
    rx: mpsc::Receiver<Result<QueueDashboard>>,
}

pub(super) struct QueueExportRead {
    token: u64,
    path: PathBuf,
    rx: mpsc::Receiver<Result<usize>>,
}

impl Ui {
    fn queue_token(&self) -> Option<u64> {
        self.dialogs
            .iter()
            .rev()
            .find(|d| matches!(d.sheet, Sheet::Tasks))
            .map(|d| d.token)
    }

    pub(super) fn queue_fetch(&mut self) {
        if !cfg!(any(target_os = "linux", windows))
            || self.queue_read.is_some()
            || self.queue_write.is_some()
        {
            return;
        }
        let Some(token) = self.queue_token() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let initial = !self.queue_manager_open;
        self.queue_read = Some(QueueRead {
            token,
            initial,
            rx,
            retry: None,
        });
        self.readers.track(std::thread::spawn(move || {
            #[cfg(any(target_os = "linux", windows))]
            if initial {
                let _ = tx.send(queue::has_records().and_then(|present| {
                    if present {
                        fetch_dashboard()
                    } else {
                        Ok(QueueDashboard::default())
                    }
                }));
                return;
            }
            let _ = tx.send(fetch_dashboard());
        }));
    }

    pub(super) fn queue_do(
        &mut self,
        action: &str,
        id: &str,
        request: &str,
        answer: &str,
        password: Option<&str>,
    ) -> Result<()> {
        #[cfg(any(target_os = "linux", windows))]
        {
            if self.queue_write.is_some() {
                return Err(Error::option("error.busy"));
            }
            let token = self
                .queue_token()
                .ok_or_else(|| Error::option("queue.removed"))?;
            let (tx, rx) = mpsc::channel();
            let retry = (action == "retry" && request.is_empty())
                .then(|| (id.to_owned(), answer.to_owned()));
            let (action, id, request, answer) = (
                action.to_owned(),
                id.to_owned(),
                request.to_owned(),
                answer.to_owned(),
            );
            let password = password.map(|s| Secret::new(s.to_owned()));
            self.queue_started = true;
            self.queue_write = Some(QueueRead {
                token,
                initial: false,
                retry,
                rx,
            });
            self.readers.track(std::thread::spawn(move || {
                let result = queue::jobs_interactive(
                    &action,
                    &id,
                    &request,
                    &answer,
                    password.as_ref().map(|p| p.as_str()),
                )
                .and_then(|_| fetch_dashboard());
                let _ = tx.send(result);
            }));
            Ok(())
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (action, id, request, answer, password);
            Err(Error::msg(Code::Unsupported, "queue.linux"))
        }
    }

    fn receive_queue(&mut self) {
        let writing = self.queue_write.is_some();
        let Some(job) = self.queue_write.as_ref().or(self.queue_read.as_ref()) else {
            return;
        };
        let result = match job.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(Error::msg(Code::Internal, "task.worker_error")),
        };
        let token = job.token;
        let initial = job.initial;
        let retry = job.retry.clone();
        if writing {
            self.queue_write = None;
            // An older poll must never undo a just-completed action.
            self.queue_read = None;
        } else {
            self.queue_read = None;
        }
        if self.queue_token() != Some(token) {
            if self.queue_token().is_some() {
                self.queue_fetch();
            }
            if writing && let Err(e) = result {
                self.message = self.language().diagnostic(&e);
                self.dirty = true;
            }
            return;
        }
        match result {
            Ok(dashboard) => {
                self.queue_started = !dashboard.jobs.is_empty() || dashboard.invalid_records > 0;
                self.queue_jobs = dashboard.jobs;
                if dashboard.parallelism > 0 {
                    self.queue_parallelism = dashboard.parallelism;
                }
                self.queue_invalid_records = dashboard.invalid_records;
                self.queue_completion = dashboard.completion;
                self.queue_error = None;
            }
            Err(e) => {
                self.queue_error = Some(e.clone());
                if e.code == Code::Changed
                    && let Some((job, child)) = retry
                    && self.dialogs.last().is_some_and(|d| d.token == token)
                {
                    let mut d = Dialog::named(
                        Sheet::QueueRetry {
                            job: job.clone(),
                            child,
                        },
                        "queue.retry",
                        &[Button::Close, Button::Confirm],
                    );
                    d.message(Message::error(e));
                    d.message(Message::new("display.task", [("job", Argument::Raw(job))]));
                    d.message(Message::text("queue.retry_note"));
                    self.push(d);
                }
            }
        }
        if initial
            && !self.queue_manager_open
            && (self.queue_started || self.queue_error.is_some())
            && self
                .dialogs
                .last()
                .is_some_and(|d| d.token == token && d.chosen == 0)
        {
            self.queue_show_manager();
        } else if self.queue_manager_open {
            self.queue_sync_dialog();
        }
    }

    pub(super) fn queue_sync_dialog(&mut self) {
        if !self.queue_manager_open {
            return;
        }
        let lang = self.prefs.language.current();
        // A language change may occur above the task list. Rebuild the child
        // summaries of that specific job without touching its stored data.
        for view in &mut self.dialogs {
            if matches!(view.sheet, Sheet::QueueActions { .. }) {
                update_action_menu(view, self.queue_completion.as_ref());
            }
            if let Some((id, start)) = &view.queue_children
                && let Some(job) = self.queue_jobs.iter().find(|j| &j.job_id == id)
            {
                view.lines.truncate(*start);
                view.lines.extend(
                    job.children
                        .iter()
                        .map(|child| child_summary(job, child, lang)),
                );
            }
        }
        let Some(d) = self
            .dialogs
            .iter_mut()
            .rev()
            .find(|d| matches!(d.sheet, Sheet::Tasks))
        else {
            self.queue_manager_open = false;
            self.queue_rows.clear();
            return;
        };
        let old_completion_offset = d.scroll_first();
        let (mut lines, rows) = build_rows(&self.queue_jobs, self.queue_sort, lang);
        if lines.is_empty() {
            lines.push(lang.text("task.none").into());
        }
        lines.push(lang.format(
            "queue.dashboard_summary",
            &[
                ("parallelism", &self.queue_parallelism.to_string()),
                ("sort", lang.text(queue_sort_id(self.queue_sort))),
            ],
        ));
        if self.queue_invalid_records > 0 {
            lines.push(lang.format(
                "queue.invalid_records",
                &[("count", &self.queue_invalid_records.to_string())],
            ));
        }
        let completion_message = self.queue_completion.as_ref().map(completion_message);
        let completion_offset = usize::from(completion_message.is_some());
        if let Some(message) = &completion_message {
            lines.insert(0, message.render(lang));
        }
        let count = rows.len();
        d.queue_range = Some(completion_offset..completion_offset + count);
        // 其他客户端提交任务时，按任务与子项标识保持选区，避免取消错误的任务。
        let chosen = self
            .queue_rows
            .get(
                d.chosen
                    .checked_sub(old_completion_offset)
                    .unwrap_or(usize::MAX),
            )
            .and_then(|old| {
                rows.iter()
                    .position(|r| r.job_id == old.job_id && r.child_id == old.child_id)
            })
            .map(|index| index + completion_offset)
            .unwrap_or_else(|| {
                if count == 0 {
                    completion_offset.min(lines.len().saturating_sub(1))
                } else {
                    completion_offset + d.chosen.saturating_sub(completion_offset).min(count - 1)
                }
            });
        self.queue_rows = rows;
        let focus_button = d.button();
        d.lines = lines;
        d.messages.clear();
        if let Some(message) = completion_message {
            d.messages.push((0, message));
        }
        d.chosen = chosen;
        d.top = d.top.min(d.lines.len().saturating_sub(1));
        if let Some(b) = focus_button {
            d.focus_button(b);
        }
        if let Some(e) = self.queue_error.clone() {
            d.set_problem(lang, Message::error(e));
        } else {
            d.clear_problem();
        }
        self.dirty = true;
    }

    pub(super) fn queue_open_tasks(&mut self) {
        self.push(Dialog::named(Sheet::Tasks, "cmd.Tasks", &[Button::Ok]));
        if self.queue_started || !self.queue_jobs.is_empty() {
            self.queue_show_manager();
        } else {
            self.queue_show_history();
        }
        self.queue_fetch();
    }

    pub(super) fn queue_open_manager(&mut self) {
        self.queue_show_manager();
        self.queue_fetch();
    }

    fn queue_show_manager(&mut self) {
        let Some(d) = self
            .dialogs
            .iter_mut()
            .rev()
            .find(|d| matches!(d.sheet, Sheet::Tasks))
        else {
            return;
        };
        self.queue_manager_open = true;
        self.queue_rows.clear();
        d.title(self.prefs.bindings.hint("queue.manager"));
        d.lines.clear();
        d.messages.clear();
        d.buttons = vec![
            Button::Refresh,
            Button::Details,
            Button::ViewOptions,
            Button::Advanced,
            Button::Ok,
        ];
        d.chosen = 0;
        d.top = 0;
        d.focus_button(Button::Details);
        self.queue_sync_dialog();
        self.queue_tick = Some(Instant::now());
    }

    fn queue_show_history(&mut self) {
        // An outstanding initial probe must not undo an explicit return to history.
        if let Some(read) = &mut self.queue_read {
            read.initial = false;
        }
        self.queue_manager_open = false;
        self.queue_rows.clear();
        self.queue_tick = None;
        let Some(d) = self
            .dialogs
            .iter_mut()
            .rev()
            .find(|d| matches!(d.sheet, Sheet::Tasks))
        else {
            return;
        };
        d.title(Message::text("cmd.Tasks"));
        d.queue_range = None;
        d.lines.clear();
        d.messages.clear();
        d.buttons = vec![Button::Ok, Button::Advanced];
        if self.history.is_empty() {
            d.message(Message::text("form.empty"));
        } else {
            d.buttons.insert(1, Button::Details);
            for task in self.history.iter().rev() {
                d.message(Message::value(Argument::Series(
                    task.iter().take(2).cloned().collect(),
                    "  ·  ",
                )));
            }
        }
        d.chosen = 0;
        d.top = 0;
        d.focus_button(Button::Ok);
        d.clear_problem();
        self.dirty = true;
    }

    pub(super) fn queue_selected(&self) -> Option<QueueRow> {
        let d = self
            .dialogs
            .iter()
            .rev()
            .find(|d| matches!(d.sheet, Sheet::Tasks))?;
        if !matches!(d.sheet, Sheet::Tasks) || !self.queue_manager_open {
            return None;
        }
        let index = d
            .chosen
            .checked_sub(usize::from(self.queue_completion.is_some()))?;
        self.queue_rows.get(index).cloned()
    }

    fn queue_open_actions(&mut self) {
        let selected = self.queue_selected();
        let mut buttons = vec![Button::Advanced, Button::Inspect];
        if let Some(row) = &selected {
            if row.child_id.is_none()
                && self.queue_jobs.iter().any(|job| {
                    job.job_id == row.job_id
                        && !job.restored
                        && matches!(job.status.as_str(), "running" | "queued")
                })
            {
                buttons.push(Button::Reopen);
            }
            if row.child_id.is_none()
                && self.queue_jobs.iter().any(|job| {
                    job.job_id == row.job_id
                        && job.children.iter().any(|child| {
                            matches!(
                                child.status.as_str(),
                                "failed" | "interrupted" | "cancelled" | "partial" | "skipped"
                            )
                        })
                })
            {
                buttons.push(Button::SaveCopy);
            }
            if !row.pause_blocked && matches!(row.status.as_str(), "running" | "queued") {
                buttons.push(Button::Pause);
            }
            if matches!(row.status.as_str(), "paused" | "pausing") {
                buttons.push(Button::Resume);
            }
            if pending(&row.status) {
                buttons.push(Button::Cancel);
            }
            if row.retryable {
                buttons.push(Button::Retry);
            }
            if row.status == "password" && row.request_id.is_some() {
                buttons.push(Button::Password);
            }
            if row.status == "conflict" && row.request_id.is_some() {
                buttons.push(Button::Resolve);
            }
            buttons.push(Button::Details);
        }
        buttons.push(Button::Close);
        let mut dialog = Dialog::named(
            Sheet::QueueActions {
                job: selected.as_ref().map(|row| row.job_id.clone()),
                child: selected.as_ref().and_then(|row| row.child_id.clone()),
            },
            "queue.actions",
            &buttons,
        );
        update_action_menu(&mut dialog, self.queue_completion.as_ref());
        dialog.focus_button(Button::Details);
        self.push(dialog);
    }

    fn queue_cycle_sort(&mut self) {
        self.queue_sort = match self.queue_sort {
            QueueSort::Time => QueueSort::Status,
            QueueSort::Status => QueueSort::Size,
            QueueSort::Size => QueueSort::Time,
        };
        self.queue_sync_dialog();
    }

    fn queue_open_limit(&mut self) {
        let mut dialog = Dialog::named(
            Sheet::QueueLimit,
            "queue.limit",
            &[Button::Ok, Button::Close],
        );
        dialog.fields.push(Field::choice(
            "parallelism",
            "queue.parallelism",
            (1..=8).map(|value| value.to_string()),
            self.queue_parallelism.clamp(1, 8) - 1,
        ));
        dialog.focus_button(Button::Ok);
        self.push(dialog);
    }

    fn queue_open_arm(&mut self, job: String) -> Result<()> {
        let active = self
            .queue_jobs
            .iter()
            .find(|candidate| candidate.job_id == job)
            .is_some_and(|candidate| {
                !candidate.restored && matches!(candidate.status.as_str(), "running" | "queued")
            });
        if !active {
            return Err(Error::option("queue.arm_unavailable"));
        }
        let mut dialog = Dialog::named(
            Sheet::QueueArm { job },
            "queue.arm",
            &[Button::Ok, Button::Close],
        );
        dialog.fields = vec![
            Field::choice(
                "action",
                "queue.action",
                [
                    "queue.action.choose",
                    "queue.action.notify",
                    "queue.action.poweroff",
                    "queue.action.hibernate",
                ],
                0,
            ),
            Field::text("seconds", "queue.delay", "30"),
        ];
        dialog.focus = 0;
        self.push(dialog);
        Ok(())
    }

    fn queue_open_export(&mut self, job: String) {
        let mut dialog = Dialog::named(
            Sheet::QueueExport { job },
            "queue.export",
            &[Button::Ok, Button::Close],
        );
        dialog.fields = vec![Field::text("path", "queue.export_path", "")];
        dialog.message(Message::text("queue.export_note"));
        self.push(dialog);
    }

    fn queue_export_start(&mut self, job: String, path: PathBuf) -> Result<()> {
        if self.queue_export_read.is_some() {
            return Err(Error::option("error.busy"));
        }
        let token = self
            .dialogs
            .last()
            .filter(|dialog| matches!(dialog.sheet, Sheet::QueueExport { .. }))
            .map(|dialog| dialog.token)
            .ok_or_else(|| Error::option("queue.removed"))?;
        let (tx, rx) = mpsc::channel();
        let export_path = path.clone();
        self.queue_export_read = Some(QueueExportRead { token, path, rx });
        self.readers.track(std::thread::spawn(move || {
            let result = queue::export_failures(&job, &export_path);
            let _ = tx.send(result);
        }));
        Ok(())
    }

    fn receive_queue_export(&mut self) {
        let Some(export) = self.queue_export_read.as_ref() else {
            return;
        };
        let result = match export.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(Error::msg(Code::Internal, "task.worker_error")),
        };
        let token = export.token;
        let path = export.path.clone();
        self.queue_export_read = None;
        match result {
            Ok(count) => {
                self.message = self.language().format(
                    "queue.exported",
                    &[
                        ("count", &count.to_string()),
                        ("path", &path.display().to_string()),
                    ],
                );
                if self
                    .dialogs
                    .last()
                    .is_some_and(|dialog| dialog.token == token)
                {
                    self.pop();
                }
            }
            Err(error) => {
                let lang = self.language();
                if let Some(d) = self.dialogs.last_mut().filter(|d| d.token == token) {
                    d.set_problem(lang, Message::error(error));
                } else {
                    self.message = lang.diagnostic(&error);
                }
            }
        }
        self.dirty = true;
    }

    fn queue_menu_select(&mut self, job: &str, child: Option<&str>) -> Result<()> {
        let index = self
            .queue_rows
            .iter()
            .position(|row| row.job_id == job && row.child_id.as_deref() == child)
            .ok_or_else(|| Error::option("queue.removed"))?;
        let task = self
            .dialogs
            .iter_mut()
            .rev()
            .find(|dialog| matches!(dialog.sheet, Sheet::Tasks))
            .ok_or_else(|| Error::option("queue.removed"))?;
        task.chosen = index + usize::from(self.queue_completion.is_some());
        Ok(())
    }

    pub(super) fn queue_handle_button(&mut self, button: Button) -> Result<bool> {
        enum QueueButtonSheet {
            Tasks {
                manager: bool,
            },
            Actions {
                job: Option<String>,
                child: Option<String>,
            },
            Limit,
            Arm {
                job: String,
            },
            ArmConfirm {
                job: String,
                action: String,
                seconds: u64,
            },
            Export {
                job: String,
            },
            Other,
        }
        let Some(sheet) = self.dialogs.last().map(|dialog| match &dialog.sheet {
            Sheet::Tasks => QueueButtonSheet::Tasks {
                manager: self.queue_manager_open,
            },
            Sheet::QueueActions { job, child } => QueueButtonSheet::Actions {
                job: job.clone(),
                child: child.clone(),
            },
            Sheet::QueueLimit => QueueButtonSheet::Limit,
            Sheet::QueueArm { job } => QueueButtonSheet::Arm { job: job.clone() },
            Sheet::QueueArmConfirm {
                job,
                action,
                seconds,
            } => QueueButtonSheet::ArmConfirm {
                job: job.clone(),
                action: action.clone(),
                seconds: *seconds,
            },
            Sheet::QueueExport { job } => QueueButtonSheet::Export { job: job.clone() },
            _ => QueueButtonSheet::Other,
        }) else {
            return Ok(false);
        };
        match sheet {
            QueueButtonSheet::Tasks { manager: true } => match button {
                Button::Advanced => {
                    self.queue_show_history();
                    Ok(true)
                }
                Button::ViewOptions => {
                    self.queue_open_actions();
                    Ok(true)
                }
                Button::Refresh
                | Button::Details
                | Button::Pause
                | Button::Resume
                | Button::Cancel
                | Button::Retry
                | Button::Password
                | Button::Resolve => self.queue_task_action(button),
                Button::Ok => {
                    self.queue_manager_open = false;
                    self.queue_rows.clear();
                    self.queue_tick = None;
                    self.pop();
                    Ok(true)
                }
                _ => Ok(false),
            },
            QueueButtonSheet::Tasks { manager: false } if button == Button::Advanced => {
                self.queue_open_manager();
                Ok(true)
            }
            QueueButtonSheet::Actions { job, child } => match button {
                Button::Close => {
                    self.pop();
                    Ok(true)
                }
                Button::Advanced => {
                    self.queue_cycle_sort();
                    Ok(true)
                }
                Button::Inspect => {
                    self.queue_open_limit();
                    Ok(true)
                }
                Button::Reopen => {
                    let job = job.ok_or_else(|| Error::option("queue.select"))?;
                    self.queue_menu_select(&job, child.as_deref())?;
                    self.pop();
                    self.queue_open_arm(job)?;
                    Ok(true)
                }
                Button::SaveCopy => {
                    let job = job.ok_or_else(|| Error::option("queue.select"))?;
                    self.queue_menu_select(&job, child.as_deref())?;
                    self.pop();
                    self.queue_open_export(job);
                    Ok(true)
                }
                Button::Later => {
                    let completion = self
                        .queue_completion
                        .as_ref()
                        .filter(|completion| {
                            matches!(completion.state.as_str(), "armed" | "countdown")
                        })
                        .ok_or_else(|| Error::option("queue.completion_stale"))?;
                    let job = completion.job_id.clone();
                    self.queue_do("disarm", &job, "", "", None)?;
                    self.pop();
                    Ok(true)
                }
                action => {
                    if let Some(job) = job {
                        self.queue_menu_select(&job, child.as_deref())?;
                        self.pop();
                        self.queue_task_action(action)
                    } else {
                        Err(Error::option("queue.select"))
                    }
                }
            },
            QueueButtonSheet::Limit => match button {
                Button::Close => {
                    self.pop();
                    Ok(true)
                }
                Button::Ok => {
                    let index = self
                        .dialogs
                        .last()
                        .map(|dialog| dialog.index("parallelism"))
                        .ok_or_else(|| Error::option("queue.removed"))?;
                    let limit = index + 1;
                    if !(1..=8).contains(&limit) {
                        return Err(Error::option("service.parallelism"));
                    }
                    self.pop();
                    self.queue_do("limit", "", "", &limit.to_string(), None)?;
                    Ok(true)
                }
                _ => Ok(false),
            },
            QueueButtonSheet::Arm { job } => match button {
                Button::Close => {
                    self.pop();
                    Ok(true)
                }
                Button::Ok => {
                    let Some(dialog) = self.dialogs.last() else {
                        return Err(Error::option("queue.removed"));
                    };
                    let action = arm_action(dialog.index("action"))
                        .ok_or_else(|| Error::option("queue.action_required"))?;
                    let seconds = dialog
                        .get("seconds")
                        .parse::<u64>()
                        .ok()
                        .filter(|seconds| (30..=3600).contains(seconds))
                        .ok_or_else(|| Error::option("queue.delay_range"))?;
                    if action == "notify" {
                        let answer = format!("{action}:{seconds}:{}", self.language().tag());
                        self.queue_do("arm", &job, "confirm", &answer, None)?;
                        self.pop();
                    } else {
                        let mut confirm = Dialog::named(
                            Sheet::QueueArmConfirm {
                                job: job.clone(),
                                action: action.to_owned(),
                                seconds,
                            },
                            "queue.power_confirm",
                            &[Button::Close, Button::Confirm],
                        );
                        confirm
                            .message(Message::new("display.task", [("job", Argument::Raw(job))]));
                        confirm.message(Message::new(
                            "queue.power_scope",
                            [
                                ("action", Argument::Text(completion_action_id(action))),
                                ("seconds", Argument::Raw(seconds.to_string())),
                            ],
                        ));
                        confirm.focus_button(Button::Close);
                        self.push(confirm);
                    }
                    Ok(true)
                }
                _ => Ok(false),
            },
            QueueButtonSheet::ArmConfirm {
                job,
                action,
                seconds,
            } => match button {
                Button::Close => {
                    self.pop();
                    Ok(true)
                }
                Button::Confirm => {
                    let answer = format!("{action}:{seconds}");
                    self.queue_do("arm", &job, "confirm", &answer, None)?;
                    self.pop();
                    self.pop();
                    Ok(true)
                }
                _ => Ok(false),
            },
            QueueButtonSheet::Export { job } => match button {
                Button::Close => {
                    self.pop();
                    Ok(true)
                }
                Button::Ok => {
                    let dialog = self
                        .dialogs
                        .last()
                        .ok_or_else(|| Error::option("queue.removed"))?;
                    let entered = dialog.get("path").trim();
                    if entered.is_empty() {
                        return Err(Error::option("queue.export_note"));
                    }
                    let entered = PathBuf::from(entered);
                    let path = if entered.is_absolute() {
                        entered
                    } else {
                        dialog.directory.join(entered)
                    };
                    self.queue_export_start(job, path)?;
                    Ok(true)
                }
                _ => Ok(false),
            },
            QueueButtonSheet::Other | QueueButtonSheet::Tasks { manager: false } => Ok(false),
        }
    }

    pub(super) fn queue_handle_key(&mut self, key: &str) -> bool {
        if !self
            .dialogs
            .last()
            .is_some_and(|dialog| matches!(dialog.sheet, Sheet::Tasks))
        {
            return false;
        }
        let focused_button = self.dialogs.last().and_then(Dialog::button);
        let Some(action) = queue_key_action(key, self.queue_manager_open, focused_button) else {
            return false;
        };
        match action {
            QueueKeyAction::History => self.queue_show_history(),
            QueueKeyAction::Manager => self.queue_open_manager(),
            QueueKeyAction::Sort => self.queue_cycle_sort(),
            QueueKeyAction::Actions => self.queue_open_actions(),
            QueueKeyAction::TogglePause => {
                let button = if self
                    .queue_selected()
                    .is_some_and(|row| matches!(row.status.as_str(), "paused" | "pausing"))
                {
                    Button::Resume
                } else {
                    Button::Pause
                };
                if let Err(error) = self.queue_task_action(button) {
                    self.fail(error);
                }
            }
            QueueKeyAction::Enter(button) => self.press(button),
            QueueKeyAction::TaskAction(button) => {
                if let Err(error) = self.queue_task_action(button) {
                    self.fail(error);
                }
            }
        }
        self.dirty = true;
        true
    }

    pub(super) fn poll_queue(&mut self) {
        self.receive_queue();
        self.receive_queue_export();
        if !self.queue_manager_open {
            return;
        }
        if !self.dialogs.iter().any(|d| matches!(d.sheet, Sheet::Tasks)) {
            self.queue_manager_open = false;
            self.queue_rows.clear();
            return;
        }
        if !self
            .dialogs
            .last()
            .is_some_and(|d| matches!(d.sheet, Sheet::Tasks | Sheet::QueueActions { .. }))
        {
            return;
        }
        let due = self.queue_tick.is_none_or(|t| {
            let wait = if self.queue_error.is_some() {
                std::time::Duration::from_secs(5)
            } else {
                std::time::Duration::from_millis(450)
            };
            t.elapsed() >= wait
        });
        if due {
            self.queue_tick = Some(Instant::now());
            self.queue_fetch();
            self.queue_sync_dialog();
        }
    }

    pub(crate) fn queue_task_action(&mut self, b: Button) -> Result<bool> {
        if !self.queue_manager_open {
            return Ok(false);
        }
        use Button as B;
        let Some(row) = self.queue_selected() else {
            if matches!(b, B::Refresh) {
                self.queue_fetch();
                self.queue_sync_dialog();
                return Ok(true);
            }
            return Err(Error::option("queue.select"));
        };
        match b {
            B::Refresh => {
                self.queue_fetch();
                self.queue_sync_dialog();
                Ok(true)
            }
            B::Pause => {
                if row.pause_blocked {
                    return Err(Error::option("service.pause_blocked"));
                }
                if !matches!(row.status.as_str(), "running" | "queued") {
                    return Err(Error::option("queue.no_pause"));
                }
                self.queue_do("pause", &row.job_id, "", "", None)?;
                Ok(true)
            }
            B::Resume => {
                if !matches!(row.status.as_str(), "paused" | "pausing") {
                    return Err(Error::option("queue.no_resume"));
                }
                self.queue_do("resume", &row.job_id, "", "", None)?;
                Ok(true)
            }
            B::Cancel => {
                if !pending(&row.status) {
                    return Err(Error::option("queue.over"));
                }
                let answer = row.child_id.as_deref().unwrap_or("");
                self.queue_do("cancel", &row.job_id, "", answer, None)?;
                Ok(true)
            }
            B::Retry => {
                if !row.retryable {
                    return Err(Error::option("queue.no_retry"));
                }
                let answer = row.child_id.as_deref().unwrap_or("");
                self.queue_do("retry", &row.job_id, "", answer, None)?;
                Ok(true)
            }
            B::Password => {
                if row.status != "password" {
                    return Err(Error::option("queue.no_password"));
                }
                let child = row
                    .child_id
                    .ok_or_else(|| Error::option("queue.select_pending_child"))?;
                let request = row
                    .request_id
                    .ok_or_else(|| Error::option("queue.password_stale"))?;
                let mut d = Dialog::new(
                    Sheet::QueuePassword {
                        job: row.job_id.clone(),
                        request,
                    },
                    "",
                    &[Button::Ok, Button::Close],
                );
                let source = row
                    .source
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                d.title(Message::new(
                    "display.job_sheet",
                    [
                        ("action", Argument::Text("queue.password")),
                        ("child", Argument::Raw(child)),
                    ],
                ));
                d.lines.push(source);
                d.message(Message::text("queue.password_note"));
                d.fields = vec![
                    Field::password("pass", "form.password"),
                    Field::check("show", "form.temp", false),
                ];
                self.push(d);
                Ok(true)
            }
            B::Resolve => {
                if row.status != "conflict" {
                    return Err(Error::option("queue.no_conflict"));
                }
                let child = row
                    .child_id
                    .ok_or_else(|| Error::option("queue.select_pending_child"))?;
                let request = row
                    .request_id
                    .ok_or_else(|| Error::option("queue.conflict_stale"))?;
                let collision = self
                    .queue_jobs
                    .iter()
                    .find(|j| j.job_id == row.job_id)
                    .and_then(|j| {
                        j.children
                            .iter()
                            .find(|i| i.id == child && i.request_id.as_ref() == Some(&request))
                    })
                    .and_then(|i| i.collision.as_ref());
                let mut buttons = vec![Button::Close, Button::Skip, Button::Rename];
                if collision.is_some_and(|v| v["type_mismatch"] == false) {
                    buttons.extend([Button::Overwrite, Button::Newer]);
                }
                let mut d = Dialog::new(
                    Sheet::QueueResolve {
                        job: row.job_id.clone(),
                        request,
                    },
                    "",
                    &buttons,
                );
                d.title(Message::new(
                    "display.job_sheet",
                    [
                        ("action", Argument::Text("queue.conflict")),
                        ("child", Argument::Raw(child)),
                    ],
                ));
                d.lines.push(
                    row.source
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                );
                d.message(Message::new(
                    "display.queue_output",
                    [(
                        "path",
                        row.dest.map_or(Argument::Text("task.test_memory"), |p| {
                            Argument::Raw(p.display().to_string())
                        }),
                    )],
                ));
                if let Some(details) = collision {
                    if let Some(path) = details["path"].as_str() {
                        d.allow_manual_name(path);
                    }
                    for (key, label) in [("path", "task.existing"), ("source", "task.incoming")] {
                        if let Some(path) = details[key].as_str() {
                            d.message(Message::new(label, [("path", Argument::Raw(path.into()))]));
                        }
                        let field = if key == "path" {
                            "existing"
                        } else {
                            "incoming"
                        };
                        if let Some(description) = details[field].as_str() {
                            d.message(Message::new(
                                "task.file_info",
                                [("description", Argument::Raw(description.into()))],
                            ));
                        }
                    }
                }
                d.fields.push(Field::check("all", "form.applyall", false));
                d.message(Message::text("queue.conflict_note"));
                self.push(d);
                Ok(true)
            }
            B::Details => {
                let lang = self.prefs.language.current();
                let Some(job) = self.queue_jobs.iter().find(|j| j.job_id == row.job_id) else {
                    return Err(Error::option("queue.removed"));
                };
                use Argument::{Raw, Text};
                let mut view =
                    Dialog::named(Sheet::Message, "queue.details", &[Button::Ok, Button::Copy]);
                view.message(Message::pair("queue.id", &job.job_id));
                view.message(Message::new(
                    "display.job_status",
                    [
                        ("status", Text(status_id(&job.status))),
                        ("code", Raw(job.status.clone())),
                    ],
                ));
                view.message(Message::new(
                    "display.job_attempt",
                    [("n", Raw(job.attempt.max(1).to_string()))],
                ));
                if job.created > 0 {
                    view.message(Message::pair("queue.created", job.created));
                }
                if let Some(req) = &job.request_id {
                    view.message(Message::pair("queue.request_id", req));
                }
                if let Some(recovery) = &job.recovery {
                    view.message(Message::new(
                        "display.pair",
                        [
                            ("label", Text("queue.recovery")),
                            ("value", Text(recovery_id(recovery))),
                        ],
                    ));
                }
                if job.restored {
                    view.message(Message::text("queue.restored"));
                }
                view.message(Message::new(
                    "display.job_children",
                    [("n", Raw(job.children.len().to_string()))],
                ));
                if let Some(index) = row.child_index
                    && let Some(child) = job.children.get(index)
                {
                    view.lines.push(String::new());
                    view.message(Message::new(
                        "display.job_child",
                        [
                            ("n", Raw(child.id.to_string())),
                            ("status", Text(status_id(job.item_status(child)))),
                        ],
                    ));
                    view.message(Message::pair("queue.source", child.source.display()));
                    if let Some(dest) = &child.dest {
                        view.message(Message::pair("queue.target", dest.display()));
                    }
                    if let Some(req) = &child.request_id {
                        view.message(Message::pair("queue.request", req));
                    }
                    if let Some(stage) = &child.stage_id {
                        view.message(Message::new(
                            "display.pair",
                            [
                                ("label", Text("queue.phase")),
                                ("value", Argument::WorkerKey(stage.clone())),
                            ],
                        ));
                    } else if let Some(stage) = &child.stage {
                        view.message(Message::new(
                            "display.pair",
                            [
                                ("label", Text("queue.phase")),
                                ("value", Argument::WorkerStage(stage.clone())),
                            ],
                        ));
                    }
                    if let Some(phase) = &child.phase_id {
                        view.message(Message::new(
                            "display.pair",
                            [
                                ("label", Text("queue.progress")),
                                ("value", Argument::WorkerKey(phase.clone())),
                            ],
                        ));
                    } else if let Some(phase) = &child.phase {
                        view.message(Message::new(
                            "display.pair",
                            [
                                ("label", Text("queue.progress")),
                                ("value", Argument::WorkerStage(phase.clone())),
                            ],
                        ));
                    }
                    if let Some(rate) = child.rate.filter(|r| *r > 0.0) {
                        view.message(Message::pair(
                            "queue.speed",
                            format!("{}/s", fmt_bytes(rate as u64)),
                        ));
                    }
                    if let Some(elapsed) = child.elapsed {
                        view.message(Message::pair("queue.elapsed", format!("{elapsed}s")));
                    }
                    if let (Some(done), Some(total)) = (child.done, child.total) {
                        view.message(Message::pair(
                            "queue.bytes",
                            format!("{} / {}", fmt_bytes(done), fmt_bytes(total)),
                        ));
                    } else if let Some(done) = child.done {
                        view.message(Message::pair(
                            "queue.bytes",
                            lang.format("queue.item_unknown_total", &[("done", &fmt_bytes(done))]),
                        ));
                    }
                    for message in detail_progress_messages(child) {
                        view.message(message);
                    }
                    if child.pause_blocked {
                        view.message(Message::text(
                            child.pause_reason.unwrap_or("queue.pause_blocked"),
                        ));
                    }
                    if child.retryable {
                        view.message(Message::text("queue.retry_available"));
                    }
                    if let Some(err) = &child.error {
                        view.message(Message::new(
                            "display.pair",
                            [
                                ("label", Text("queue.error")),
                                ("value", Argument::WorkerError(err.clone())),
                            ],
                        ));
                    }
                    if let Some(collision) = &child.collision {
                        view.message(Message::pair("button.resolve", collision));
                    }
                    if let Some(result) = &child.result {
                        view.message(Message::pair("queue.result", result));
                    }
                    if let Some((confirmed, missing, incomplete)) = child.verification {
                        view.message(Message::new(
                            "queue.verification",
                            [
                                ("checked", Raw(confirmed.to_string())),
                                ("missing", Raw(missing.to_string())),
                            ],
                        ));
                        if incomplete {
                            view.message(Message::text("queue.damaged_log"));
                        }
                    }
                    for path in &child.review {
                        view.message(Message::pair("queue.review", path));
                    }
                } else {
                    view.queue_children = Some((job.job_id.clone(), view.lines.len()));
                    for child in &job.children {
                        view.lines
                            .push(child_summary(job, child, self.prefs.language.current()));
                    }
                }
                // 只在已结束的父任务详情提供整条记录操作，子项不能代替父任务授权。
                if row.child_id.is_none()
                    && matches!(
                        job.status.as_str(),
                        "completed" | "cancelled" | "failed" | "interrupted" | "partial"
                    )
                    && !job.children.iter().any(|c| pending(&c.status))
                {
                    view.sheet = Sheet::QueueDetails {
                        job: job.job_id.clone(),
                    };
                    view.buttons.push(Button::ClearRecord);
                }
                self.push(view);
                Ok(true)
            }
            B::Ok => {
                self.queue_manager_open = false;
                self.queue_rows.clear();
                self.pop();
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_parses_worker_state_and_unknown_progress_totals() {
        let value = serde_json::json!({
            "parallelism": 7,
            "invalid_records": 1,
            "completion": {
                "job_id": "job-1",
                "action": "hibernate",
                "seconds": 60,
                "remaining": 12,
                "state": "countdown"
            },
            "jobs": [{
                "job_id": "job-1",
                "attempt": 2,
                "created": 99,
                "status": "running",
                "recovery": "unknown",
                "restored": true,
                "children": [{
                    "id": 3,
                    "source": "/tmp/input.7z",
                    "dest": "/tmp/output",
                    "status": "running",
                    "retryable": true,
                    "item": "folder/file.bin",
                    "item_done": 4096,
                    "item_total": null,
                    "remaining": null,
                    "ratio": 87.5,
                    "pause_blocked": true,
                    "done": 4096,
                    "total": null,
                    "rate": 512.0,
                    "bytes": 4096,
                    "stage": "extracting",
                    "phase": "copying",
                    "stage_id": "queue.stage.extracting",
                    "phase_id": "queue.phase.copying"
                }]
            }]
        });

        let dashboard = QueueDashboard::from_json(&value).unwrap();
        assert_eq!(dashboard.parallelism, 7);
        assert_eq!(dashboard.invalid_records, 1);
        assert_eq!(
            dashboard.completion,
            Some(QueueCompletion {
                job_id: "job-1".into(),
                action: "hibernate".into(),
                seconds: 60,
                remaining: Some(12),
                state: "countdown".into(),
            })
        );
        let job = &dashboard.jobs[0];
        assert_eq!(job.recovery.as_deref(), Some("unknown"));
        assert!(job.restored);
        let child = &job.children[0];
        assert_eq!(child.item, "folder/file.bin");
        assert_eq!(child.item_done, Some(4096));
        assert_eq!(child.item_total, None);
        assert_eq!(child.remaining, None);
        assert_eq!(child.ratio, Some(87.5));
        assert!(child.retryable);
        assert!(child.pause_blocked);
        assert_eq!(child.stage_id.as_deref(), Some("queue.stage.extracting"));
        assert_eq!(child.phase_id.as_deref(), Some("queue.phase.copying"));
    }

    #[test]
    fn dashboard_rejects_missing_jobs_or_parallelism() {
        assert!(QueueDashboard::from_json(&serde_json::json!({"parallelism": 2})).is_err());
        assert!(QueueDashboard::from_json(&serde_json::json!({"jobs": []})).is_err());
    }

    #[test]
    fn f8_manager_shortcuts_route_and_enter_uses_the_focused_button() {
        assert_eq!(
            queue_key_action("m", true, None),
            Some(QueueKeyAction::History)
        );
        assert_eq!(
            queue_key_action("m", false, None),
            Some(QueueKeyAction::Manager)
        );
        assert_eq!(
            queue_key_action("a", true, None),
            Some(QueueKeyAction::Actions)
        );
        assert_eq!(
            queue_key_action("s", true, None),
            Some(QueueKeyAction::Sort)
        );
        assert_eq!(
            queue_key_action("space", true, None),
            Some(QueueKeyAction::TogglePause)
        );
        assert_eq!(
            queue_key_action("escape", true, None),
            Some(QueueKeyAction::Enter(Button::Ok))
        );
        assert_eq!(
            queue_key_action("enter", true, Some(Button::ViewOptions)),
            Some(QueueKeyAction::Enter(Button::ViewOptions))
        );
        assert_eq!(
            queue_key_action("enter", true, None),
            Some(QueueKeyAction::Enter(Button::Details))
        );
        assert_eq!(
            queue_key_action("enter", false, Some(Button::Advanced)),
            Some(QueueKeyAction::Enter(Button::Advanced))
        );
    }

    #[test]
    fn completion_message_uses_localized_action_and_state_keys() {
        let countdown = QueueCompletion {
            job_id: "synthetic-job".into(),
            action: "notify".into(),
            seconds: 30,
            remaining: Some(12),
            state: "countdown".into(),
        };
        assert_eq!(
            completion_message(&countdown).key(),
            "queue.completion_countdown"
        );
        let finished = QueueCompletion {
            state: "failed".into(),
            ..countdown
        };
        assert_eq!(
            completion_message(&finished).key(),
            "queue.completion_status"
        );
    }

    #[test]
    fn completion_action_requires_an_explicit_choice_and_power_confirmation() {
        assert_eq!(arm_action(0), None);
        assert_eq!(arm_action(1), Some("notify"));
        assert_eq!(arm_action(2), Some("poweroff"));
        assert_eq!(arm_action(3), Some("hibernate"));
        assert_eq!(arm_action(4), None);
    }

    #[test]
    fn detail_progress_uses_parameterized_message_keys() {
        let child = QueueChild {
            item: "folder/file.bin".into(),
            item_done: Some(12),
            item_total: Some(24),
            remaining: Some(9),
            ratio: Some(50.0),
            ..QueueChild::default()
        };
        let messages = detail_progress_messages(&child);
        for lang in [Language::Chinese, Language::English] {
            let text = messages
                .iter()
                .map(|m| m.render(lang))
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                text.contains("folder/file.bin") && text.contains("50.0%") && text.contains('9')
            );
            assert!(!text.contains('{'), "{text}");
        }
        let keys = messages.iter().map(Message::key).collect::<Vec<_>>();
        assert_eq!(
            keys,
            [
                "queue.current_item",
                "queue.item",
                "queue.eta",
                "queue.ratio"
            ]
        );
    }
}
