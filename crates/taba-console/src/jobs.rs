use super::*;
use serde_json::json;
use std::time::{Duration, Instant};
#[derive(Args)]
pub struct Jobs {
    #[arg(value_parser=["list","show","pause","resume","cancel","resolve","password","wait","retry","clear","status","limit","export","arm","disarm"])]
    action: String,
    id: Option<String>,
    #[arg(long)]
    request: Option<String>,
    #[arg(long="action",value_parser=["rename","skip","overwrite","newer","rename-all","skip-all","overwrite-all","newer-all"])]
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
    #[arg(long, value_parser=["newest","oldest","status","bytes"], help=help_text("jobs.sort"))]
    sort: Option<String>,
    #[arg(long, value_parser=clap::value_parser!(u8).range(1..=8), help=help_text("jobs.limit"))]
    parallel: Option<u8>,
    #[arg(long,help=help_text("jobs.export"))]
    output: Option<PathBuf>,
    #[arg(long,value_parser=["notify","poweroff","hibernate"],help=help_text("jobs.after"))]
    after: Option<String>,
    #[arg(long,value_parser=clap::value_parser!(u64).range(30..=3600), help=help_text("jobs.delay"))]
    countdown: Option<u64>,
    #[arg(long, help=help_text("jobs.confirm"))]
    confirm: bool,
    #[arg(long)]
    json: bool,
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
    if matches!(a.action.as_str(), "list" | "status" | "limit") != id.is_empty() {
        return Err(Error::option("usage.id"));
    }
    if (a.action == "password") != a.password_stdin {
        return Err(Error::option("usage.jobs_stdin"));
    }
    if (a.action == "limit") != a.parallel.is_some()
        || (a.action == "export") != a.output.is_some()
        || (a.action == "arm") != a.after.is_some()
        || a.action != "arm" && (a.confirm || a.countdown.is_some())
        || a.action != "list" && a.sort.is_some()
        || a.action != "retry" && (a.failed_only || a.confirm_changed)
        || !matches!(a.action.as_str(), "retry" | "cancel") && a.child.is_some()
        || a.action != "resolve" && a.action_answer.is_some()
        || !matches!(a.action.as_str(), "resolve" | "password") && a.request.is_some()
    {
        return Err(Error::option("jobs.arguments"));
    }
    if let Some(parallel) = a.parallel {
        return Ok(extra(queue::jobs(
            "limit",
            "",
            "",
            &parallel.to_string(),
            None,
        )?));
    }
    if let Some(dest) = a.output {
        let count = queue::export_failures(&id, &dest)?;
        return Ok(extra(json!({"count":count,"job_id":id,"output":dest})));
    }
    if let Some(after) = a.after {
        if after != "notify" && !a.confirm {
            return Err(Error::option("jobs.need_confirm"));
        }
        let lang = Language::cli().tag();
        let mut answer = format!("{after}:{}", a.countdown.unwrap_or(60));
        if after == "notify" {
            answer.push(':');
            answer.push_str(lang)
        }
        return Ok(extra(queue::jobs("arm", &id, "confirm", &answer, None)?));
    }
    if let Some(sort) = a.sort {
        let mut rows = queue::jobs("list", "", "", "", None)?;
        let jobs = rows
            .as_array_mut()
            .ok_or_else(|| Error::option("service.protocol"))?;
        match sort.as_str() {
            "oldest" => jobs.sort_by_key(|r| r["created"].as_u64()),
            "status" => jobs.sort_by(|a, b| a["status"].as_str().cmp(&b["status"].as_str())),
            "bytes" => jobs.sort_by_cached_key(|r| {
                std::cmp::Reverse(
                    r["children"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|i| i["bytes"].as_u64())
                        .fold(0u64, u64::saturating_add),
                )
            }),
            _ => (),
        }
        return Ok(extra(rows));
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
            if a.action == "status" {
                "dashboard"
            } else {
                &a.action
            },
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
