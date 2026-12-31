//! Do not start a disk walk on each redraw, scroll or rapid double-click.
//! Version the result by both the installed listing and the explicit selection.
use crate::*;
use std::time::Duration;
type SizeReader = (Control, mpsc::Receiver<Option<u64>>);
#[derive(Default)]
pub(super) struct SelectionStats {
    key: (u64, u64),
    after: Option<Instant>,
    reader: Option<SizeReader>,
    result: Option<u64>,
}
impl SelectionStats {
    pub(super) fn stop(&mut self) {
        if let Some((control, _)) = self.reader.take() {
            control.cancel()
        }
        self.after = None;
        self.result = None;
    }
}
impl Ui {
    fn stats_key(&self) -> (u64, u64) {
        (self.browser.generation, self.browser.selection_revision)
    }
    pub(super) fn selected_size_label(&self) -> String {
        if let Some(n) = self.browser.marked_bytes() {
            return size(n);
        }
        if self.stats_key() != self.stats.key
            || self.stats.reader.is_some()
            || self.stats.after.is_some()
        {
            return self.language().text("task.rate").into();
        }
        self.stats.result.map(size).unwrap_or_else(|| "–".into())
    }
    pub(super) fn poll_selection_stats(&mut self) {
        let key = self.stats_key();
        let s = &mut self.stats;
        if s.key != key {
            s.stop();
            s.key = key;
            if self.browser.marked_bytes().is_none() {
                s.after = Some(Instant::now() + Duration::from_millis(180));
            }
        }
        if let Some(at) = s.after
            && Instant::now() >= at
            && self.nav.is_none()
        {
            s.after = None;
            let control = Control::default();
            let (tx, rx) = mpsc::channel();
            let marks = self.browser.pos.marked.clone();
            let cat = self.browser.view.catalog.clone();
            s.reader = Some((control.clone(), rx));
            self.readers.latest(ReadKind::Size, move || {
                if control.check().is_err() {
                    return;
                }
                let value = cat.selected_size(&marks, &control).ok().flatten();
                let _ = tx.send(value);
            });
        }
        if let Some((_, rx)) = &s.reader {
            let value = match rx.try_recv() {
                Ok(n) => n,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => None,
            };
            s.result = value;
            s.reader = None;
            self.dirty = true;
        }
    }
}
