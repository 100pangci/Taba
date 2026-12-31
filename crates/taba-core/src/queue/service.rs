//! 单写者：所有状态转换、答复和持久化均由同一事件循环串行处理。
use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    process::{Command, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;
const MAX: usize = 8 * 1024 * 1024;
fn uid() -> u32 {
    unsafe { libc::geteuid() }
}
fn private(dir: PathBuf) -> Result<PathBuf> {
    if !dir.is_absolute() {
        return Err(Error::option("service.absolute"));
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let m = dir.symlink_metadata()?;
    if !m.is_dir() || m.uid() != uid() || m.mode() & 0o077 != 0 || dir.canonicalize()? != dir {
        return Err(Error::msg(Code::Permission, "service.permissions"));
    }
    Ok(dir)
}
fn xdg(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}
fn state() -> Result<PathBuf> {
    private(
        xdg("XDG_STATE_HOME")
            .or_else(|| xdg("HOME").map(|h| h.join(".local/state")))
            .ok_or_else(|| Error::option("service.state"))?
            .join("taba"),
    )
}
fn socket() -> Result<PathBuf> {
    let d = if let Some(r) = xdg("XDG_RUNTIME_DIR") {
        private(private(r)?.join("taba"))?
    } else {
        private(PathBuf::from(format!("/tmp/taba-{}", uid())))?
    };
    let hash = sha256_hex(state()?.as_os_str().as_encoded_bytes());
    Ok(d.join(format!("v1-{}.sock", &hash[..16])))
}
fn peer(s: &UnixStream) -> Result<()> {
    let mut u: libc::ucred = unsafe { std::mem::zeroed() };
    let mut n = std::mem::size_of_val(&u) as libc::socklen_t;
    // SO_PEERCRED 由内核在连接时记录，不信任报文中的身份。
    if unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut u as *mut libc::ucred).cast(),
            &mut n,
        )
    } != 0
        || u.uid != uid()
    {
        return Err(Error::msg(Code::Permission, "service.identity"));
    }
    s.set_read_timeout(Some(Duration::from_secs(4)))?;
    s.set_write_timeout(Some(Duration::from_secs(4)))?;
    Ok(())
}
fn send(s: &mut UnixStream, bytes: &[u8]) -> Result<()> {
    if bytes.len() > MAX {
        return Err(Error::msg(Code::Limit, "service.length"));
    }
    s.write_all(&(bytes.len() as u32).to_be_bytes())?;
    s.write_all(bytes)?;
    Ok(())
}
fn recv(s: &mut UnixStream, max: usize) -> Result<Zeroizing<Vec<u8>>> {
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
fn start() -> Result<()> {
    // A portable binary can be renamed. Re-launch the current executable
    // without selecting a different build from the same directory.
    let exe = env::current_exe()?;
    let running = fs::metadata("/proc/self/exe")?;
    let path = fs::symlink_metadata(&exe)?;
    if !path.is_file() || (path.dev(), path.ino()) != (running.dev(), running.ino()) {
        return Err(Error::msg(Code::Changed, "engine.changed").at(&exe));
    }
    let mut service = Command::new("/usr/bin/systemd-run");
    service.args([
        "--user",
        "--quiet",
        "--collect",
        "--service-type=exec",
        "--property=UMask=0077",
        "--property=LimitCORE=0",
        "--property=StandardOutput=null",
        "--property=StandardError=null",
    ]);
    for key in [
        "XDG_STATE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_RUNTIME_DIR",
        "TABA_RAR",
        "HOME",
    ] {
        if let Some(p) = xdg(key) {
            service.arg(format!("--setenv={key}={}", p.display()));
        }
    }
    if xdg("XDG_RUNTIME_DIR").is_some()
        && service
            .arg(&exe)
            .arg("__worker")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    {
        return Ok(());
    }
    let mut cmd = Command::new(exe);
    cmd.arg("__worker")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    thread::spawn(move || child.wait());
    Ok(())
}
fn connect() -> Result<UnixStream> {
    let p = socket()?;
    for i in 0..100 {
        if let Ok(m) = p.symlink_metadata()
            && (!m.file_type().is_socket() || m.uid() != uid() || m.mode() & 0o077 != 0)
        {
            return Err(Error::msg(Code::Permission, "service.socket"));
        }
        match UnixStream::connect(&p) {
            Ok(s) => {
                peer(&s)?;
                return Ok(s);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) => {}
            Err(e) => return Err(e.into()),
        }
        if i == 0 {
            start()?
        }
        thread::sleep(Duration::from_millis(30));
    }
    Err(Error::msg(Code::Io, "service.connect"))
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
    let mut s = connect()?;
    let bytes = serde_json::to_vec(&req).map_err(|_| Error::option("service.path"))?;
    send(&mut s, &bytes)?;
    send(&mut s, password.unwrap_or_default().as_bytes())?;
    let v: Value = serde_json::from_slice(&recv(&mut s, MAX)?)
        .map_err(|_| Error::option("service.protocol"))?;
    if v["version"] != 1 {
        return Err(Error::option("service.version"));
    }
    if let Some(e) = v["error"].as_str() {
        // v1 旧 worker 不带错误码，保留原有冲突响应；写满不能误报为可覆盖冲突。
        let code = if v["code"] == "space" {
            Code::Space
        } else if v["code"] == "changed" {
            Code::Changed
        } else {
            Code::Conflict
        };
        return Err(Error::new(code, e));
    }
    Ok(v["data"].clone())
}
// An older worker ignores unknown serde fields. Version only requests and
// persisted jobs which require features the original worker cannot honor.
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
            version: plan_version(&plans),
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
            version: 1,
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
    File::open("/dev/urandom")?.read_exact(&mut b)?;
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
    #[serde(skip)]
    password: Option<Secret>,
    #[serde(skip)]
    active: Option<(Control, JoinHandle<Result<Report>>)>,
    // 恢复时按实际文件身份核对出的待复核路径；仅在内存中，不写回敏感名称。
    #[serde(skip)]
    review: Vec<String>,
    #[serde(skip)]
    scope: std::sync::OnceLock<Option<HashSet<[u8; 32]>>>,
}
#[derive(Serialize, Deserialize)]
struct Job {
    version: u8,
    job_id: String,
    key: String,
    fingerprint: String,
    attempt: u32,
    parent: Option<String>,
    created: u64,
    paused: bool,
    children: Vec<Item>,
}
impl Item {
    // 只在同一目标下确有待决项时建立一次临时索引。不把解密名称写进任务库。
    fn roots(&self) -> Option<&HashSet<[u8; 32]>> {
        self.scope
            .get_or_init(|| {
                let Operation::Extract {
                    selection,
                    conflict,
                    smart: None,
                    encoding: None,
                } = &self.plan.op
                else {
                    return None;
                };
                if *conflict == Conflict::Rename {
                    return None;
                }
                let c = Control::default();
                let a = list(&self.plan.source, None, &c).ok()?;
                if a.entries.len() > 10_000 {
                    return None;
                }
                let selection = selection.resolve(&a, &c).ok()?;
                let mapped = crate::extract::map_with_control(&a, &selection, Some(&c)).ok()?;
                let mut roots = HashSet::new();
                for m in mapped {
                    let first = m.output.split('/').next().filter(|s| !s.is_empty())?;
                    // 改名可能写入同系列的“名称 (2).扩展名”，按整个系列保守串行。
                    let family = first
                        .split(" (")
                        .next()
                        .unwrap_or(first)
                        .split('.')
                        .next()
                        .unwrap_or(first);
                    roots.insert(Sha256::digest(key(family)).into());
                }
                Some(roots)
            })
            .as_ref()
    }
    fn overlaps(&self, other: &Self) -> bool {
        let (Some(a), Some(b)) = (&self.plan.dest, &other.plan.dest) else {
            return false;
        };
        if a != b {
            return a.starts_with(b) || b.starts_with(a);
        }
        match (self.roots(), other.roots()) {
            (Some(left), Some(right)) => !left.is_disjoint(right),
            _ => true,
        }
    }
    fn pending(&self) -> bool {
        matches!(
            self.status.as_str(),
            "queued" | "running" | "password" | "conflict"
        )
    }
    fn view(&self) -> Value {
        let mut v = json!({"id":self.id,"source":self.plan.source,"dest":self.plan.dest,"status":self.status,"request_id":self.request_id,"error":self.error,"result":self.result,"bytes":self.bytes});
        if !self.review.is_empty() {
            v["review"] = json!(self.review);
        }
        if let Some((c, _)) = &self.active {
            let p = c.snapshot();
            v["phase"] = json!(p.phase.label());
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
    fn tick(&mut self) -> Result<bool> {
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
        json!({"job_id":self.job_id,"query":format!("taba jobs show {} --json",self.job_id),"request_id":self.key,"attempt":self.attempt,"parent":self.parent,"created":self.created,"status":self.status(),"children":self.children.iter().map(Item::view).collect::<Vec<_>>()})
    }
    fn save(&self, dir: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut tmp, self).map_err(io::Error::from)?;
        tmp.as_file().sync_all()?;
        tmp.persist(dir.join(format!("{}.json", self.job_id)))
            .map_err(|e| e.error)?;
        File::open(dir)?.sync_all()?;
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
    fn tick(&mut self, dir: &Path) -> Result<()> {
        let mut changed = false;
        for i in &mut self.children {
            changed |= i.tick()?
        }
        if changed && let Err(e) = self.save(dir) {
            self.stop();
            return Err(e);
        }
        if self.paused
            || self.children.iter().any(|i| i.status == "running")
            || self.children.iter().filter(|i| i.active.is_some()).count() >= 8
        {
            return Ok(());
        }
        let Some(idx) = self.children.iter().position(|i| {
            i.status == "queued"
                && !self.children.iter().any(|other| {
                    matches!(other.status.as_str(), "conflict" | "password") && i.overlaps(other)
                })
        }) else {
            return Ok(());
        };
        let item_id = self.children[idx].id;
        let log = match journal::open(dir, &self.job_id, item_id) {
            Ok(log) => log,
            Err(e) => {
                // 单项无法建立交付记录时只终止该项，不拖垮整个后台任务。
                let i = &mut self.children[idx];
                i.status = "failed".into();
                i.error = Some(Language::Chinese.format("error.record", &[("reason", &e.message)]));
                self.save(dir)?;
                return Ok(());
            }
        };
        self.children[idx].status = "running".into();
        self.save(dir)?;
        let i = &mut self.children[idx];
        let plan = i.plan.clone();
        let pass = i.password.take();
        let c = Control::default();
        let control = c.clone();
        i.active = Some((
            c,
            thread::spawn(move || {
                journal::scoped(log, &control, || {
                    run(&plan, pass.as_ref().map(|s| s.as_str()), &control)
                })
            }),
        ));
        Ok(())
    }
}
type Store = BTreeMap<String, Job>;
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
        let Ok(dir) = guard.leaf().metadata() else {
            continue;
        };
        if !visited.insert((dir.dev(), dir.ino())) {
            continue;
        }
        let Ok(entries) = fs::read_dir(guard.anchor()) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > SCAN_LIMIT {
                return (by_path, by_inode);
            }
            let Ok(m) = entry.metadata() else { continue };
            let child = path.join(entry.file_name());
            if recursive && m.is_dir() && m.dev() == dir.dev() {
                stack.push(child);
                continue;
            }
            if !m.is_file() {
                continue;
            }
            let Some(text) = child.to_str() else { continue };
            let hash = name_id(text);
            by_inode.insert((m.dev(), m.ino()), hash.clone());
            by_path.insert(
                hash,
                ScanEntry {
                    path: child,
                    device: m.dev(),
                    inode: m.ino(),
                    bytes: m.len(),
                    ctime: [m.ctime(), m.ctime_nsec()],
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
    let mut intents: HashSet<&str> = HashSet::new();
    for r in rows {
        if r.event == "published" {
            published.insert(&r.target_sha256, r);
        } else {
            intents.insert(&r.target_sha256);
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
    for h in intents {
        if !published.contains_key(h) {
            if let Some(e) = files.get(h) {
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

fn handle(mut r: Request, pass: Option<Secret>, db: &mut Store, dir: &Path) -> Result<Value> {
    if r.version
        != if r.action == "submit" {
            plan_version(&r.plans)
        } else {
            1
        }
    {
        return Err(Error::option("service.incompatible"));
    }
    if r.action == "list" {
        let mut rows = db.values().collect::<Vec<_>>();
        rows.sort_by_key(|j| std::cmp::Reverse(j.created));
        return Ok(Value::Array(rows.into_iter().map(Job::view).collect()));
    }
    let mut parent = None;
    let mut attempt = 1;
    if r.action == "clear" {
        let j = db
            .get(&r.id)
            .ok_or_else(|| Error::option("service.missing"))?;
        if j.children.iter().any(Item::pending) {
            return Err(Error::option("service.clear"));
        }
        fs::remove_file(dir.join(format!("{}.json", j.job_id)))?;
        for i in &j.children {
            // 只清理任务记录和交付清单，绝不删除已产出的成品。
            let _ = fs::remove_file(journal::path(dir, &j.job_id, i.id));
        }
        File::open(dir)?.sync_all()?;
        db.remove(&r.id);
        return Ok(json!({"cleared":r.id}));
    }
    if r.action == "retry" {
        let j = db
            .get(&r.id)
            .ok_or_else(|| Error::option("service.original"))?;
        parent = Some(j.job_id.clone());
        attempt = j.attempt + 1;
        for i in &j.children {
            if (matches!(i.status.as_str(), "failed" | "interrupted")
                || (!r.answer.is_empty() && i.status == "cancelled"))
                && (r.answer.is_empty() || r.answer == i.id.to_string())
            {
                let mut p = i.plan.clone();
                if let Operation::Extract { conflict, .. } = &mut p.op
                    && matches!(conflict, Conflict::Overwrite | Conflict::Newer)
                {
                    *conflict = Conflict::Ask
                }
                if let Err(e) = p.refresh() {
                    p.diagnostic = Some(e.message)
                }
                if p.identities != i.plan.identities && r.request != "confirm" {
                    return Err(Error::msg(Code::Changed, "service.changed"));
                }
                r.plans.push(p)
            }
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
        let version = plan_version(&r.plans);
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
                active: None,
                review: Vec::new(),
                scope: Default::default(),
            })
            .collect();
        let j = Job {
            version,
            job_id: job_id.clone(),
            key: r.id,
            fingerprint,
            attempt,
            parent,
            created: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            paused: false,
            children,
        };
        j.save(dir)?;
        let v = j.view();
        db.insert(job_id, j);
        return Ok(v);
    }
    let j = db
        .get_mut(&r.id)
        .ok_or_else(|| Error::option("service.missing"))?;
    match r.action.as_str() {
        "show" => return Ok(j.view()),
        "pause" | "resume" => {
            j.paused = r.action == "pause";
            for i in &j.children {
                if let Some((c, _)) = &i.active {
                    if j.paused { c.pause() } else { c.resume() }
                }
            }
        }
        "cancel" => {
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
                    let all = r.answer.strip_suffix("-all");
                    let policy = match all.unwrap_or(&r.answer) {
                        "rename" => Conflict::Rename,
                        "skip" => Conflict::Skip,
                        "newer" => Conflict::Newer,
                        "overwrite" => Conflict::Overwrite,
                        _ => return Err(Error::option("service.conflict")),
                    };
                    i.active
                        .as_ref()
                        .ok_or_else(|| Error::option("service.interrupted"))?
                        .0
                        .answer(policy, all.is_some());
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
fn serve(mut s: UnixStream, db: &mut Store, dir: &Path) -> Result<()> {
    peer(&s)?;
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
        Err(e) => json!({"version":1,"error":e.message,"code":e.code}),
    };
    send(
        &mut s,
        &serde_json::to_vec(&response).map_err(io::Error::other)?,
    )
}
pub fn worker() -> Result<()> {
    unsafe {
        libc::umask(0o077);
        libc::prctl(libc::PR_SET_DUMPABLE, 0);
    }
    let dir = private(state()?.join("jobs-v1"))?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(dir.join("lock"))?;
    if let Err(e) = lock.try_lock() {
        return match e {
            fs::TryLockError::WouldBlock => Ok(()),
            fs::TryLockError::Error(e) => Err(e.into()),
        };
    }
    // 限制启动期间的额外内容读取，超出预算一律列为待复核。
    let mut remaining = 128 * 1024 * 1024;
    let mut db = Store::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() || entry.path().extension() != Some("json".as_ref()) {
            continue;
        }
        // 无法解析或版本不符的记录保留原文件并跳过，避免单条损坏拖垮整个任务库。
        let parsed = File::open(entry.path()).and_then(|f| {
            serde_json::from_reader::<_, Job>(f.take(32 * 1024 * 1024)).map_err(io::Error::other)
        });
        let mut job = match parsed {
            Ok(job) => job,
            Err(_) => continue,
        };
        if job.job_id.len() != 32
            || !job.job_id.bytes().all(|b| b.is_ascii_hexdigit())
            || !matches!(job.version, 1 | 2)
            || job.version == 1 && job.children.iter().any(|child| extended(&child.plan))
            || entry.file_name() != format!("{}.json", job.job_id).as_str()
        {
            continue;
        }
        let mut changed = false;
        for i in &mut job.children {
            let log = journal::path(&dir, &job.job_id, i.id);
            let recorded = log.symlink_metadata().is_ok_and(|m| m.len() > 0);
            if i.status == "password" {
                i.request_id = Some(random()?);
                changed = true;
            } else if recorded
                // Interrupted jobs have no final report. A normal partial
                // delivery always has a report, in both old and new databases.
                && (i.pending() || (i.status == "partial" && i.result.is_null()))
            {
                // 依据逐项交付清单和实际文件身份核对，不重放也不覆盖已完成项。
                let rows = journal::load(&dir, &job.job_id, i.id);
                let (files, inodes) = scan_root(&i.plan)
                    .map(|r| scan_files(&r, matches!(i.plan.op, Operation::Extract { .. })))
                    .unwrap_or_default();
                let rec = reconcile(&rows, &files, &inodes, &mut remaining);
                i.review = rec.review;
                if i.pending() {
                    i.status = "partial".into();
                }
                // v1 workers persist a language-invariant message. Clients only
                // localize this historical field at presentation time.
                let error = Language::Chinese.format(
                    "error.stopped",
                    &[
                        ("done", &rec.confirmed.to_string()),
                        ("pending", &(i.review.len() + rec.unresolved).to_string()),
                    ],
                );
                if i.error.as_deref() != Some(error.as_str()) {
                    i.error = Some(error);
                    changed = true;
                }
                if i.request_id.is_some() {
                    i.request_id = None;
                    changed = true;
                }
            } else if i.pending() {
                i.status = "interrupted".into();
                i.request_id = None;
                changed = true;
            }
        }
        if changed {
            job.save(&dir)?
        }
        db.insert(job.job_id.clone(), job);
    }
    let path = socket()?;
    if let Ok(m) = path.symlink_metadata() {
        if !m.file_type().is_socket() || m.uid() != uid() {
            return Err(Error::option("service.busy"));
        }
        fs::remove_file(&path)?
    }
    let listener = UnixListener::bind(&path)?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let mut last = Instant::now();
    loop {
        match listener.accept() {
            Ok((s, _)) => {
                let _ = serve(s, &mut db, &dir);
                last = Instant::now()
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
        for j in db.values_mut() {
            if j.children.iter().any(Item::pending) {
                last = Instant::now();
                j.tick(&dir)?
            }
        }
        if last.elapsed() > Duration::from_secs(30) {
            break;
        }
        thread::sleep(Duration::from_millis(40));
    }
    fs::remove_file(path)?;
    Ok(())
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
    let mut rows = journal::load(root.path(), "sample", 1);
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
    assert!(db.is_empty());
    let first = handle(request(2), None, &mut db, dir.path()).unwrap();
    assert_eq!(
        first,
        handle(request(2), None, &mut db, dir.path()).unwrap()
    );
    let job = db.values().next().unwrap();
    assert_eq!(job.version, 2);
    let on_disk: Value =
        serde_json::from_slice(&fs::read(dir.path().join(format!("{}.json", job.job_id))).unwrap())
            .unwrap();
    assert_eq!(on_disk["version"], 2);
}
