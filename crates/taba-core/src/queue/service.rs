//! 单写者：所有状态转换、答复和持久化均由同一事件循环串行处理。
use super::*;
use serde_json::{Value, json};

use std::{
    collections::BTreeMap,
    env,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt},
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
        return Err(Error::invalid("XDG 路径必须是绝对路径"));
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let m = dir.symlink_metadata()?;
    if !m.is_dir() || m.uid() != uid() || m.mode() & 0o077 != 0 || dir.canonicalize()? != dir {
        return Err(Error::new(
            Code::Permission,
            "任务目录必须由本人持有，权限 0700，且不能含链接",
        ));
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
            .ok_or_else(|| Error::invalid("未设置状态目录"))?
            .join("taba"),
    )
}
fn socket() -> Result<PathBuf> {
    let d = if let Some(r) = xdg("XDG_RUNTIME_DIR") {
        private(private(r)?.join("taba"))?
    } else {
        private(PathBuf::from(format!("/tmp/taba-{}", uid())))?
    };
    let hash = Sha256::digest(state()?.as_os_str().as_encoded_bytes());
    Ok(d.join(format!("v1-{}.sock", &format!("{hash:x}")[..16])))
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
        return Err(Error::new(Code::Permission, "任务连接身份不符"));
    }
    s.set_read_timeout(Some(Duration::from_secs(4)))?;
    s.set_write_timeout(Some(Duration::from_secs(4)))?;
    Ok(())
}
fn send(s: &mut UnixStream, bytes: &[u8]) -> Result<()> {
    if bytes.len() > MAX {
        return Err(Error::new(Code::Limit, "任务消息过长"));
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
        return Err(Error::new(Code::Limit, "任务消息过长"));
    }
    let mut bytes = Zeroizing::new(vec![0; size]);
    s.read_exact(&mut bytes)?;
    Ok(bytes)
}
fn start() -> Result<()> {
    let exe = env::current_exe()?.with_file_name("taba");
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
            return Err(Error::new(Code::Permission, "任务套接字不安全"));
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
    Err(Error::new(
        Code::Io,
        "无法连接本机任务进程，请检查状态目录、版本和用户会话",
    ))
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
    let bytes = serde_json::to_vec(&req).map_err(|_| Error::invalid("无法表示任务路径"))?;
    send(&mut s, &bytes)?;
    send(&mut s, password.unwrap_or_default().as_bytes())?;
    let v: Value =
        serde_json::from_slice(&recv(&mut s, MAX)?).map_err(|_| Error::invalid("任务协议错误"))?;
    if v["version"] != 1 {
        return Err(Error::invalid("任务协议版本不兼容"));
    }
    if let Some(e) = v["error"].as_str() {
        return Err(Error::new(Code::Conflict, e));
    }
    Ok(v["data"].clone())
}
pub fn submit(plans: Vec<Plan>, key: Option<String>, password: Option<&str>) -> Result<Value> {
    call(
        Request {
            version: 1,
            action: "submit".into(),
            id: key.unwrap_or(random()?),
            request: String::new(),
            answer: String::new(),
            plans,
        },
        password,
    )
}
pub fn jobs(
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
    fn pending(&self) -> bool {
        matches!(
            self.status.as_str(),
            "queued" | "running" | "password" | "conflict"
        )
    }
    fn view(&self) -> Value {
        let mut v = json!({"id":self.id,"source":self.plan.source,"dest":self.plan.dest,"status":self.status,"request_id":self.request_id,"error":self.error,"result":self.result,"bytes":self.bytes});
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
                v["collision"] = json!({"path":x.path,"incoming":x.incoming,"existing":x.existing,"type_mismatch":x.type_mismatch})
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
        serde_json::to_writer(&mut tmp, self).map_err(io::Error::other)?;
        tmp.as_file().sync_all()?;
        tmp.persist(dir.join(format!("{}.json", self.job_id)))
            .map_err(|e| e.error)?;
        File::open(dir)?.sync_all()?;
        Ok(())
    }
    fn tick(&mut self, dir: &Path) -> Result<()> {
        let mut changed = false;
        for i in &mut self.children {
            changed |= i.tick()?
        }
        if changed {
            self.save(dir)?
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
                    matches!(other.status.as_str(), "conflict" | "password")
                        && i.plan.dest.is_some()
                        && other.plan.dest == i.plan.dest
                })
        }) else {
            return Ok(());
        };
        self.children[idx].status = "running".into();
        self.save(dir)?;
        let i = &mut self.children[idx];
        let plan = i.plan.clone();
        let pass = i.password.take();
        let log = journal::open(dir, &self.job_id, i.id)?;
        let c = Control::default();
        let control = c.clone();
        i.active = Some((
            c,
            thread::spawn(move || {
                journal::scoped(log, || {
                    run(&plan, pass.as_ref().map(|s| s.as_str()), &control)
                })
            }),
        ));
        Ok(())
    }
}
type Store = BTreeMap<String, Job>;
fn handle(mut r: Request, pass: Option<Secret>, db: &mut Store, dir: &Path) -> Result<Value> {
    if r.version != 1 {
        return Err(Error::invalid("协议版本不兼容"));
    }
    if r.action == "list" {
        let mut rows = db.values().collect::<Vec<_>>();
        rows.sort_by_key(|j| std::cmp::Reverse(j.created));
        return Ok(Value::Array(rows.into_iter().map(Job::view).collect()));
    }
    let mut parent = None;
    let mut attempt = 1;
    if r.action == "clear" {
        let j = db.get(&r.id).ok_or_else(|| Error::invalid("任务不存在"))?;
        if j.status() != "completed" {
            return Err(Error::invalid("只能清除已完成记录"));
        }
        fs::remove_file(dir.join(format!("{}.json", j.job_id)))?;
        for i in &j.children {
            let _ = fs::remove_file(dir.join(format!("{}-{}.delivery", j.job_id, i.id)));
        }
        File::open(dir)?.sync_all()?;
        db.remove(&r.id);
        return Ok(json!({"cleared":r.id}));
    }
    if r.action == "retry" {
        let j = db
            .get(&r.id)
            .ok_or_else(|| Error::invalid("找不到原任务"))?;
        parent = Some(j.job_id.clone());
        attempt = j.attempt + 1;
        for i in &j.children {
            if (matches!(i.status.as_str(), "failed" | "interrupted")
                || (!r.answer.is_empty() && i.status == "cancelled"))
                && (r.answer.is_empty() || r.answer == i.id.to_string())
            {
                let mut p = i.plan.clone();
                if let Operation::Extract { conflict, .. } = &mut p.op
                    && *conflict == Conflict::Overwrite
                {
                    *conflict = Conflict::Ask
                }
                if let Err(e) = p.refresh() {
                    p.diagnostic = Some(e.message)
                }
                if p.identities != i.plan.identities && r.request != "confirm" {
                    return Err(Error::new(
                        Code::Changed,
                        "来源变化，请核对后用 --confirm-changed 重试",
                    ));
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
            return Err(Error::new(Code::Limit, "最多同时保留 16 个活动任务"));
        }
        if r.id.is_empty() || r.id.len() > 128 || r.plans.is_empty() || r.plans.len() > 10000 {
            return Err(Error::invalid("无可执行项或任务超过上限"));
        }
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&r.plans).map_err(io::Error::other)?)
        );
        if let Some(j) = db.values().find(|j| j.key == r.id) {
            if fingerprint != j.fingerprint {
                return Err(Error::invalid("请求 ID 已被不同计划使用"));
            }
            return Ok(j.view());
        }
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
            })
            .collect();
        let j = Job {
            version: 1,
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
        .ok_or_else(|| Error::invalid("任务不存在"))?;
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
                return Err(Error::invalid("子项不存在"));
            }
        }
        "resolve" | "password" => {
            let i = j
                .children
                .iter_mut()
                .find(|i| i.request_id.as_ref() == Some(&r.request))
                .ok_or_else(|| Error::invalid("请求已过期，请重新查看任务"))?;
            match (i.status.as_str(), r.action.as_str()) {
                ("password", "password") if pass.is_some() => {
                    i.password = pass;
                    i.status = "queued".into();
                    i.error = None
                }
                ("conflict", "resolve") => {
                    let policy = match r.answer.as_str() {
                        "rename" => Conflict::Rename,
                        "skip" => Conflict::Skip,
                        "overwrite" => Conflict::Overwrite,
                        _ => return Err(Error::invalid("请选择 rename、skip 或 overwrite")),
                    };
                    i.active
                        .as_ref()
                        .ok_or_else(|| Error::invalid("任务已中断"))?
                        .0
                        .answer(policy, false);
                    i.status = "running".into()
                }
                _ => return Err(Error::invalid("答复与当前请求不符")),
            }
            i.request_id = None
        }
        _ => return Err(Error::invalid("不支持的任务命令")),
    }
    j.save(dir)?;
    Ok(j.view())
}
fn serve(mut s: UnixStream, db: &mut Store, dir: &Path) -> Result<()> {
    peer(&s)?;
    let r = serde_json::from_slice(&recv(&mut s, MAX)?).map_err(|_| Error::invalid("无效任务"))?;
    let bytes = recv(&mut s, 4096)?;
    let pass = if bytes.is_empty() {
        None
    } else {
        let p = std::str::from_utf8(&bytes).map_err(|_| Error::invalid("口令编码错误"))?;
        validate_password(p)?;
        Some(Secret::new(p.to_owned()))
    };
    let response = match handle(r, pass, db, dir) {
        Ok(v) => json!({"version":1,"data":v}),
        Err(e) => json!({"version":1,"error":e.message}),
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
    let mut db = Store::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() || entry.path().extension() != Some("json".as_ref()) {
            continue;
        }
        let mut job: Job =
            serde_json::from_reader(File::open(entry.path())?.take(32 * 1024 * 1024))
                .map_err(|_| Error::invalid("任务记录损坏，保留现场"))?;
        if job.job_id.len() != 32
            || !job.job_id.bytes().all(|b| b.is_ascii_hexdigit())
            || job.version != 1
            || entry.file_name() != format!("{}.json", job.job_id).as_str()
        {
            return Err(Error::invalid("任务版本或标识错误"));
        }
        let mut changed = false;
        for i in &mut job.children {
            if i.status == "password" {
                i.request_id = Some(random()?);
                changed = true
            } else if i.pending() {
                let log = dir.join(format!("{}-{}.delivery", job.job_id, i.id));
                if log.symlink_metadata().is_ok_and(|m| m.len() > 0) {
                    i.status = "partial".into();
                    i.error = Some("交付期间中断，请核查日志和成品，禁止自动重放".into())
                } else {
                    i.status = "interrupted".into();
                }
                i.request_id = None;
                changed = true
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
            return Err(Error::invalid("套接字被占用"));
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
