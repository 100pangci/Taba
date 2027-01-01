//! Scroll in wrapped lines. Anchor at a logical row, plus its line offset.
//! End and long jumps never traverse the entire plan.
use super::*;

#[derive(Default)]
pub(crate) struct Flow {
    within: usize,
    delta: isize,
}

pub(super) struct Page {
    pub lines: Vec<String>,
    pub last: usize,
    pub total: usize,
    pub scroll: bool,
}

impl Dialog {
    fn targets(&self) -> &[UpdateTarget] {
        if let Sheet::Document(DocumentDialog::Confirm(_, plan)) = &self.sheet {
            plan.targets()
        } else {
            &[]
        }
    }

    fn extra_rows(&self) -> usize {
        self.mapping_detail.as_ref().map_or_else(
            || self.targets().len(),
            |(_, plan)| plan.mappings().len() + plan.skipped().len(),
        )
    }
    pub(crate) fn windowed(&self) -> bool {
        self.extra_rows() != 0
            || (self.lines.len() >= 512
                && !self.selectable_records()
                && !matches!(
                    self.sheet,
                    Sheet::Directory { .. } | Sheet::Delete { .. } | Sheet::Preview
                ))
    }

    pub(crate) fn move_lines(&mut self, n: isize) {
        if self.windowed() {
            self.flow.delta = self.flow.delta.saturating_add(n);
        } else {
            self.top = self.top.saturating_add_signed(n).min(self.scroll_last());
        }
    }
    pub(crate) fn edge(&mut self, end: bool) {
        self.top = if end {
            (self.lines.len() + self.extra_rows()).saturating_sub(1)
        } else {
            0
        };
        self.flow = Flow {
            within: if end { usize::MAX } else { 0 },
            delta: 0,
        };
    }

    fn row(&self, i: usize, lang: Language) -> String {
        if let Some(line) = self.lines.get(i) {
            return localized_line(lang, self, i, line);
        }
        if let Some((archive, plan)) = &self.mapping_detail {
            let index = i - self.lines.len();
            return if let Some(m) = plan.mappings().get(index) {
                format!("{} → {}", archive.entries[m.index as usize].path, m.output)
            } else {
                format!("− {}", plan.skipped()[index - plan.mappings().len()])
            };
        }
        let item = &self.targets()[i - self.lines.len()];
        let action = if item.replace_index.is_some() {
            "form.replace"
        } else {
            "cmd.Add"
        };
        lang.format(
            "display.status",
            &[("action", lang.text(action)), ("phase", &item.path)],
        )
    }

    pub(super) fn page(&mut self, lang: Language, width: usize, height: usize) -> Page {
        let rows = self.lines.len() + self.extra_rows();
        let top = self.top.min(rows - 1);
        // Bound bursts of wheel events. A single visible path can itself
        // span several screens, so don't equate row count with line count.
        let limit = height.saturating_mul(4) as isize;
        let delta = std::mem::take(&mut self.flow.delta).clamp(-limit, limit);
        let begin = top.saturating_sub(height + delta.min(0).unsigned_abs());
        let end = rows.min(top + height + delta.max(0) as usize + 1);
        let mut lines = Vec::with_capacity(end - begin);
        let mut start = 0;
        for i in begin..end {
            let value = self.row(i, lang);
            let parts = if value.width() > width {
                wrap_label(&value, width)
            } else {
                vec![value]
            };
            if i == top {
                start = lines.len() + self.flow.within.min(parts.len() - 1);
            }
            lines.extend(parts.into_iter().enumerate().map(|(j, s)| (i, j, s)));
        }
        start = start
            .saturating_add_signed(delta)
            .min(lines.len().saturating_sub(height));
        self.top = lines[start].0;
        self.flow.within = lines[start].1;
        let last = lines[(start + height).min(lines.len()) - 1].0;
        Page {
            scroll: lines.len() > height || begin > 0 || end < rows,
            lines: lines
                .into_iter()
                .skip(start)
                .take(height)
                .map(|(_, _, s)| s)
                .collect(),
            last,
            total: rows,
        }
    }
}

#[test]
fn narrow_windows_match_the_full_wrapped_document_in_both_directions() {
    let mut d = Dialog::named(Sheet::Message, "cmd.Append", &[Button::Close]);
    d.message(Message::text("edit.open_readonly"));
    for n in 0..522 {
        let name = if n % 113 == 0 {
            "刷新/{取消}/e\u{301}/中文".repeat(17)
        } else {
            String::from("x")
        };
        d.lines.push(format!("{n} {name}"));
    }
    assert!(d.windowed());
    for lang in [Language::Chinese, Language::English] {
        const WIDTH: usize = 14;
        const HEIGHT: usize = 7;
        let expected: Vec<_> = (0..d.lines.len())
            .flat_map(|i| wrap_label(&d.row(i, lang), WIDTH))
            .collect();
        d.edge(false);
        let last = expected.len() - HEIGHT;
        for i in 0..=last {
            let page = d.page(lang, WIDTH, HEIGHT);
            assert!(page.scroll);
            assert_eq!(page.lines, expected[i..i + HEIGHT]);
            d.move_lines(1);
        }
        d.edge(true);
        for i in (0..=last).rev().step_by(HEIGHT) {
            let page = d.page(lang, WIDTH, HEIGHT);
            assert_eq!(page.lines, expected[i..i + HEIGHT]);
            d.move_lines(-(HEIGHT as isize));
        }
        assert_eq!(d.page(lang, WIDTH, HEIGHT).lines, expected[..HEIGHT]);
    }
}
