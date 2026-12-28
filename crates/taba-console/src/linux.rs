use super::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
#[derive(Args)]
pub struct Jobs {
    #[arg(value_parser=["list","show","pause","resume","cancel","resolve","password","wait","retry","clear"])]
    action: String,
    id: Option<String>,
    #[arg(long)]
    request: Option<String>,
    #[arg(long="action",value_parser=["rename","skip","overwrite"])]
    action_answer: Option<String>,
    #[arg(long)]
    child: Option<usize>,
    #[arg(long, conflicts_with = "child")]
    failed_only: bool,
    #[arg(long)]
    confirm_changed: bool,
    #[arg(long, default_value_t = 30)]
    timeout: u64,
    #[arg(long)]
    password_stdin: bool,
    #[arg(long)]
    json: bool,
}
#[derive(Args)]
pub struct Batch {
    #[arg(value_parser=["extract","test"])]
    action: String,
    #[arg(required=true,num_args=1..)]
    sources: Vec<PathBuf>,
    #[arg(long, conflicts_with = "recursive", help = "仅扫描目录当前层")]
    scan: bool,
    #[arg(long, help = "递归扫描，不跟随链接")]
    recursive: bool,
    #[arg(long)]
    dest: Option<PathBuf>,
    #[arg(long,default_value="per-archive",value_parser=["per-archive","beside","preserve","merge"])]
    layout: String,
    #[arg(long,default_value="fail",value_parser=["fail","rename","skip","overwrite","ask"])]
    on_conflict: String,
    #[arg(long, conflicts_with = "background")]
    dry_run: bool,
    #[command(flatten)]
    common: Common,
}
pub(super) fn extra(v: Value) -> Response {
    Response {
        data: Payload::Extra(v),
        partial: false,
    }
}
pub(super) fn accept(plans: Vec<queue::Plan>, common: &Common) -> Result<Response> {
    let secret = password(common.password_stdin)?;
    Ok(extra(queue::submit(
        plans,
        common.request_id.clone(),
        secret.as_ref().map(|p| p.as_str()),
    )?))
}
pub(super) fn manage(a: Jobs, c: &Control) -> Result<Response> {
    let id = a.id.unwrap_or_default();
    if (a.action == "list") != id.is_empty() {
        return Err(Error::invalid("除 list 外必须指定任务 ID"));
    }
    if (a.action == "password") != a.password_stdin {
        return Err(Error::invalid("仅 jobs password 需要 --password-stdin"));
    }
    let pass = password(a.password_stdin)?;
    let req = if a.action == "retry" && a.confirm_changed {
        "confirm"
    } else {
        a.request.as_deref().unwrap_or_default()
    };
    let answer = match a.action.as_str() {
        "resolve" => a.action_answer.unwrap_or_default(),
        "retry" | "cancel" => a.child.map(|n| n.to_string()).unwrap_or_default(),
        _ => String::new(),
    };
    if a.action != "wait" {
        return Ok(extra(queue::jobs(
            &a.action,
            &id,
            req,
            &answer,
            pass.as_ref().map(|p| p.as_str()),
        )?));
    }
    let start = Instant::now();
    loop {
        c.check()?;
        let mut v = queue::jobs("show", &id, "", "", None)?;
        let exit = match v["status"].as_str() {
            Some("completed") => 0,
            Some("cancelled") => 130,
            Some("partial" | "password" | "conflict") => 4,
            Some("failed" | "interrupted") => 1,
            _ if start.elapsed().as_secs() >= a.timeout => {
                v["timeout"] = json!(true);
                4
            }
            _ => {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        v["exit_code"] = json!(exit);
        return Ok(extra(v));
    }
}
pub(super) fn batch_command(mut a: Batch, c: &Control) -> Result<Response> {
    if a.action == "extract" && a.layout == "beside" && a.dest.is_none() {
        a.dest = Some(PathBuf::from("."))
    }
    if (a.action == "extract") != a.dest.is_some() {
        return Err(Error::invalid("批量解压需要 --dest，批量测试不得指定输出"));
    }
    let conflict = match a.on_conflict.as_str() {
        "rename" => Conflict::Rename,
        "skip" => Conflict::Skip,
        "overwrite" => Conflict::Overwrite,
        "ask" if a.common.background => Conflict::Ask,
        "ask" => return Err(Error::invalid("仅后台支持等待询问")),
        _ => Conflict::Fail,
    };
    let plans = queue::batch(
        a.sources,
        a.dest,
        &a.layout,
        a.scan,
        a.recursive,
        conflict,
        c,
    )?;
    if a.common.background {
        return accept(plans, &a.common);
    }
    let secret = password(a.common.password_stdin)?;
    let pass = secret.as_ref().map(|s| s.as_str());
    let mut rows = vec![];
    let mut mapped = std::collections::HashSet::new();
    let mut failures = 0;
    let mut partial = false;
    let mut cancelled = false;
    let mut code = 1;
    for (n, p) in plans.iter().enumerate() {
        let mut row = json!({"id":n+1,"source":p.source,"dest":p.dest,"members":p.members,"bytes":p.bytes,"diagnostic":p.diagnostic});
        if p.skip {
            row["status"] = json!("skipped");
            partial |= !a.dry_run;
        } else if a.dry_run && p.diagnostic.is_some() {
            row["status"] = json!("unavailable");
        } else if a.dry_run {
            let preview = list(&p.source, pass, c).and_then(|archive| {
                if let Some(dest) = &p.dest {
                    let paths = mapping(&archive, &Selection::all())?;
                    row["entries"] = json!(paths.len());
                    let mut conflicts = vec![];
                    let mut examples = vec![];
                    for m in &paths {
                        let target = dest.join(&m.output);
                        if examples.len() < 10 {
                            examples.push(m.output.clone());
                        }
                        if !mapped.insert(target.clone()) || target.try_exists()? {
                            conflicts.push(m.output.clone());
                        }
                        if mapped.len() > 200_000 {
                            return Err(Error::new(Code::Limit, "批量预览超过二十万项"));
                        }
                    }
                    row["examples"] = json!(examples);
                    row["conflicts"] = json!(conflicts);
                    row["target_exists"] = json!(dest.try_exists()?);
                }
                Ok(())
            });
            if let Err(e) = preview {
                row["diagnostic"] = json!(e);
                if e.code == Code::Cancelled {
                    cancelled = true
                }
            }
        } else if cancelled {
            row["status"] = json!("not_started")
        } else {
            let control = Control::default();
            let result = std::thread::scope(|scope| {
                let t = scope.spawn(|| queue::run(p, pass, &control));
                while !t.is_finished() {
                    if c.check().is_err() {
                        control.cancel()
                    }
                    std::thread::sleep(Duration::from_millis(20))
                }
                t.join()
                    .unwrap_or_else(|_| Err(Error::new(Code::Internal, "子项异常退出")))
            });
            match result {
                Ok(report) => {
                    partial |= report.is_partial();
                    row["status"] = json!(if report.is_partial() {
                        "partial"
                    } else {
                        "completed"
                    });
                    row["result"] = json!(report)
                }
                Err(e) => {
                    cancelled = e.code == Code::Cancelled;
                    failures += 1;
                    partial |= e.partial.is_some();
                    code = e.exit_code();
                    row["error"] = json!(e);
                    row["status"] = json!(if cancelled { "cancelled" } else { "failed" })
                }
            }
        }
        rows.push(row)
    }
    let exit = if cancelled {
        130
    } else if partial || (failures > 0 && failures < rows.len()) {
        4
    } else if failures > 0 {
        code
    } else {
        0
    };
    Ok(extra(
        json!({"dry_run":a.dry_run,"count":rows.len(),"children":rows,"failed":failures,"exit_code":exit}),
    ))
}
