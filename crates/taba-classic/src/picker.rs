//! Terminal directory picker. A new request owns its receiver, so a late
//! result cannot select an item in a later sheet (including after Escape).
use crate::*;

struct Listing {
    labels: Vec<String>,
    paths: Vec<PathBuf>,
    dir: PathBuf,
}
pub(super) struct Picker {
    pub(super) control: Control,
    rx: mpsc::Receiver<Result<Listing>>,
}
fn list_choices(mut dir: PathBuf, open: bool, initial: bool, c: &Control) -> Result<Listing> {
    let mut paths = Vec::new();
    let mut labels = Vec::new();
    if dir.as_os_str().is_empty() {
        for (label, path) in root_ids() {
            labels.push(label);
            paths.push(path);
        }
    } else {
        dir = normal(&dir)?;
        if initial {
            while !dir.is_dir() {
                if !dir.pop() {
                    break;
                }
                c.check()?;
            }
        }
        let rows = std::fs::read_dir(&dir).map_err(|e| Error::io(e, &dir))?;
        labels.push("..".into());
        paths.push(dir.parent().map(Path::to_owned).unwrap_or_default());
        let mut items = Vec::new();
        for row in rows {
            c.check()?;
            let entry = row.map_err(|e| Error::io(e, &dir))?;
            let Ok(meta) = entry.metadata() else { continue };
            if reparse(&meta) {
                continue;
            }
            let path = entry.path();
            let format = Format::for_path(&path);
            if !(meta.is_dir() || open && (format.is_some() || Format::executable_hint(&path))) {
                continue;
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::msg(Code::UnsafePath, "nav.non_utf8").at(&path))?;
            let kind = if meta.is_dir() {
                "[+]"
            } else {
                format.map_or("EXE", Format::name)
            };
            items.push((
                !meta.is_dir(),
                name.to_lowercase(),
                format!("{kind} {name}"),
                path,
            ));
        }
        items.sort_unstable_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        for (_, _, name, path) in items {
            labels.push(name);
            paths.push(path)
        }
    }
    Ok(Listing { labels, paths, dir })
}
impl Ui {
    pub(super) fn picker(&mut self, path: PathBuf, replace: bool) {
        self.picker_at(path, replace, None)
    }
    pub(super) fn picker_at(&mut self, path: PathBuf, replace: bool, create: Option<String>) {
        self.stop_picker();
        if replace {
            self.pop();
        }
        let open = self.dialogs.iter().any(|d| matches!(d.sheet, Sheet::Open));
        let mut d = Dialog::named(
            Sheet::Directory {
                dir: path.clone(),
                paths: vec![],
            },
            if open { "picker.open" } else { "picker.dest" },
            &[
                Button::Ok,
                Button::Close,
                Button::Up,
                Button::Roots,
                Button::New,
                Button::Go,
            ],
        );
        d.fields = vec![Field::text(
            "path",
            "button.roots",
            path.display().to_string(),
        )];
        d.focus = 1;
        self.push(d);
        let (tx, rx) = mpsc::channel();
        let control = Control::default();
        self.picker_job = Some(Picker {
            control: control.clone(),
            rx,
        });
        self.readers.latest(ReadKind::Picker, move || {
            if control.check().is_err() {
                return;
            }
            let result = (|| {
                let path = if let Some(name) = create {
                    control.check()?;
                    new_folder(&path, &name)?
                } else {
                    path
                };
                list_choices(path, open, !replace, &control)
            })();
            let _ = tx.send(result);
        });
    }
    pub(super) fn stop_picker(&mut self) {
        if let Some(job) = self.picker_job.take() {
            job.control.cancel();
            job.control.finish(Phase::Cancelled);
        }
    }
    pub(super) fn poll_picker(&mut self) {
        let Some(job) = self.picker_job.as_ref() else {
            return;
        };
        let result = match job.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(Error::msg(Code::Internal, "picker.error")),
        };
        job.control.finish(if result.is_ok() {
            Phase::Completed
        } else {
            Phase::Failed
        });
        self.picker_job = None;
        let lang = self.language();
        if let Some(d) = self
            .dialogs
            .iter_mut()
            .rev()
            .find(|d| matches!(d.sheet, Sheet::Directory { .. }))
        {
            match result {
                Ok(v) => {
                    if d.focus != 0 {
                        d.set("path", v.dir.display().to_string());
                    }
                    d.lines = v.labels;
                    d.sheet = Sheet::Directory {
                        dir: v.dir,
                        paths: v.paths,
                    };
                    d.clear_problem();
                    d.top = 0;
                    d.chosen = 0;
                }
                Err(e) => {
                    d.focus = 0;
                    d.set_problem(lang, Message::error(e));
                }
            }
            self.dirty = true;
        }
    }
}
