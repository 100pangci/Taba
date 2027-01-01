//! 单写者：所有状态转换、答复和持久化均由同一事件循环串行处理。
#[cfg(target_os = "linux")]
use super::unix::{Listener, Stream, connect, private, state};
#[cfg(windows)]
use super::windows::{Listener, Stream, connect, private, state};
use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{self, Read, Write},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;
mod after;
mod recover;
mod schedule;
const MAX: usize = 8 * 1024 * 1024;
fn send(s: &mut Stream, bytes: &[u8]) -> Result<()> {
    send_frame(s, bytes, MAX)
}
pub(super) fn send_frame(s: &mut Stream, bytes: &[u8], max: usize) -> Result<()> {
    if bytes.len() > max {
        return Err(Error::msg(Code::Limit, "service.length"));
    }
    s.write_all(&(bytes.len() as u32).to_be_bytes())?;
    s.write_all(bytes)?;
    Ok(())
}
pub(super) fn recv(s: &mut Stream, max: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut len = [0; 4];
    s.read_exact(&mut len)?;
    let size = u32::from_be_bytes(len) as usize;
    if size > max {
        return Err(Error::msg(Code::Limit, "service.length"));
    }
    let mut bytes = Zeroizing::new(vec![0; size]);
    s.read_exact(&mut bytes)?;
    Ok(bytes)
}
#[derive(Serialize, Deserialize)]
struct Request {
    version: u8,
    action: String,
    id: String,
    request: String,
    answer: String,
    plans: Vec<Plan>,
}
fn call(req: Request, password: Option<&str>) -> Result<Value> {
    if let Some(p) = password {
        validate_password(p)?;
    }
    #[cfg(target_os = "linux")]
    let mut s = connect(&req.action)?;
    #[cfg(windows)]
    let mut s = connect()?;
    let bytes = serde_json::to_vec(&req).map_err(|_| Error::option("service.path"))?;
    send(&mut s, &bytes)?;
    send(&mut s, password.unwrap_or_default().as_bytes())?;
    let reply = recv(&mut s, MAX).and_then(|bytes| {
        serde_json::from_slice::<Value>(&bytes).map_err(|_| Error::option("service.protocol"))
    });
    #[cfg(windows)]
    if reply.is_ok() {
        // The worker may close its handle once the last byte has arrived.
        let _ = s.write_all(&[1]);
    }
    drop(s);
    let v = match reply {
        Ok(v) => v,
        Err(e) if req.action == "submit" => {
            // The request was fully written. Ask for this exact receipt on a
            // new connection; never replay a possibly committed operation.
            let (digest, _) = submission_id(&req.plans)?;
            return jobs("receipt", &req.id, "", &digest, None).map_err(|_| {
                Error::localized(Code::Conflict, "service.receipt", [("id", req.id)]).caused_by(e)
            });
        }
        Err(e) => return Err(e),
    };
    if v["version"] != 1 {
        return Err(Error::option("service.version"));
    }
    if let Some(e) = v["error"].as_str() {
        // v1 旧 worker 不带错误码，保留原有冲突响应；写满不能误报为可覆盖冲突。
        let code = if v["oversize"] == true {
            Code::Limit
        } else if v["code"] == "space" {
            Code::Space
        } else if v["code"] == "changed" {
            Code::Changed
        } else {
            Code::Conflict
        };
        let mut error = Error::new(code, e);
        error.path = v["path"].as_str().map(str::to_owned);
        return Err(error);
    }
    Ok(v["data"].clone())
}
// Original workers ignore unknown serde fields. Accept v1/v2 clients only
// for their original plans. New submissions require v3 scheduling and replay
// protection, even when the archive parameters themselves have not changed.
fn extended(plan: &Plan) -> bool {
    match &plan.op {
        Operation::Create {
            format,
            solid,
            algorithm,
            threads,
            recovery_volumes,
            sfx,
            test_after,
            include,
            exclude,
            dictionary,
            ..
        } => {
            !matches!(format, Format::Zip | Format::Seven | Format::Rar)
                || *solid && *format == Format::Seven
                || *format == Format::Rar && dictionary.is_some()
                || *algorithm != Algorithm::Auto
                || threads.is_some()
                || recovery_volumes.is_some()
                || *sfx
                || *test_after
                || !include.is_empty()
                || !exclude.is_empty()
        }
        Operation::Extract {
            smart,
            encoding,
            conflict,
            ..
        } => smart.is_some() || encoding.is_some() || *conflict == Conflict::Newer,
        Operation::Test => false,
    }
}

fn plan_version(plans: &[Plan]) -> u8 {
    if plans.iter().any(extended) { 2 } else { 1 }
}

// Only occupancy and automatically allocated suffixes can change when a
// client repeats a request after delivery. Keep the source identities, full
// archive binding, parameters, selection and chosen destination intact.
fn submission_id(plans: &[Plan]) -> Result<(String, Option<PathBuf>)> {
    let mut normalized = std::borrow::Cow::Borrowed(plans);
    let mut occupied = None;
    for (index, plan) in plans.iter().enumerate() {
        let Operation::Extract {
            smart: Some(binding),
            ..
        } = &plan.op
        else {
            continue;
        };
        match binding {
            SmartBinding::Numbered(_, suggested) => {
                normalized.to_mut()[index].dest = Some(suggested.clone());
            }
            SmartBinding::Occupied(id) => {
                let target = plan
                    .dest
                    .as_ref()
                    .ok_or_else(|| Error::option("plan.target"))?;
                occupied = Some(target.clone());
                if let Operation::Extract { smart, .. } = &mut normalized.to_mut()[index].op {
                    *smart = Some(SmartBinding::Ready(*id));
                }
            }
            _ => (),
        }
    }
    let data = serde_json::to_vec(normalized.as_ref()).map_err(io::Error::other)?;
    Ok((sha256_hex(&data), occupied))
}

pub fn submit(plans: Vec<Plan>, key: Option<String>, password: Option<&str>) -> Result<Value> {
    call(
        Request {
            version: 3,
            action: "submit".into(),
            id: key.unwrap_or(random()?),
            request: String::new(),
            answer: String::new(),
            plans,
        },
        password,
    )
}
// Preserve the v1 CLI error contract. The interactive controller also
// needs the structured reason to ask for renewed permission on retry.
pub fn jobs(
    action: &str,
    id: &str,
    request: &str,
    answer: &str,
    password: Option<&str>,
) -> Result<Value> {
    jobs_interactive(action, id, request, answer, password).map_err(|mut e| {
        if e.code == Code::Changed {
            e.code = Code::Conflict;
        }
        e
    })
}
pub fn jobs_interactive(
    action: &str,
    id: &str,
    request: &str,
    answer: &str,
    password: Option<&str>,
) -> Result<Value> {
    call(
        Request {
            version: if matches!(
                action,
                "list" | "show" | "cancel" | "pause" | "resume" | "resolve" | "password"
            ) {
                1
            } else {
                3
            },
            action: action.into(),
            id: id.into(),
            request: request.into(),
            answer: answer.into(),
            plans: vec![],
        },
        password,
    )
}
fn random() -> Result<String> {
    let mut b = [0; 16];
    getrandom::fill(&mut b).map_err(|_| Error::msg(Code::Io, "service.random"))?;
    Ok(format!("{:032x}", u128::from_le_bytes(b)))
}

#[derive(Serialize, Deserialize)]
struct Item {
    id: usize,
    plan: Plan,
    status: String,
    error: Option<String>,
    request_id: Option<String>,
    result: Value,
    #[serde(default)]
    bytes: u64,
    #[serde(default)]
    retried_as: Option<String>,
    #[serde(default)]
    uncertain: bool,
    #[serde(default)]
    started: bool,
    #[serde(skip)]
    password: Option<Secret>,
    #[serde(skip)]
    active: Option<(Control, JoinHandle<Result<Report>>)>,
    // 恢复时按实际文件身份核对出的待复核路径；仅在内存中，不写回敏感名称。
    #[serde(skip)]
    review: Vec<String>,
    // Recomputed against this disk on each restore, separate from the
    // historical report and the reason the original operation stopped.
    #[serde(skip)]
    verification: Option<(usize, usize, bool)>,
    #[serde(skip)]
    scope: schedule::Scope,
}
#[derive(Serialize, Deserialize)]
struct Job {
    version: u8,
    job_id: String,
    key: String,
    fingerprint: String,
    attempt: u32,
    parent: Option<String>,
    #[serde(default)]
    retried_from: Vec<usize>,
    #[serde(default)]
    boot_id: Option<String>,
    #[serde(default)]
    recovery: Option<String>,
    #[serde(skip)]
    restored: bool,
    #[serde(skip)]
    retry_index_pending: bool,
    #[serde(skip)]
    reservations: reservation::Batch,
    created: u64,
    paused: bool,
    children: Vec<Item>,
}
impl Item {
    fn retryable(&self) -> bool {
        !self.uncertain && matches!(self.status.as_str(), "failed" | "interrupted" | "cancelled")
    }
    fn pending(&self) -> bool {
        matches!(
            self.status.as_str(),
            "queued" | "running" | "password" | "conflict"
        )
    }
    fn view(&self) -> Value {
        let mut v = json!({"id":self.id,"source":self.plan.source,"dest":self.plan.dest,"status":self.status,"request_id":self.request_id,"error":self.error,"result":self.result,"bytes":self.bytes,"retryable":self.retryable() && self.retried_as.is_none(),"retried_as":self.retried_as});
        if !self.review.is_empty() {
            v["review"] = json!(self.review);
        }
        if let Some((confirmed, unresolved, incomplete)) = self.verification {
            v["verification"] =
                json!({"confirmed":confirmed,"unresolved":unresolved,"incomplete":incomplete});
        }
        if let Some((c, _)) = &self.active {
            let p = c.snapshot();
            v["phase"] = json!(p.phase.label());
            v["phase_id"] = json!(p.phase.label_id());
            v["stage_id"] = json!(p.stage_id);
            v["pause_blocked"] = json!(p.pause_reason().is_some());
            v["pause_reason"] = json!(p.pause_reason());
            v["item"] = json!(p.item);
            v["item_done"] = json!(p.item_bytes);
            v["item_total"] = json!(p.item_total);
            v["remaining"] = json!(p.remaining.map(|t| t.as_secs()));
            v["ratio"] = json!(p.compression_ratio);
            v["input_bytes"] = json!(p.input_bytes);
            v["output_bytes"] = json!(p.output_bytes);
            v["stage"] = json!(p.stage);
            v["bytes"] = json!(p.bytes);
            v["done"] = json!(p.done);
            v["total"] = json!(p.total);
            v["rate"] = json!(p.rate);
            v["elapsed"] = json!(p.elapsed.as_secs());
            if let Some(x) = p.collision {
                // Preserve the v1 string fields and their locale-independent values.
                v["collision"] = json!({
                    "path": x.path,
                    "source": x.source,
                    "incoming": x.incoming.render(Language::Chinese),
                    "existing": x.existing.render(Language::Chinese),
                    "type_mismatch": x.type_mismatch,
                })
            }
        }
        v
    }
    fn tick(&mut self, dir: &Path, job_id: &str) -> Result<bool> {
        let Some((c, t)) = &self.active else {
            return Ok(false);
        };
        if !t.is_finished() {
            if c.snapshot().phase == Phase::Waiting && self.request_id.is_none() {
                self.status = "conflict".into();
                self.request_id = Some(random()?);
                return Ok(true);
            }
            return Ok(false);
        }
        self.bytes = c.snapshot().bytes;
        let (_, t) = self.active.take().unwrap();
        self.request_id = None;
        match t.join() {
            Err(_) => self.status = "interrupted".into(),
            Ok(Ok(r)) => {
                self.status = if r.is_partial() {
                    "partial"
                } else {
                    "completed"
                }
                .into();
                self.result = json!({"completed":r.completed.len(),"skipped":r.skipped.len(),"failed":r.failed.len(),"warnings":r.warnings})
            }
            Ok(Err(e)) => {
                self.error = Some(format!("{:?}", e.code));
                self.status = match e.code {
                    Code::PasswordRequired | Code::WrongPassword if e.partial.is_none() => {
                        self.request_id = Some(random()?);
                        "password"
                    }
                    _ if e.partial.is_some() => "partial",
                    Code::Cancelled => "cancelled",
                    _ => "failed",
                }
                .into();
                if let Some(r) = e.partial {
                    self.result = json!({"completed":r.completed.len(),"skipped":r.skipped.len(),"failed":r.failed.len()})
                }
            }
        }
        if self.plan.dest.is_some() && self.status != "completed" {
            self.uncertain = !journal::empty(dir, job_id, self.id);
            if self.uncertain {
                self.status = "partial".into();
                self.request_id = None;
            }
        }
        if !self.pending() {
            // History needs the plan, not its scheduling or root indexes.
            self.scope = Default::default();
        }
        Ok(true)
    }
}
impl Job {
    fn status(&self) -> &'static str {
        let has = |s: &str| self.children.iter().any(|x| x.status == s);
        if self.paused && self.children.iter().any(Item::pending) {
            if self.children.iter().any(|i| {
                i.active.as_ref().is_some_and(|(c, _)| {
                    !matches!(c.snapshot().phase, Phase::Paused | Phase::Waiting)
                })
            }) {
                return "pausing";
            }
            return "paused";
        }
        if !has("running") && has("conflict") {
            return "conflict";
        }
        for s in ["running", "password", "queued", "conflict"] {
            if has(s) {
                return s;
            }
        }
        for s in ["completed", "cancelled", "failed", "interrupted"] {
            if self.children.iter().all(|i| i.status == s) {
                return s;
            }
        }
        "partial"
    }
    fn view(&self) -> Value {
        json!({
            "job_id":self.job_id,"query":format!("taba jobs show {} --json",self.job_id),
            "request_id":self.key,"attempt":self.attempt,"parent":self.parent,"created":self.created,
            "restored":self.restored,"recovery":self.recovery,"retry_index_pending":self.retry_index_pending,
            "status":self.status(),"children":self.children.iter().map(Item::view).collect::<Vec<_>>()
        })
    }
    fn save(&self, dir: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut tmp, self).map_err(io::Error::from)?;
        tmp.as_file().sync_all()?;
        tmp.persist(dir.join(format!("{}.json", self.job_id)))
            .map_err(|e| e.error)?;
        journal::sync_directory(dir)?;
        Ok(())
    }
    /// 无法记录结果时停止新的交付，已交付的成品保留现场等待核对。
    fn stop(&mut self) {
        for i in &mut self.children {
            if let Some((c, _)) = &i.active {
                c.cancel();
            }
        }
    }
    fn reap(&mut self, dir: &Path) -> Result<()> {
        let mut changed = false;
        for i in &mut self.children {
            changed |= i.tick(dir, &self.job_id)?
        }
        if changed && let Err(e) = self.save(dir) {
            self.stop();
            return Err(e);
        }
        Ok(())
    }
    fn start(&mut self, idx: usize, dir: &Path) -> Result<()> {
        let item_id = self.children[idx].id;
        let log = match journal::open(dir, &self.job_id, item_id) {
            Ok(log) => log,
            Err(e) => {
                // 单项无法建立交付记录时只终止该项，不拖垮整个后台任务。
                let i = &mut self.children[idx];
                i.status = "failed".into();
                i.scope = Default::default();
                i.error = Some(Language::Chinese.format("error.record", &[("reason", &e.message)]));
                self.save(dir)?;
                return Ok(());
            }
        };
        self.children[idx].started = true;
        self.children[idx].status = "running".into();
        self.save(dir)?;
        let i = &mut self.children[idx];
        let plan = i.plan.clone();
        let pass = i.password.take();
        let c = Control::default();
        let control = c.clone();
        let reservations = self.reservations.clone();
        i.active = Some((
            c,
            thread::spawn(move || {
                reservations.run(|| {
                    journal::scoped(log, &control, || {
                        run(&plan, pass.as_ref().map(|s| s.as_str()), &control)
                    })
                })
            }),
        ));
        Ok(())
    }
}
struct Store {
    jobs: BTreeMap<String, Job>,
    parallelism: usize,
    invalid_records: usize,
    boot_id: Option<String>,
    index: schedule::Index,
    after: after::After,
}
impl Store {
    fn new() -> Self {
        Self {
            jobs: BTreeMap::new(),
            parallelism: 2,
            invalid_records: 0,
            boot_id: boot_id(),
            index: Default::default(),
            after: Default::default(),
        }
    }
    fn rows(&self) -> Value {
        let mut rows = self.jobs.values().collect::<Vec<_>>();
        rows.sort_by_key(|j| std::cmp::Reverse(j.created));
        Value::Array(rows.into_iter().map(Job::view).collect())
    }
}
#[cfg(target_os = "linux")]
fn boot_id() -> Option<String> {
    let id = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    (id.trim().len() == 36).then(|| sha256_hex(id.trim().as_bytes()))
}
#[cfg(windows)]
fn boot_id() -> Option<String> {
    super::windows::boot_id()
}

const SCAN_LIMIT: usize = 200_000;
struct ScanEntry {
    path: PathBuf,
    device: u64,
    inode: u64,
    bytes: u64,
    ctime: [i64; 2],
}
/// 用目录描述符逐层打开目标目录，不跟随链接，只登记普通文件的身份和路径摘要。
fn scan_files(
    root: &Path,
    recursive: bool,
) -> (HashMap<String, ScanEntry>, HashMap<(u64, u64), String>) {
    let mut by_path = HashMap::new();
    let mut by_inode = HashMap::new();
    let mut stack = vec![root.to_path_buf()];
    let mut visited = HashSet::new();
    let mut seen = 0;
    while let Some(path) = stack.pop() {
        let Ok(guard) = DirGuard::take(&path, false) else {
            continue;
        };
        let Ok((_, dir)) = stamped_metadata(&path) else {
            continue;
        };
        if !visited.insert(dir.id) {
            continue;
        }
        #[cfg(target_os = "linux")]
        let anchor = guard.anchor();
        #[cfg(windows)]
        let anchor = {
            // DirGuard holds every ancestor without FILE_SHARE_DELETE.
            let _pin = &guard;
            path.clone()
        };
        let Ok(entries) = fs::read_dir(anchor) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > SCAN_LIMIT {
                return (by_path, by_inode);
            }
            let child = path.join(entry.file_name());
            let Ok((m, stamp)) = stamped_metadata(&child) else {
                continue;
            };
            #[cfg(target_os = "linux")]
            if guard.verify(&path).is_err() {
                break;
            }
            if recursive && m.is_dir() && stamp.id >> 64 == dir.id >> 64 {
                stack.push(child);
                continue;
            }
            if !m.is_file() {
                continue;
            }
            let Some(text) = child.to_str() else { continue };
            let hash = name_id(text);
            let (device, inode, ctime) = journal::identity(&stamp);
            by_inode.insert((device, inode), hash.clone());
            by_path.insert(
                hash,
                ScanEntry {
                    path: child,
                    device,
                    inode,
                    bytes: m.len(),
                    ctime,
                },
            );
        }
    }
    (by_path, by_inode)
}
fn scan_root(plan: &Plan) -> Option<PathBuf> {
    match &plan.op {
        Operation::Extract { .. } => plan.dest.clone(),
        // 创建时成品卷发布在目标包的父目录。
        Operation::Create { .. } => plan
            .dest
            .as_ref()
            .and_then(|d| d.parent())
            .map(Path::to_path_buf),
        Operation::Test => None,
    }
}
struct Recovered {
    confirmed: usize,
    review: Vec<String>,
    unresolved: usize,
}
/// 按交付清单和实际成品核对：确认原地发布且未变化的成品，其余列为待复核。
fn reconcile(
    rows: &[journal::Row],
    files: &HashMap<String, ScanEntry>,
    inodes: &HashMap<(u64, u64), String>,
    remaining: &mut u64,
) -> Recovered {
    let mut published: HashMap<&str, &journal::Row> = HashMap::new();
    let mut intents: HashMap<&str, &journal::Row> = HashMap::new();
    for r in rows {
        if r.event == "published" {
            published.insert(&r.target_sha256, r);
        } else {
            intents.insert(&r.target_sha256, r);
        }
    }
    let mut out = Recovered {
        confirmed: 0,
        review: Vec::new(),
        unresolved: 0,
    };
    for (hash, row) in &published {
        match files.get(*hash) {
            Some(e)
                if e.device == row.device
                    && e.inode == row.inode
                    && e.bytes == row.bytes
                    && e.ctime == row.ctime
                    && row.content_sha256.as_ref().is_some_and(|expected| {
                        let Some(left) = remaining.checked_sub(row.bytes) else {
                            return false;
                        };
                        *remaining = left;
                        journal::content(&e.path, &Control::default(), Some(row))
                            .is_ok_and(|actual| &actual == expected)
                    }) =>
            {
                out.confirmed += 1;
            }
            // 目标位置还在但内容或身份已变，需要人工复核。
            Some(e) => out.review.push(e.path.display().to_string()),
            None => match inodes
                .get(&(row.device, row.inode))
                .and_then(|h| files.get(h))
            {
                // 文件还在但已不在原位置，不算原地成品。
                Some(e) => out.review.push(e.path.display().to_string()),
                None => out.unresolved += 1,
            },
        }
    }
    for (h, row) in intents {
        if !published.contains_key(h) {
            // A rename can be visible before the published row is durable.
            // File identity alone is only a lead for manual review.
            if let Some(e) = files.get(h).or_else(|| {
                inodes
                    .get(&(row.device, row.inode))
                    .and_then(|key| files.get(key))
            }) {
                out.review.push(e.path.display().to_string());
            } else {
                out.unresolved += 1;
            }
        }
    }
    out.review.sort();
    out.review.dedup();
    out
}

fn handle(mut r: Request, pass: Option<Secret>, store: &mut Store, dir: &Path) -> Result<Value> {
    if r.version != 3
        && r.version
            != if r.action == "submit" {
                plan_version(&r.plans)
            } else {
                1
            }
    {
        return Err(Error::option("service.incompatible"));
    }
    if r.action != "submit" && !r.plans.is_empty() {
        return Err(Error::option("service.invalid"));
    }
    match r.action.as_str() {
        "list" => return Ok(store.rows()),
        "receipt" if r.version == 3 => {
            return store
                .jobs
                .values()
                .find(|job| job.key == r.id && job.fingerprint == r.answer)
                .map(Job::view)
                .ok_or_else(|| Error::option("service.missing"));
        }
        "arm" => {
            return store
                .after
                .arm(&r, &store.jobs, Instant::now(), &reservation::lock_path()?);
        }
        "disarm" => return store.after.disarm(&r.id),
        "dashboard" => {
            return Ok(json!({"jobs":store.rows(),"parallelism":store.parallelism,
            "invalid_records":store.invalid_records,"completion":store.after.view()}));
        }
        "limit" => {
            store.parallelism = r
                .answer
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=8).contains(n))
                .ok_or_else(|| Error::option("service.parallelism"))?;
            return Ok(json!({"parallelism":store.parallelism}));
        }
        _ => (),
    }
    let db = &mut store.jobs;
    let mut retried_from = vec![];
    let mut parent = None;
    let mut attempt = 1;
    if r.action == "clear" {
        let j = db
            .get(&r.id)
            .ok_or_else(|| Error::option("service.missing"))?;
        if j.children.iter().any(Item::pending) {
            return Err(Error::option("service.clear"));
        }
        // Never erase the only durable link between an accepted retry and
        // its parent, even if the parent index update ran out of space.
        if j.retry_index_pending
            && let Some(parent) = j.parent.as_ref().and_then(|id| db.get(id))
        {
            parent.save(dir)?;
        }
        fs::remove_file(dir.join(format!("{}.json", j.job_id)))?;
        for i in &j.children {
            // 只清理任务记录和交付清单，绝不删除已产出的成品。
            let _ = fs::remove_file(journal::path(dir, &j.job_id, i.id));
        }
        journal::sync_directory(dir)?;
        db.remove(&r.id);
        return Ok(json!({"cleared":r.id}));
    }
    if r.action == "retry" {
        let j = db
            .get(&r.id)
            .ok_or_else(|| Error::option("service.original"))?;
        parent = Some(j.job_id.clone());
        attempt = j
            .attempt
            .checked_add(1)
            .ok_or_else(|| Error::option("service.limit"))?;
        let selected = j
            .children
            .iter()
            .filter(|i| {
                i.retryable()
                    && if r.answer.is_empty() {
                        i.status != "cancelled"
                    } else {
                        r.answer == i.id.to_string()
                    }
            })
            .collect::<Vec<_>>();
        if selected.is_empty() {
            return Err(Error::option("service.retry_empty"));
        }
        retried_from = selected.iter().map(|i| i.id).collect();
        if let Some(id) = selected.iter().find_map(|i| i.retried_as.as_ref()) {
            return db
                .get(id)
                .filter(|next| {
                    next.parent.as_ref() == parent.as_ref() && next.retried_from == retried_from
                })
                .map(Job::view)
                .ok_or_else(|| Error::option("service.retry_taken"));
        }
        for i in selected {
            if i.plan.dest.is_some()
                && (i.started
                    || journal::path(dir, &j.job_id, i.id)
                        .try_exists()
                        .unwrap_or(true))
                && !journal::empty(dir, &j.job_id, i.id)
            {
                return Err(Error::option("service.retry_unsafe"));
            }
            let mut p = i.plan.clone();
            if let Operation::Extract { conflict, .. } = &mut p.op
                && matches!(conflict, Conflict::Overwrite | Conflict::Newer)
            {
                *conflict = Conflict::Ask
            }
            if let Err(e) = p.refresh() {
                p.diagnostic = Some(e.message)
            }
            if (p.identities != i.plan.identities || p.members != i.plan.members)
                && r.request != "confirm"
            {
                return Err(Error::msg(Code::Changed, "service.changed"));
            }
            r.plans.push(p)
        }
        r.action = "submit".into();
        r.id = random()?;
    }
    if r.action == "submit" {
        if db
            .values()
            .filter(|j| j.children.iter().any(Item::pending))
            .count()
            >= 16
            && !db.values().any(|j| j.key == r.id)
        {
            return Err(Error::msg(Code::Limit, "service.active"));
        }
        if r.id.is_empty() || r.id.len() > 128 || r.plans.is_empty() || r.plans.len() > 10000 {
            return Err(Error::option("service.limit"));
        }
        let (fingerprint, occupied) = submission_id(&r.plans)?;
        if let Some(j) = db.values().find(|j| j.key == r.id) {
            if fingerprint != j.fingerprint {
                return Err(Error::option("service.request"));
            }
            return Ok(j.view());
        }
        if let Some(target) = occupied {
            return Err(Error::conflict(target));
        }
        let version = if r.version == 3 || parent.is_some() {
            3
        } else {
            plan_version(&r.plans)
        };
        let job_id = random()?;
        let children = r
            .plans
            .into_iter()
            .enumerate()
            .map(|(n, plan)| Item {
                id: n + 1,
                status: if plan.skip { "skipped" } else { "queued" }.into(),
                error: plan.skip.then(|| plan.diagnostic.clone()).flatten(),
                password: if plan.skip { None } else { pass.clone() },
                plan,
                request_id: None,
                result: Value::Null,
                bytes: 0,
                retried_as: None,
                uncertain: false,
                started: false,
                active: None,
                review: Vec::new(),
                verification: None,
                scope: Default::default(),
            })
            .collect();
        let mut j = Job {
            version,
            job_id: job_id.clone(),
            key: r.id,
            fingerprint,
            attempt,
            parent: parent.clone(),
            retried_from: retried_from.clone(),
            boot_id: store.boot_id.clone(),
            recovery: None,
            restored: false,
            retry_index_pending: false,
            reservations: Default::default(),
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            paused: false,
            children,
        };
        // A receipt must fit into a reply *before* accepting the request.
        // Allow space for the envelope and a retry_index_pending transition.
        let mut receipt = j.view();
        if serde_json::to_vec(&receipt)
            .map_err(io::Error::other)?
            .len()
            > MAX - 64
        {
            return Err(Error::msg(Code::Limit, "service.length"));
        }
        j.save(dir)?;
        store.after.cancel();
        // Record the reverse index as well. A crash between these two atomic
        // writes is repaired from the child's parent and original indices.
        if let Some(old) = parent.and_then(|key| db.get_mut(&key)) {
            for id in retried_from {
                old.children[id - 1].retried_as = Some(job_id.clone());
            }
            old.version = 3;
            // The child is already accepted and durable. Never report
            // refusal for work the scheduler will actually run.
            j.retry_index_pending = old.save(dir).is_err();
        }
        receipt["retry_index_pending"] = json!(j.retry_index_pending);
        db.insert(job_id, j);
        return Ok(receipt);
    }
    let j = db
        .get_mut(&r.id)
        .ok_or_else(|| Error::option("service.missing"))?;
    match r.action.as_str() {
        "show" => return Ok(j.view()),
        "pause" | "resume" => {
            if !j.children.iter().any(Item::pending) {
                return Err(Error::option("service.expired"));
            }
            if r.action == "pause" {
                for item in &j.children {
                    if let Some((c, _)) = &item.active {
                        c.try_pause()?;
                    }
                }
                store.after.cancel();
            } else {
                for item in &j.children {
                    if let Some((c, _)) = &item.active {
                        c.resume();
                    }
                }
            }
            j.paused = r.action == "pause";
        }
        "cancel" => {
            store.after.cancel();
            let mut found = false;
            for i in &mut j.children {
                if !r.answer.is_empty() && r.answer != i.id.to_string() {
                    continue;
                }
                found = true;
                if let Some((c, _)) = &i.active {
                    c.cancel();
                    i.status = "running".into()
                } else if i.pending() {
                    i.status = "cancelled".into();
                    i.scope = Default::default();
                    i.password = None
                }
                i.request_id = None
            }
            if !found {
                return Err(Error::option("service.child"));
            }
        }
        "resolve" | "password" => {
            let i = j
                .children
                .iter_mut()
                .find(|i| i.request_id.as_ref() == Some(&r.request))
                .ok_or_else(|| Error::option("service.expired"))?;
            match (i.status.as_str(), r.action.as_str()) {
                ("password", "password") if pass.is_some() => {
                    i.password = pass;
                    i.status = "queued".into();
                    i.error = None
                }
                ("conflict", "resolve") => {
                    let control = &i
                        .active
                        .as_ref()
                        .ok_or_else(|| Error::option("service.interrupted"))?
                        .0;
                    if let Some(name) = r.answer.strip_prefix("rename:") {
                        control.rename_once(name)?;
                    } else {
                        let all = r.answer.strip_suffix("-all");
                        let policy = match all.unwrap_or(&r.answer) {
                            "rename" => Conflict::Rename,
                            "skip" => Conflict::Skip,
                            "newer" => Conflict::Newer,
                            "overwrite" => Conflict::Overwrite,
                            _ => return Err(Error::option("service.conflict")),
                        };
                        control.answer(policy, all.is_some());
                    }
                    i.status = "running".into()
                }
                _ => return Err(Error::option("service.reply")),
            }
            i.request_id = None
        }
        _ => return Err(Error::option("service.unsupported")),
    }
    if let Err(e) = j.save(dir) {
        // 记录失败时停止新的交付，恢复后按实际身份核对已交付成品。
        j.stop();
        return Err(e);
    }
    Ok(j.view())
}
fn serve(mut s: Stream, db: &mut Store, dir: &Path) -> Result<()> {
    let r = serde_json::from_slice(&recv(&mut s, MAX)?)
        .map_err(|_| Error::option("service.invalid"))?;
    let bytes = recv(&mut s, 4096)?;
    let pass = if bytes.is_empty() {
        None
    } else {
        let p = std::str::from_utf8(&bytes).map_err(|_| Error::option("service.password"))?;
        validate_password(p)?;
        Some(Secret::new(p.to_owned()))
    };
    let response = match handle(r, pass, db, dir) {
        Ok(v) => json!({"version":1,"data":v}),
        Err(e) => json!({"version":1,"error":e.message,"code":e.code,"path":e.path}),
    };
    send(&mut s, &response_bytes(&response)?)?;
    #[cfg(windows)]
    s.read_exact(&mut [0])?;
    Ok(())
}
fn response_bytes(response: &Value) -> Result<Vec<u8>> {
    let reply = serde_json::to_vec(response).map_err(io::Error::other)?;
    if reply.len() <= MAX {
        return Ok(reply);
    }
    // An oversized history is not an empty list, a disconnected worker
    // or a reason to resubmit. Individual jobs remain addressable by ID.
    let error = Error::msg(Code::Limit, "service.length");
    Ok(serde_json::to_vec(
        &json!({"version":1,"error":error.message,"code":error.code,"oversize":true}),
    )
    .map_err(io::Error::other)?)
}
pub fn worker() -> Result<()> {
    #[cfg(target_os = "linux")]
    unsafe {
        libc::umask(0o077);
        libc::prctl(libc::PR_SET_DUMPABLE, 0);
    }
    let dir = private(state()?.join("jobs-v1"))?;
    let _pinned_dir = DirGuard::take(&dir, false)?;
    let lock = journal::open_lock(&dir.join("lock"))?;
    #[cfg(target_os = "linux")]
    {
        let path = dir.join("lock");
        super::unix::compatible(&lock, &path)?;
        if !reservation::worker_lock(&lock, false, &path)? {
            return Ok(());
        }
    }
    #[cfg(windows)]
    if let Err(e) = lock.try_lock() {
        return match e {
            fs::TryLockError::WouldBlock => Ok(()),
            fs::TryLockError::Error(e) => Err(e.into()),
        };
    }
    let mut db = Store::restore(&dir)?;
    let mut listener = Listener::bind()?;
    let mut last = Instant::now();
    loop {
        // Service already queued cancellation requests before a deadline.
        let mut drained = false;
        for _ in 0..16 {
            let Some(s) = listener.accept()? else {
                drained = true;
                break;
            };
            let _ = serve(s, &mut db, &dir);
            last = Instant::now();
        }
        let active = db.advance(&dir)?;
        if drained && db.after.pending() {
            db.after
                .tick(&db.jobs, Instant::now(), &mut completion::SystemBackend);
        }
        if active || db.after.pending() {
            last = Instant::now();
        }
        if last.elapsed() > Duration::from_secs(30) {
            break;
        }
        thread::sleep(Duration::from_millis(40));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn large_history_returns_an_explicit_limit_instead_of_a_short_frame() {
    let small = json!({"version":1, "data":[{"id":"ok"}]});
    assert_eq!(
        response_bytes(&small).unwrap(),
        serde_json::to_vec(&small).unwrap()
    );
    let large = json!({"version":1, "data":["x".repeat(MAX)]});
    let bytes = response_bytes(&large).unwrap();
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(reply["code"], "limit");
    assert_eq!(reply["oversize"], true);
    assert!(reply.get("data").is_none());
}

#[cfg(test)]
#[test]
fn delivery_requires_both_identity_and_content() {
    let root = tempfile::tempdir().unwrap();
    let from = root.path().join("source");
    let to = root.path().join("output");
    fs::write(&from, b"actual").unwrap();
    let log = journal::open(root.path(), "sample", 1).unwrap();
    journal::scoped(log, &Control::default(), || {
        journal::deliver(&from, &to, || {
            fs::rename(&from, &to)?;
            Ok(())
        })
    })
    .unwrap();
    let (mut rows, damaged) = journal::load(root.path(), "sample", 1);
    assert!(!damaged);
    let (files, inodes) = scan_files(root.path(), false);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        reconcile(&rows, &files, &inodes, &mut (1024_u64)).confirmed,
        1
    );
    assert_eq!(reconcile(&rows, &files, &inodes, &mut 0).confirmed, 0);
    let expected = rows[1].content_sha256.take();
    for digest in [None, Some("0".repeat(64))] {
        rows[1].content_sha256 = digest;
        let result = reconcile(&rows, &files, &inodes, &mut (1024_u64));
        assert_eq!(result.confirmed, 0);
        assert_eq!(result.review, [to.display().to_string()]);
    }
    rows[1].content_sha256 = expected;
    fs::write(root.path().join("new"), b"actual").unwrap();
    fs::rename(root.path().join("new"), &to).unwrap();
    let (files, inodes) = scan_files(root.path(), false);
    assert_eq!(
        reconcile(&rows, &files, &inodes, &mut (1024_u64)).confirmed,
        0
    );
}

#[test]
fn smart_requests_cannot_run_on_an_older_worker_or_downgrade_to_strict() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("sample.zip");
    fs::write(&source, b"plan identity fixture").unwrap();
    let extract = ExtractRequest {
        selection: Selection::all(),
        dest: dir.path().join("out"),
        conflict: Conflict::Fail,
    };
    let mut plan = Plan::read(source, Some(&extract)).unwrap();
    let Operation::Extract { smart, .. } = &mut plan.op else {
        unreachable!()
    };
    *smart = Some(SmartBinding::Ready([42; 32]));
    let request = |version| Request {
        version,
        action: "submit".into(),
        id: "smart".into(),
        request: String::new(),
        answer: String::new(),
        plans: vec![plan.clone()],
    };
    let mut db = Store::new();
    assert!(handle(request(1), None, &mut db, dir.path()).is_err());
    assert!(db.jobs.is_empty());
    let first = handle(request(2), None, &mut db, dir.path()).unwrap();
    assert_eq!(
        first,
        handle(request(2), None, &mut db, dir.path()).unwrap()
    );
    let job = db.jobs.values().next().unwrap();
    assert_eq!(job.version, 2);
    let on_disk: Value =
        serde_json::from_slice(&fs::read(dir.path().join(format!("{}.json", job.job_id))).unwrap())
            .unwrap();
    assert_eq!(on_disk["version"], 2);
}

#[test]
fn interrupted_publication_tracks_relocated_intent_without_confirming_it() {
    let root = tempfile::tempdir().unwrap();
    let from = root.path().join("before");
    let to = root.path().join("published");
    let moved = root.path().join("relocated");
    fs::write(&from, b"preserved").unwrap();
    let log = journal::open(root.path(), "example", 1).unwrap();
    journal::scoped(log, &Control::default(), || {
        journal::deliver(&from, &to, || {
            fs::rename(&from, &to)?;
            Ok(())
        })
    })
    .unwrap();
    let path = journal::path(root.path(), "example", 1);
    let bytes = fs::read(&path).unwrap();
    // Simulate a crash after the rename and during the second log write.
    let cut = bytes.iter().position(|&b| b == b'\n').unwrap() + 12;
    fs::write(path, &bytes[..cut]).unwrap();
    fs::rename(&to, &moved).unwrap();
    let (rows, damaged) = journal::load(root.path(), "example", 1);
    assert!(damaged);
    assert_eq!(rows.len(), 1);
    let (files, inodes) = scan_files(root.path(), false);
    let rec = reconcile(&rows, &files, &inodes, &mut 1024);
    assert_eq!(rec.confirmed, 0);
    assert_eq!(rec.review, [moved.display().to_string()]);
    assert_eq!(rec.unresolved, 0);
    assert_eq!(fs::read(moved).unwrap(), b"preserved");
}

#[test]
fn durable_retry_cannot_lose_its_last_link_if_parent_save_fails() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("sample.zip");
    fs::write(&source, b"placeholder").unwrap();
    let mut store = Store::new();
    let request = |action: &str, id: &str| Request {
        version: 3,
        action: action.into(),
        id: id.into(),
        request: String::new(),
        answer: String::new(),
        plans: vec![],
    };
    let mut submit = request("submit", "original");
    submit.plans.push(Plan::read(source, None).unwrap());
    let info = handle(submit, None, &mut store, dir.path()).unwrap();
    let parent = info["job_id"].as_str().unwrap();
    let old = store.jobs.get_mut(parent).unwrap();
    old.children[0].status = "failed".into();
    old.save(dir.path()).unwrap();
    let target = dir.path().join(format!("{parent}.json"));
    let backup = dir.path().join("saved");
    fs::rename(&target, &backup).unwrap();
    fs::create_dir(&target).unwrap();
    let accepted = handle(request("retry", parent), None, &mut store, dir.path()).unwrap();
    let child = accepted["job_id"].as_str().unwrap();
    assert_eq!(accepted["retry_index_pending"], true);
    assert_eq!(
        handle(request("retry", parent), None, &mut store, dir.path()).unwrap()["job_id"],
        child
    );
    handle(request("cancel", child), None, &mut store, dir.path()).unwrap();
    assert!(handle(request("clear", child), None, &mut store, dir.path()).is_err());
    assert!(dir.path().join(format!("{child}.json")).is_file());
    fs::remove_dir(&target).unwrap();
    fs::rename(backup, target).unwrap();
    handle(request("clear", child), None, &mut store, dir.path()).unwrap();
    let mut restored = Store::restore(dir.path()).unwrap();
    assert!(handle(request("retry", parent), None, &mut restored, dir.path()).is_err());
    assert_eq!(restored.jobs.len(), 1);
}
