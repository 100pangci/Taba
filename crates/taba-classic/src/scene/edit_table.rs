use super::*;

impl Scene {
    pub(super) fn edit_row(&mut self, d: &Dialog, lang: Language, i: usize, area: Rect) -> bool {
        let Some(table) = d.edit_table() else {
            return false;
        };
        let Some(header) = table.line_start() else {
            return false;
        };
        if i < header {
            return false;
        }
        let (order, desc) = table.order();
        let check = if self.terminal { 4 } else { 34 };
        let spare = (area.w - check).max(1);
        let bounds = [0, 37, 55, 69, 90, 100].map(|v| area.x + check + v * spare / 100);
        let header_row = i == header;
        let (role, mark, labels) = if header_row {
            let titles = [
                "edit.table_source",
                "edit.table_id",
                "edit.table_size",
                "edit.table_status",
                "edit.table_writable",
            ];
            (
                Role::Head,
                "",
                std::array::from_fn(|col| {
                    let arrow = if col != order as usize {
                        ""
                    } else if desc {
                        "↓"
                    } else {
                        "↑"
                    };
                    format!("{} {}{arrow}", col + 1, lang.text(titles[col]))
                }),
            )
        } else {
            let Some(row) = table.row(i - header - 1) else {
                return false;
            };
            let mark = if row.selected {
                "[x]"
            } else if row.selectable {
                "[ ]"
            } else {
                "[-]"
            };
            let role = if row.focused {
                Role::Active
            } else if row.selected {
                Role::Marked
            } else {
                Role::Text
            };
            let label = match row.writable {
                Some(true) => "edit.table_yes",
                Some(false) => "edit.table_no",
                None => "edit.table_unknown",
            };
            let id = match row.id.get(4..12) {
                Some(value) => format!("[{value}]"),
                None => row.id,
            };
            let source_width = ((bounds[1] - bounds[0]) / self.unit)
                .saturating_sub(1)
                .max(1) as usize;
            let source = format!(
                "{} {}",
                i - header,
                history_label(&row.source, source_width.saturating_sub(3).max(1))
            );
            let size = row.size.map(size).unwrap_or_else(|| "?".into());
            (
                role,
                mark,
                [
                    source,
                    id,
                    size,
                    lang.text(row.status).into(),
                    lang.text(label).into(),
                ],
            )
        };
        self.put(
            area.x,
            area.y,
            check,
            area.h,
            role,
            mark,
            if header_row {
                Target::Popup
            } else {
                Target::EditMark(i)
            },
            true,
        );
        for (col, label) in labels.into_iter().enumerate() {
            let target = if header_row {
                Target::EditColumn(col)
            } else {
                Target::Item(i)
            };
            self.put(
                bounds[col],
                area.y,
                bounds[col + 1] - bounds[col],
                area.h,
                role,
                label,
                target,
                false,
            );
        }
        true
    }
}
