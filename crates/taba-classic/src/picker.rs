//! Shared directory picker. A new request owns its receiver, so a late
//! result cannot select an item in a later sheet (including after Escape).
use crate::*;

struct Listing {
    current: usize,
    labels: Vec<String>,
    paths: Vec<PathBuf>,
    dir: PathBuf,
}
pub(super) struct Picker {
    pub(super) control: Control,
    rx: mpsc::Receiver<Result<Listing>>,
}
fn list_choices(
    mut dir: PathBuf,
    open: bool,
    initial: bool,
    tree: bool,
    c: &Control,
) -> Result<Listing> {
    let mut current = 0;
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
        let indent = if tree {
            paths.extend(dir.ancestors().map(Path::to_owned));
            paths.reverse();
            current = paths.len() - 1;
            for (depth, path) in paths.iter().enumerate() {
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                labels.push(format!("[-] {}{name}", "  ".repeat(depth.min(8))));
            }
            "  ".repeat((current + 1).min(9))
        } else {
            labels.push("..".into());
            paths.push(dir.parent().map(Path::to_owned).unwrap_or_default());
            String::new()
        };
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
                format!("{kind} {indent}{name}"),
                path,
            ));
        }
        items.sort_unstable_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        for (_, _, name, path) in items {
            labels.push(name);
            paths.push(path)
        }
    }
    Ok(Listing {
        current,
        labels,
        paths,
        dir,
    })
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
        let tree = !self.terminal
            && self
                .dialogs
                .iter()
                .any(|d| matches!(d.sheet, Sheet::Extract { .. }));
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
                list_choices(path, open, !replace, tree, &control)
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
                    d.chosen = v.current;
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

pub(crate) struct DestinationRead {
    control: Control,
    reply: mpsc::Receiver<Result<Vec<String>>>,
    base: PathBuf,
}
impl Drop for DestinationRead {
    fn drop(&mut self) {
        self.control.cancel();
    }
}
impl Ui {
    pub(super) fn complete_destination(
        &mut self,
        base: PathBuf,
        input: String,
        mut places: Dialog,
    ) {
        let (tx, reply) = mpsc::channel();
        let control = Control::default();
        places.destination_read = Some(DestinationRead {
            control: control.clone(),
            reply,
            base: base.clone(),
        });
        self.push(places);
        self.readers.latest(ReadKind::Completion, move || {
            let _ = tx.send(complete_directories(&input, &base, &control));
        });
    }
    pub(super) fn poll_destinations(&mut self) {
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        let Sheet::Destinations(paths) = &mut d.sheet else {
            return;
        };
        let Some(read) = &d.destination_read else {
            return;
        };
        let result = match read.reply.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Ok(Ok(names)) => names,
            _ => Vec::new(),
        };
        // Append only, so a delayed read cannot move a clicked history item.
        for name in result.into_iter().take(12) {
            let path = read.base.join(name);
            if !paths.contains(&path) {
                d.lines.push(path.display().to_string());
                paths.push(path);
            }
        }
        d.destination_read = None;
        self.dirty = true;
    }
}
