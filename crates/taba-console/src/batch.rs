use super::*;
use serde_json::json;
use std::time::Duration;

#[derive(Args)]
pub struct Batch {
    #[arg(value_parser=["extract","test"])]
    action: String,
    #[arg(required=true,num_args=1..)]
    sources: Vec<PathBuf>,
    #[arg(long, conflicts_with = "recursive", help = help_text("cli.shallow"))]
    scan: bool,
    #[arg(long, help = help_text("cli.tree"))]
    recursive: bool,
    #[arg(long)]
    dest: Option<PathBuf>,
    #[arg(long,default_value="per-archive",value_parser=["per-archive","beside","preserve","merge","smart"])]
    layout: String,
    #[arg(long,default_value="fail",value_parser=["fail","rename","skip","overwrite","newer","ask"])]
    on_conflict: String,
    #[arg(long)]
    #[cfg_attr(any(windows, target_os = "linux"), arg(conflicts_with = "background"))]
    dry_run: bool,
    #[command(flatten)]
    common: Common,
}

pub(super) fn batch_command(mut a: Batch, c: &Control) -> Result<Response> {
    if a.action == "extract" && a.layout == "beside" && a.dest.is_none() {
        a.dest = Some(PathBuf::from("."))
    }
    if (a.action == "extract") != a.dest.is_some() {
        return Err(Error::option("usage.batch"));
    }
    let conflict = match a.on_conflict.as_str() {
        "rename" => Conflict::Rename,
        "skip" => Conflict::Skip,
        "overwrite" => Conflict::Overwrite,
        "newer" => Conflict::Newer,
        #[cfg(any(windows, target_os = "linux"))]
        "ask" if a.common.background => Conflict::Ask,
        "ask" => return Err(Error::option("usage.background")),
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
    #[cfg(any(windows, target_os = "linux"))]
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
                    let paths = p.preview_mappings(&archive, c)?;
                    row["entries"] = json!(paths.len());
                    let mut conflicts = vec![];
                    let mut examples = vec![];
                    for m in &paths {
                        let target = dest.join(&m.output);
                        if examples.len() < 10 {
                            examples.push(m.output.clone());
                        }
                        if !mapped.insert(key(&target.to_string_lossy())) || target.try_exists()? {
                            conflicts.push(m.output.clone());
                        }
                        if mapped.len() > 200_000 {
                            return Err(Error::msg(Code::Limit, "usage.entries"));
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
                    .unwrap_or_else(|_| Err(Error::msg(Code::Internal, "usage.child")))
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
