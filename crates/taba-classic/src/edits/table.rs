use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Column {
    Source,
    Id,
    Size,
    Status,
    Writable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Pending,
    Review,
}

pub struct EditTable {
    rows: Vec<Row>,
    kind: Kind,
    filter: String,
    sort: Column,
    descending: bool,
    selected: BTreeSet<String>,
    focused: Option<String>,
    line_start: Option<usize>,
    capacity: Capacity,
}

struct Row {
    copy: Option<Arc<edit::Copy>>,
    snapshot: Option<Arc<edit::Snapshot>>,
    id: String,
    source: String,
    size: Option<u64>,
    status: &'static str,
    writable: Option<bool>,
    selectable: bool,
    cleanable: bool,
}

pub(crate) struct ReviewRow {
    pub copy: Arc<edit::Copy>,
    pub snapshot: Option<Arc<edit::Snapshot>>,
    pub size: Option<u64>,
    pub status: &'static str,
    pub cleanable: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Capacity {
    pub count: usize,
    pub used: u64,
    pub unknown: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RowView {
    pub(crate) id: String,
    pub(crate) source: String,
    pub(crate) size: Option<u64>,
    pub(crate) status: &'static str,
    pub(crate) writable: Option<bool>,
    pub(crate) selected: bool,
    pub(crate) focused: bool,
    pub(crate) selectable: bool,
    pub(crate) cleanable: bool,
    pub(crate) has_snapshot: bool,
}

impl EditTable {
    pub(super) fn pending(
        copies: Vec<Arc<edit::Copy>>,
        damaged: Vec<PathBuf>,
        c: &Control,
    ) -> Result<Self> {
        let mut rows = Vec::with_capacity(copies.len() + damaged.len());
        let mut capacity = Capacity {
            count: copies.len() + damaged.len(),
            used: 0,
            unknown: damaged.len(),
        };
        for copy in copies {
            c.check()?;
            let stamp = copy.file_stamp().ok();
            let size = stamp.as_ref().map(|value| value.size);
            if let Some(size) = size {
                capacity.used = capacity.used.saturating_add(size);
            } else {
                capacity.unknown += 1;
            }
            rows.push(Row {
                id: copy.id().to_owned(),
                source: copy.logical_name(),
                writable: Some(copy.writable()),
                copy: Some(copy),
                snapshot: None,
                size,
                status: if size.is_some() {
                    "edit.table_unchecked"
                } else {
                    "edit.unverified"
                },
                selectable: true,
                cleanable: false,
            });
        }
        for path in damaged {
            c.check()?;
            rows.push(Row {
                id: path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                source: path.display().to_string(),
                size: None,
                status: "edit.table_damaged",
                writable: None,
                copy: None,
                snapshot: None,
                selectable: false,
                cleanable: false,
            });
        }
        Ok(Self::new(rows, Kind::Pending, capacity))
    }

    pub(super) fn review(rows: Vec<ReviewRow>) -> Self {
        let count = rows.len();
        let mut capacity = Capacity {
            count,
            used: 0,
            unknown: 0,
        };
        let rows = rows
            .into_iter()
            .map(|row| {
                if let Some(size) = row.size {
                    capacity.used = capacity.used.saturating_add(size);
                } else {
                    capacity.unknown += 1;
                }
                Row {
                    id: row.copy.id().to_owned(),
                    source: row.copy.logical_name(),
                    writable: Some(row.copy.writable()),
                    copy: Some(row.copy),
                    snapshot: row.snapshot,
                    size: row.size,
                    status: row.status,
                    selectable: row.cleanable,
                    cleanable: row.cleanable,
                }
            })
            .collect();
        Self::new(rows, Kind::Review, capacity)
    }

    fn new(rows: Vec<Row>, kind: Kind, capacity: Capacity) -> Self {
        let focused = rows.first().map(|row| row.id.clone());
        Self {
            rows,
            kind,
            filter: String::new(),
            sort: Column::Source,
            descending: false,
            selected: BTreeSet::new(),
            focused,
            line_start: None,
            capacity,
        }
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.kind == Kind::Pending
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(crate) fn set_filter(&mut self, value: &str) -> bool {
        let filter = value.trim().to_lowercase();
        if self.filter == filter {
            return false;
        }
        self.filter = filter;
        if !self.visible_indices().iter().any(|index| {
            self.focused
                .as_deref()
                .is_some_and(|id| id == self.rows[*index].id)
        }) {
            self.focused = self
                .visible_indices()
                .first()
                .map(|index| self.rows[*index].id.clone());
        }
        true
    }

    pub(crate) fn sort(&mut self, column: Column) {
        if self.sort == column {
            self.descending = !self.descending;
        } else {
            self.sort = column;
            self.descending = false;
        }
    }

    pub(crate) fn order(&self) -> (Column, bool) {
        (self.sort, self.descending)
    }

    pub(crate) fn visible_len(&self) -> usize {
        self.visible_indices().len()
    }

    pub(crate) fn focused_index(&self) -> Option<usize> {
        let focused = self.focused.as_deref()?;
        self.visible_indices()
            .iter()
            .position(|index| self.rows[*index].id == focused)
    }

    pub(crate) fn line_start(&self) -> Option<usize> {
        self.line_start
    }

    pub(crate) fn row_for_line(&self, line: usize) -> Option<usize> {
        let index = line.checked_sub(self.line_start? + 1)?;
        (index < self.visible_len()).then_some(index)
    }

    pub(crate) fn focus_visible(&mut self, index: usize) -> bool {
        let Some(row) = self
            .visible_indices()
            .get(index)
            .map(|visible| &self.rows[*visible])
        else {
            return false;
        };
        self.focused = Some(row.id.clone());
        true
    }

    pub(crate) fn toggle_visible(&mut self, index: usize) -> bool {
        let Some(row) = self
            .visible_indices()
            .get(index)
            .map(|visible| &self.rows[*visible])
        else {
            return false;
        };
        if !row.selectable {
            return false;
        }
        let id = row.id.clone();
        self.focused = Some(id.clone());
        if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
        true
    }

    pub(crate) fn selected_ids(&self) -> Vec<String> {
        self.visible_indices()
            .into_iter()
            .map(|index| &self.rows[index])
            .filter(|row| self.selected.contains(&row.id))
            .map(|row| row.id.clone())
            .collect()
    }

    pub(crate) fn visible_copies(&self) -> Vec<Arc<edit::Copy>> {
        self.visible_indices()
            .into_iter()
            .filter_map(|index| self.rows[index].copy.clone())
            .collect()
    }

    pub(crate) fn selected_copies(&self) -> Vec<Arc<edit::Copy>> {
        self.visible_indices()
            .into_iter()
            .map(|index| &self.rows[index])
            .filter(|row| row.selectable && self.selected.contains(&row.id))
            .filter_map(|row| row.copy.clone())
            .collect()
    }

    pub(crate) fn cleanable_snapshot(&self, index: usize) -> Option<Arc<edit::Snapshot>> {
        let row = self.rows.get(*self.visible_indices().get(index)?)?;
        if !row.cleanable {
            return None;
        }
        row.snapshot.clone()
    }
    pub(crate) fn selected_snapshots(&self) -> Vec<Arc<edit::Snapshot>> {
        self.visible_indices()
            .into_iter()
            .map(|index| &self.rows[index])
            .filter(|row| row.cleanable && self.selected.contains(&row.id))
            .filter_map(|row| row.snapshot.clone())
            .collect()
    }

    pub(crate) fn focused_copy(&self) -> Option<Arc<edit::Copy>> {
        let id = self.focused.as_deref()?;
        self.rows
            .iter()
            .find(|row| row.id == id)
            .and_then(|row| row.copy.clone())
    }

    pub(crate) fn row(&self, index: usize) -> Option<RowView> {
        let row = self.rows.get(*self.visible_indices().get(index)?)?;
        Some(RowView {
            id: row.id.clone(),
            source: row.source.clone(),
            size: row.size,
            status: row.status,
            writable: row.writable,
            selected: self.selected.contains(&row.id),
            focused: self.focused.as_deref() == Some(row.id.as_str()),
            selectable: row.selectable,
            cleanable: row.cleanable,
            has_snapshot: row.snapshot.is_some(),
        })
    }

    pub(crate) fn has_cleanable_rows(&self) -> bool {
        self.rows.iter().any(|row| row.cleanable)
    }

    pub(crate) fn encrypted_paths(&self) -> Vec<PathBuf> {
        self.rows
            .iter()
            .filter_map(|row| row.copy.as_ref())
            .filter(|copy| copy.encrypted_source())
            .map(|copy| copy.path())
            .collect()
    }

    pub(crate) fn capacity_message(&self) -> Message {
        Message::new(
            "edit.usage",
            [
                ("count", Argument::Raw(self.capacity.count.to_string())),
                ("maximum", Argument::Raw(edit::MAX_COPIES.to_string())),
                ("used", Argument::Raw(size(self.capacity.used))),
                ("total", Argument::Raw(size(edit::TOTAL_BYTES))),
                (
                    "left",
                    Argument::Raw(if self.capacity.unknown == 0 {
                        size(edit::TOTAL_BYTES.saturating_sub(self.capacity.used))
                    } else {
                        "?".into()
                    }),
                ),
                ("unknown", Argument::Raw(self.capacity.unknown.to_string())),
            ],
        )
    }

    pub(crate) fn near_limit(&self) -> bool {
        self.capacity.count >= (edit::MAX_COPIES * 9).div_ceil(10)
            || self.capacity.used >= edit::TOTAL_BYTES * 9 / 10
    }

    fn visible_indices(&self) -> Vec<usize> {
        let mut indices = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                self.filter.is_empty()
                    || row.source.to_lowercase().contains(&self.filter)
                    || row.id.to_lowercase().contains(&self.filter)
                    || row.status.to_lowercase().contains(&self.filter)
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        indices.sort_by(|left, right| {
            let left_row = &self.rows[*left];
            let right_row = &self.rows[*right];
            let order = match self.sort {
                Column::Source => left_row
                    .source
                    .to_lowercase()
                    .cmp(&right_row.source.to_lowercase()),
                Column::Id => left_row.id.cmp(&right_row.id),
                Column::Size => left_row.size.cmp(&right_row.size),
                Column::Status => left_row.status.cmp(right_row.status),
                Column::Writable => left_row.writable.cmp(&right_row.writable),
            };
            let order = if self.descending {
                order.reverse()
            } else {
                order
            };
            order.then_with(|| left.cmp(right))
        });
        indices
    }

    fn render_lines(&self, lang: Language) -> Vec<String> {
        let mut lines = vec![format!(
            "   {} | {} | {} | {} | {}",
            lang.text("edit.table_source"),
            lang.text("edit.table_id"),
            lang.text("edit.table_size"),
            lang.text("edit.table_status"),
            lang.text("edit.table_writable"),
        )];
        for index in self.visible_indices() {
            let row = &self.rows[index];
            let selected = if self.selected.contains(&row.id) {
                "x"
            } else {
                " "
            };
            let file_size = row
                .size
                .map(size)
                .unwrap_or_else(|| lang.text("edit.table_unknown").into());
            let writable = match row.writable {
                Some(true) => lang.text("edit.table_yes"),
                Some(false) => lang.text("edit.table_no"),
                None => lang.text("edit.table_unknown"),
            };
            lines.push(format!(
                "[{selected}] {} | {} | {} | {} | {}",
                row.source,
                row.id,
                file_size,
                lang.text(row.status),
                writable,
            ));
        }
        if lines.len() == 1 {
            lines.push(lang.text("edit.table_empty").into());
        }
        lines
    }
}

pub(crate) fn refresh_dialog(d: &mut Dialog, lang: Language) -> bool {
    let filter = d.get("table_filter").to_owned();
    let Sheet::Document(DocumentDialog::Table(table)) = &mut d.sheet else {
        return false;
    };
    if table.line_start.is_none() {
        table.line_start = Some(d.lines.len());
    } else if let Some(start) = table.line_start {
        d.lines.truncate(start);
        d.messages.retain(|(line, _)| *line < start);
    }
    let changed = table.set_filter(&filter);
    d.lines.extend(table.render_lines(lang));
    if changed {
        d.set("numbers", "");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        id: &str,
        source: &str,
        size: Option<u64>,
        status: &'static str,
        cleanable: bool,
    ) -> Row {
        Row {
            copy: None,
            snapshot: None,
            id: id.into(),
            source: source.into(),
            size,
            status,
            writable: Some(true),
            selectable: cleanable,
            cleanable,
        }
    }

    fn review(rows: Vec<Row>) -> EditTable {
        let count = rows.len();
        EditTable::new(
            rows,
            Kind::Review,
            Capacity {
                count,
                used: 0,
                unknown: 0,
            },
        )
    }

    #[test]
    fn selection_stays_with_copy_identity_after_sorting() {
        let mut table = review(vec![
            row("doc-b", "z/source.zip", Some(10), "edit.same", true),
            row("doc-a", "a/source.zip", Some(20), "edit.same", true),
        ]);
        assert_eq!(table.order(), (Column::Source, false));
        assert_eq!(table.focused_index(), Some(1));
        assert!(table.toggle_visible(1));
        assert_eq!(table.selected_ids(), ["doc-b"]);
        table.sort(Column::Id);
        assert_eq!(table.order(), (Column::Id, false));
        assert_eq!(table.row(0).unwrap().id, "doc-a");
        assert_eq!(table.row(1).unwrap().id, "doc-b");
        assert!(table.row(1).unwrap().selected);
        assert_eq!(table.selected_ids(), ["doc-b"]);
        table.sort(Column::Id);
        assert_eq!(table.order(), (Column::Id, true));
        assert_eq!(table.focused_index(), Some(0));
    }

    #[test]
    fn filtered_out_rows_cannot_be_confirmed_by_a_visible_selection() {
        let mut table = review(vec![
            row("doc-a", "alpha.zip", Some(10), "edit.same", true),
            row("doc-b", "beta.zip", Some(20), "edit.same", true),
        ]);
        assert!(table.toggle_visible(1));
        assert_eq!(table.selected_ids(), ["doc-b"]);
        table.set_filter("alpha");
        assert!(table.selected_ids().is_empty());
        table.set_filter("");
        assert_eq!(table.selected_ids(), ["doc-b"]);
    }

    #[test]
    fn rows_without_cleanup_approval_cannot_be_selected() {
        let mut table = review(vec![
            row("doc-safe", "safe.zip", Some(10), "edit.same", true),
            row(
                "doc-changed",
                "changed.zip",
                Some(20),
                "edit.detected",
                false,
            ),
        ]);
        table.set_filter("changed.zip");
        assert_eq!(table.visible_len(), 1);
        assert_eq!(table.row(0).unwrap().id, "doc-changed");
        assert!(!table.toggle_visible(0));
        table.set_filter("safe.zip");
        assert!(table.toggle_visible(0));
        assert_eq!(table.selected_ids(), ["doc-safe"]);
        assert!(table.selected_snapshots().is_empty());
    }

    #[test]
    fn unknown_sizes_make_remaining_capacity_unknown() {
        let table = EditTable::new(
            vec![row(
                "doc-unknown",
                "unavailable.zip",
                None,
                "edit.unverified",
                false,
            )],
            Kind::Pending,
            Capacity {
                count: 1,
                used: 0,
                unknown: 1,
            },
        );
        let usage = table.capacity_message().render(Language::Chinese);
        assert!(usage.contains("?"));
    }
}
