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

fn selected(text: &str, len: usize) -> Result<Vec<usize>> {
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
    let mut items = Items::new();
    let mut lines = Vec::new();
    for copy in entries {
        c.check()?;
        let name = copy.logical_name();
        if !name.to_lowercase().contains(&filter) && !copy.id().to_lowercase().contains(&filter) {
            continue;
        }
        if copy.encrypted_source() {
            lines.push(Message::pair("edit.plaintext", copy.path().display()))
        }
        let mut content = None;
        let result = copy.snapshot(c).and_then(|s| {
            content = Some((s.modified(), reference(copy, &s.version)));
            s.cleanup_candidate(c)?;
            Ok(s)
        });
        match result {
            Ok(s) => {
                let key = if s.written() {
                    "edit.written"
                } else {
                    "edit.same"
                };
                lines.push(Message::pair(
                    key,
                    format!(
                        "{}. {}  {name}",
                        items.len() + 1,
                        reference(copy, &s.version)
                    ),
                ));
                items.push(Arc::new(s));
            }
            Err(e) => {
                let label = match (&content, e.code) {
                    (None, _) => "edit.unverified",
                    (_, Code::NotFound) => "edit.source_missing",
                    (_, Code::Changed) => "edit.conflict",
                    (_, Code::ReadOnly) => "edit.read_only_state",
                    (Some((true, _)), Code::Conflict) => "edit.pending",
                    _ => "edit.excluded",
                };
                let tag = content.map_or_else(|| copy.id().to_owned(), |(_, tag)| tag);
                lines.push(Message::pair(label, format!("{tag}  {name}")));
                lines.push(Message::error(e));
            }
        }
    }
    c.check()?;
    let total = summary(&items);
    let selectable = !items.is_empty();
    let mut d = Dialog::named(
        Sheet::Document(DocumentDialog::Batch(items)),
        "edit.inspect",
        if selectable {
            &[Button::Close, Button::Clean]
        } else {
            &[Button::Close]
        },
    );
    d.message(total);
    if selectable {
        d.message(Message::text("edit.selection"));
        d.fields.push(Field::text("numbers", "edit.numbers", ""));
    }
    for line in lines {
        d.message(line)
    }
    d.focus_button(Button::Close);
    Ok(Event::Dialog(Box::new(d)))
}

pub(super) fn confirm(items: &Items, text: &str) -> Result<Dialog> {
    let selected = selected(text, items.len())?
        .into_iter()
        .map(|i| items[i].clone())
        .collect::<Items>();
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
    assert_eq!(selected("2， 1", 2).unwrap(), [1, 0]);
    for bad in ["", "0", "1,1", "3", "1,", "1-2"] {
        assert!(selected(bad, 2).is_err())
    }
}
