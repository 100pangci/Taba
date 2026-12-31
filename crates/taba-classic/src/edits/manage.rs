use super::*;

type Items = Vec<Arc<edit::Snapshot>>;

fn summary(items: &Items) -> Message {
    Message::new(
        "edit.candidates",
        [
            ("count", Argument::Raw(items.len().to_string())),
            (
                "size",
                Argument::Raw(size(items.iter().map(|s| s.version.size).sum())),
            ),
        ],
    )
}

fn selected_numbers(text: &str, len: usize) -> Result<Vec<usize>> {
    let mut ids = Vec::new();
    for part in text.split([',', '，']) {
        let i = part
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|i| (1..=len).contains(i))
            .ok_or_else(|| Error::option("edit.selection"))?
            - 1;
        if ids.contains(&i) {
            return Err(Error::option("edit.selection"));
        }
        ids.push(i);
    }
    Ok(ids)
}

pub(super) fn inspect(entries: &[Arc<edit::Copy>], query: &str, c: &Control) -> Result<Event> {
    let filter = query.trim().to_lowercase();
    let mut rows = Vec::new();
    let mut notes = Vec::new();
    for copy in entries {
        c.check()?;
        let name = copy.logical_name();
        if !name.to_lowercase().contains(&filter) && !copy.id().to_lowercase().contains(&filter) {
            continue;
        }
        let mut snapshot = None;
        let result = copy.snapshot(c).and_then(|value| {
            let value = Arc::new(value);
            let check = value.cleanup_candidate(c);
            snapshot = Some(value);
            check
        });
        match result {
            Ok(()) => {
                let value = snapshot.as_ref().unwrap();
                rows.push(ReviewRow {
                    copy: copy.clone(),
                    snapshot: snapshot.clone(),
                    size: Some(value.version.size),
                    status: if value.written() {
                        "edit.written"
                    } else {
                        "edit.same"
                    },
                    cleanable: true,
                });
            }
            Err(error) => {
                let status = match (&snapshot, error.code) {
                    (Some(value), _) if value.modified() => "edit.detected",
                    (_, Code::NotFound) => "edit.source_missing",
                    (_, Code::Changed) => "edit.conflict",
                    (_, Code::ReadOnly) => "edit.read_only_state",
                    (Some(_), Code::Conflict) => "edit.pending",
                    _ => "edit.unverified",
                };
                let size = snapshot.as_ref().map(|value| value.version.size);
                notes.push(Message::pair(status, format!("{}  {name}", copy.id())));
                notes.push(Message::error(error));
                rows.push(ReviewRow {
                    copy: copy.clone(),
                    snapshot,
                    size,
                    status,
                    cleanable: false,
                });
            }
        }
    }
    c.check()?;
    let table = EditTable::review(rows);
    let can_clean = table.has_cleanable_rows();
    let encrypted = table.encrypted_paths();
    let mut d = Dialog::named(
        Sheet::Document(DocumentDialog::Table(table)),
        "edit.inspect",
        if can_clean {
            &[Button::Close, Button::Clean]
        } else {
            &[Button::Close]
        },
    );
    d.message(Message::text("edit.table_select"));
    for path in encrypted {
        d.message(Message::text("edit.plaintext"));
        d.lines.push(path.display().to_string());
    }
    for note in notes {
        d.message(note);
    }
    let usage = match &d.sheet {
        Sheet::Document(DocumentDialog::Table(table)) => Some(table.capacity_message()),
        _ => None,
    };
    if let Some(usage) = usage {
        d.message(usage);
    }
    d.fields
        .push(Field::text("table_filter", "edit.filter", ""));
    if can_clean {
        d.fields
            .push(Field::text("numbers", "edit.table_numbers", ""));
    }
    d.focus_button(Button::Close);
    Ok(Event::Dialog(Box::new(d)))
}

pub(super) fn confirm(table: &EditTable, numbers: &str) -> Result<Dialog> {
    let mut selected = table.selected_snapshots();
    if !numbers.trim().is_empty() {
        if !selected.is_empty() {
            return Err(Error::option("edit.table_mixed"));
        }
        let indexes = selected_numbers(numbers, table.visible_len())?;
        for index in indexes {
            selected.push(
                table
                    .cleanable_snapshot(index)
                    .ok_or_else(|| Error::option("edit.table_blocked"))?,
            );
        }
    }
    if selected.is_empty() {
        return Err(Error::option("edit.table_select"));
    }
    let mut d = Dialog::named(
        Sheet::Document(DocumentDialog::Cleanup(selected.clone())),
        "edit.clean",
        &[Button::Close, Button::Clean],
    );
    d.message(summary(&selected));
    d.message(Message::text("edit.close_note"));
    for s in selected {
        describe(&mut d, &s)
    }
    d.fields.push(Field::check("closed", "edit.closed", false));
    d.focus_button(Button::Close);
    Ok(d)
}

pub(super) fn clean(items: &Items, c: &Control) -> Event {
    let mut removed = Vec::new();
    let mut d = Dialog::named(Sheet::Message, "edit.clean", &[Button::Ok]);
    for s in items {
        if c.check().is_err() {
            break;
        }
        let id = s.copy.id();
        match s.clean(c) {
            Ok(()) => {
                removed.push(id.to_owned());
                d.message(Message::pair("edit.removed", id));
            }
            Err(e) => {
                d.message(Message::pair("edit.failed", id));
                d.message(Message::error(e));
            }
        }
    }
    let partial = removed.len() != items.len();
    d.message(Message::new(
        "edit.cleaned",
        [
            ("done", Argument::Raw(removed.len().to_string())),
            ("total", Argument::Raw(items.len().to_string())),
        ],
    ));
    Event::Cleaned(removed, Box::new(d), partial)
}

#[test]
fn explicit_selection_requires_unique_visible_numbers() {
    assert_eq!(selected_numbers("2， 1", 2).unwrap(), [1, 0]);
    for bad in ["", "0", "1,1", "3", "1,", "1-2"] {
        assert!(selected_numbers(bad, 2).is_err())
    }
}
