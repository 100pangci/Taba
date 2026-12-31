//! The table always acts on copy IDs. Visible row numbers are ephemeral.
use super::*;
use edits::{EditTable, TableColumn};
const COLUMNS: [TableColumn; 5] = [
    TableColumn::Source,
    TableColumn::Id,
    TableColumn::Size,
    TableColumn::Status,
    TableColumn::Writable,
];

impl Dialog {
    pub(crate) fn edit_table(&self) -> Option<&EditTable> {
        match &self.sheet {
            Sheet::Document(DocumentDialog::Table(table)) => Some(table),
            _ => None,
        }
    }
    pub(crate) fn sync_table(&mut self, lang: Language) {
        if !edits::refresh_table_dialog(self, lang) {
            return;
        }
        let Some(table) = self.edit_table() else {
            return;
        };
        let header = table.line_start().unwrap_or_default();
        self.chosen = table.focused_index().map_or(header, |row| header + 1 + row);
    }
    pub(crate) fn table_step(&mut self, delta: isize) -> bool {
        let Sheet::Document(DocumentDialog::Table(table)) = &mut self.sheet else {
            return false;
        };
        let index = table
            .focused_index()
            .unwrap_or(0)
            .saturating_add_signed(delta)
            .min(table.visible_len().saturating_sub(1));
        if table.focus_visible(index) {
            self.chosen = table.line_start().unwrap_or(0) + 1 + index;
        }
        self.focus = self.fields.len();
        true
    }
    pub(crate) fn table_hint(&self, lang: Language) -> Option<String> {
        let table = self.edit_table()?;
        let summary = format!(
            "{} / {}  ·  {}  {}",
            table.focused_index().map_or(0, |i| i + 1),
            table.visible_len(),
            table.selected_ids().len(),
            lang.text("edit.table_hint")
        );
        Some(summary)
    }
}

impl Ui {
    pub(super) fn table_key(&mut self, key: &str) -> bool {
        let Some(d) = self.dialogs.last_mut() else {
            return false;
        };
        if d.edit_table().is_none() {
            return false;
        }
        if key == "ctrl-f" {
            d.focus = 0;
            self.invalidate_input();
            return true;
        }
        if d.focus < d.fields.len() {
            if key == "enter" || key == "down" {
                d.table_step(0);
                self.invalidate_input();
                return true;
            }
            return false;
        }
        let chosen = d.chosen;
        match key {
            "1" | "2" | "3" | "4" | "5" => self.sort_table((key.as_bytes()[0] - b'1') as usize),
            "space" => self.table_click(chosen, true, false),
            "up" | "down" | "pageup" | "pagedown" | "home" | "end" => {
                d.table_step(match key {
                    "home" => isize::MIN,
                    "end" => isize::MAX,
                    "up" => -1,
                    "down" => 1,
                    "pageup" => -(self.dialog_page as isize),
                    _ => self.dialog_page as isize,
                });
            }
            _ => return false,
        }
        self.dirty = true;
        true
    }

    pub(super) fn sort_table(&mut self, index: usize) {
        let lang = self.language();
        if let Some(column) = COLUMNS.get(index)
            && let Some(d) = self.dialogs.last_mut()
            && let Sheet::Document(DocumentDialog::Table(table)) = &mut d.sheet
        {
            table.sort(*column);
            d.set("numbers", "");
            d.sync_table(lang);
            d.focus = d.fields.len();
            self.invalidate_input();
        }
    }

    pub(super) fn table_click(&mut self, line: usize, toggle: bool, double: bool) {
        let lang = self.language();
        let Some(d) = self.dialogs.last_mut() else {
            return;
        };
        let Sheet::Document(DocumentDialog::Table(table)) = &mut d.sheet else {
            return;
        };
        let Some(index) = table.row_for_line(line) else {
            return;
        };
        if !table.focus_visible(index) {
            return;
        }
        let open = double && table.is_pending();
        let blocked = toggle && !table.toggle_visible(index);
        d.focus = d.fields.len();
        d.clear_problem();
        d.sync_table(lang);
        if blocked {
            d.error = lang.text("edit.table_blocked").into();
        }
        self.invalidate_input();
        if open {
            self.press(Button::Ok);
        }
    }
}
