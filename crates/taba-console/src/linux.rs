use super::*;
use serde_json::json;
use std::time::{Duration, Instant};
#[derive(Args)]
pub struct Jobs {
    #[arg(value_parser=["list","show","pause","resume","cancel","resolve","password","wait","retry","clear"])]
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
    if (a.action == "list") != id.is_empty() {
        return Err(Error::option("usage.id"));
    }
    if (a.action == "password") != a.password_stdin {
        return Err(Error::option("usage.jobs_stdin"));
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
