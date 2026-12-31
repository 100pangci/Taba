//! Linux background job manager (F8). Reads the persistent job service on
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
    pub stage: Option<String>,
    pub phase: Option<String>,
    pub bytes: Option<u64>,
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
    pub children: Vec<QueueChild>,
}

#[derive(Clone, Debug)]
pub(crate) struct QueueRow {
    pub job_id: String,
    pub child_id: Option<String>,
    pub child_index: Option<usize>,
    pub status: String,
    pub request_id: Option<String>,
    pub source: Option<PathBuf>,
    pub dest: Option<PathBuf>,
}

#[cfg(target_os = "linux")]
fn path_value(v: Option<&Json>) -> Option<PathBuf> {
    v.and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}
#[cfg(target_os = "linux")]
fn str_value(v: Option<&Json>) -> Option<String> {
    v.and_then(Json::as_str).map(str::to_owned)
}
#[cfg(target_os = "linux")]
fn u64_value(v: Option<&Json>) -> Option<u64> {
    v.and_then(Json::as_u64)
}
#[cfg(target_os = "linux")]
fn id_string(v: Option<&Json>) -> Option<String> {
    let v = v?;
    if let Some(s) = v.as_str() {
        Some(s.to_owned())
    } else {
        v.as_u64().map(|n| n.to_string())
    }
}

#[cfg(target_os = "linux")]
impl QueueChild {
    fn from_json(v: &Json) -> Option<Self> {
        let id = id_string(v.get("id"))?;
        let source = path_value(v.get("source")).unwrap_or_default();
        let dest = path_value(v.get("dest"));
        let status = str_value(v.get("status")).unwrap_or_default();
        Some(Self {
            id,
            source,
            dest,
            status,
            request_id: str_value(v.get("request_id")),
            error: str_value(v.get("error")),
            result: v.get("result").filter(|r| !r.is_null()).cloned(),
            stage: str_value(v.get("stage")),
            phase: str_value(v.get("phase")),
            bytes: u64_value(v.get("bytes")),
            done: u64_value(v.get("done")),
            total: u64_value(v.get("total")),
            rate: v.get("rate").and_then(Json::as_f64),
            elapsed: u64_value(v.get("elapsed")),
            collision: v.get("collision").filter(|r| !r.is_null()).cloned(),
        })
    }
}

#[cfg(target_os = "linux")]
impl QueueJob {
    fn from_json(v: &Json) -> Option<Self> {
        let job_id = str_value(v.get("job_id"))?;
        let children = v
            .get("children")
            .and_then(Json::as_array)
            .map(|rows| rows.iter().filter_map(QueueChild::from_json).collect())
            .unwrap_or_default();
        Some(Self {
            job_id,
            request_id: str_value(v.get("request_id")),
            attempt: u64_value(v.get("attempt")).unwrap_or(1) as u32,
            created: u64_value(v.get("created")).unwrap_or(0),
            status: str_value(v.get("status")).unwrap_or_default(),
            children,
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
fn retryable(status: &str) -> bool {
    matches!(status, "failed" | "interrupted" | "cancelled" | "partial")
}

fn state_root() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    xdg.or_else(|| home_dir().map(|h| h.join(".local").join("state")))
}
fn state_has_jobs() -> bool {
    let Some(dir) = state_root().map(|s| s.join("taba").join("jobs-v1")) else {
        return false;
    };
    let Ok(rows) = std::fs::read_dir(dir) else {
        return false;
    };
    rows.flatten().any(|e| {
        e.path().extension().is_some_and(|x| x == "json")
            && e.file_type().is_ok_and(|t| t.is_file())
    })
}

fn list_jobs() -> Result<Vec<QueueJob>> {
    #[cfg(target_os = "linux")]
    {
        let v = taba_core::queue::jobs("list", "", "", "", None)?;
        let rows = v
            .as_array()
            .ok_or_else(|| Error::msg(Code::Internal, "queue.invalid"))?;
        Ok(rows.iter().filter_map(QueueJob::from_json).collect())
    }
    #[cfg(not(target_os = "linux"))]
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
        if let Some(stage) = &child.stage {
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
    s
}

fn build_rows(jobs: &[QueueJob], lang: Language) -> (Vec<String>, Vec<QueueRow>) {
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    for job in jobs {
        lines.push(clip(&job_summary(job, lang), 76));
        rows.push(QueueRow {
            job_id: job.job_id.clone(),
            child_id: None,
            child_index: None,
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
    retry: Option<(String, String)>,
    rx: mpsc::Receiver<Result<Vec<QueueJob>>>,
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
        if !cfg!(target_os = "linux") || self.queue_read.is_some() || self.queue_write.is_some() {
            return;
        }
        let Some(token) = self.queue_token() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let started = self.queue_started;
        self.queue_read = Some(QueueRead {
            token,
            rx,
            retry: None,
        });
        self.readers.track(std::thread::spawn(move || {
            let result = if started || state_has_jobs() {
                list_jobs()
            } else {
                Ok(vec![])
            };
            let _ = tx.send(result);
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
        #[cfg(target_os = "linux")]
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
            self.queue_write = Some(QueueRead { token, retry, rx });
            self.readers.track(std::thread::spawn(move || {
                let result = queue::jobs_interactive(
                    &action,
                    &id,
                    &request,
                    &answer,
                    password.as_ref().map(|p| p.as_str()),
                )
                .and_then(|_| list_jobs());
                let _ = tx.send(result);
            }));
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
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
            Ok(jobs) => {
                self.queue_started |= !jobs.is_empty();
                self.queue_jobs = jobs;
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
        if !self.queue_manager_open
            && (!self.queue_jobs.is_empty() || self.queue_error.is_some())
            && self.dialogs.last().is_some_and(|d| d.token == token)
        {
            self.pop();
            self.queue_show_tasks();
        } else {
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
        let (mut lines, rows) = build_rows(&self.queue_jobs, lang);
        if lines.is_empty() {
            lines.push(lang.text("task.none").into());
        }
        let count = rows.len();
        // 其他客户端提交任务时，按任务与子项标识保持选区，避免取消错误的任务。
        let chosen = self
            .queue_rows
            .get(d.chosen)
            .and_then(|old| {
                rows.iter()
                    .position(|r| r.job_id == old.job_id && r.child_id == old.child_id)
            })
            .unwrap_or_else(|| d.chosen.min(count.saturating_sub(1)));
        self.queue_rows = rows;
        let focus_button = d.button();
        d.lines = lines;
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
        self.queue_show_tasks();
        self.queue_fetch();
    }

    fn queue_show_tasks(&mut self) {
        if self.queue_jobs.is_empty() && self.queue_error.is_none() {
            // Preserve the historical F8 history dialog when the background
            // service has never been used.
            let mut d = Dialog::named(Sheet::Tasks, "cmd.Tasks", &[Button::Ok]);
            if self.history.is_empty() {
                d.message(Message::text("form.empty"));
            } else {
                d.buttons.push(Button::Details);
                for task in self.history.iter().rev() {
                    d.message(Message::value(Argument::Series(
                        task.iter().take(2).cloned().collect(),
                        "  ·  ",
                    )));
                }
            }
            self.queue_manager_open = false;
            self.queue_rows.clear();
            self.push(d);
            return;
        }
        self.queue_manager_open = true;
        let d = Dialog::named(
            Sheet::Tasks,
            "queue.manager",
            &[
                Button::Refresh,
                Button::Details,
                Button::Pause,
                Button::Resume,
                Button::Cancel,
                Button::Retry,
                Button::Password,
                Button::Resolve,
                Button::Ok,
            ],
        );
        self.queue_rows.clear();
        self.push(d);
        self.queue_sync_dialog();
        self.queue_tick = Some(Instant::now());
    }

    pub(super) fn queue_selected(&self) -> Option<QueueRow> {
        let d = self.dialogs.last()?;
        if !matches!(d.sheet, Sheet::Tasks) || !self.queue_manager_open {
            return None;
        }
        self.queue_rows.get(d.chosen).cloned()
    }

    pub(super) fn poll_queue(&mut self) {
        self.receive_queue();
        if !self.queue_manager_open {
            return;
        }
        if self.dialogs.iter().any(|d| matches!(d.sheet, Sheet::Tasks))
            && !self
                .dialogs
                .last()
                .is_some_and(|d| matches!(d.sheet, Sheet::Tasks))
        {
            return;
        }
        if !self
            .dialogs
            .last()
            .is_some_and(|d| matches!(d.sheet, Sheet::Tasks))
        {
            self.queue_manager_open = false;
            self.queue_rows.clear();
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
            if !matches!(b, B::Details | B::Ok) {
                return Err(Error::option("queue.select"));
            }
            return Ok(false);
        };
        match b {
            B::Refresh => {
                self.queue_fetch();
                self.queue_sync_dialog();
                Ok(true)
            }
            B::Pause => {
                if !matches!(row.status.as_str(), "running" | "queued" | "pausing") {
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
                if !retryable(&row.status) {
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
                let request = row
                    .request_id
                    .ok_or_else(|| Error::option("queue.password_stale"))?;
                let child = row.child_id.unwrap_or_default();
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
                let request = row
                    .request_id
                    .ok_or_else(|| Error::option("queue.conflict_stale"))?;
                let child = row.child_id.clone().unwrap_or_default();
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
                if collision.is_none_or(|v| v["type_mismatch"] != true) {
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
                    if let Some(stage) = &child.stage {
                        view.message(Message::new(
                            "display.pair",
                            [
                                ("label", Text("queue.phase")),
                                ("value", Argument::WorkerStage(stage.clone())),
                            ],
                        ));
                    }
                    if let Some(phase) = &child.phase {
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
