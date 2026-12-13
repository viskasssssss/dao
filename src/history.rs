//! Undo/redo with word- and pause-based coalescing.
//!
//! Edits are grouped so a single undo rewinds a run of typed characters (a
//! "word") or a burst of typing, rather than one letter at a time. A group ends
//! when:
//!   * the character class changes (word → whitespace → punctuation),
//!   * the user pauses for [`PAUSE`],
//!   * the edit kind changes (typing vs. backspace vs. paste), or
//!   * the cursor/selection moves.

use std::time::{Duration, Instant};

use crate::core::{Core, Cursor};

/// A pause longer than this starts a new undo group.
const PAUSE: Duration = Duration::from_millis(600);
/// Upper bound on stored undo steps.
const MAX_UNDO: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditKind {
    /// A typed character, tagged with its character class.
    Insert(u8),
    Backspace,
    Delete,
    /// Anything else (newline, paste, DScript edit, …) — never coalesced.
    Other,
}

impl EditKind {
    fn merges_with(self, next: EditKind) -> bool {
        match (self, next) {
            (EditKind::Insert(a), EditKind::Insert(b)) => a == b,
            (EditKind::Backspace, EditKind::Backspace) => true,
            (EditKind::Delete, EditKind::Delete) => true,
            _ => false,
        }
    }
}

#[derive(Clone)]
struct Snapshot {
    lines: Vec<String>,
    cursors: Vec<Cursor>,
}

pub struct History {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last: Option<(Instant, EditKind)>,
    saved_lines: Vec<String>,
}

impl History {
    pub fn new(lines: Vec<String>) -> Self {
        History {
            undo: Vec::new(),
            redo: Vec::new(),
            last: None,
            saved_lines: lines,
        }
    }

    /// Record an externally saved snapshot for a stored document.
    pub fn mark_saved_lines(&mut self, lines: Vec<String>) {
        self.saved_lines = lines;
    }
}

impl Core {
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            lines: self.buffer.snapshot_lines(),
            cursors: self.cursors.clone(),
        }
    }

    /// Record the state *before* an edit, starting a new undo group if needed.
    pub(crate) fn begin_edit(&mut self, kind: EditKind) {
        let now = Instant::now();
        let merge = self
            .history
            .last
            .map(|(t, prev)| prev.merges_with(kind) && now.duration_since(t) <= PAUSE)
            .unwrap_or(false);

        if !merge {
            if self.history.undo.len() >= MAX_UNDO {
                self.history.undo.remove(0);
            }
            let snap = self.snapshot();
            self.history.undo.push(snap);
        }
        self.history.last = Some((now, kind));
        self.history.redo.clear();
    }

    /// Start a standalone undo group for an external edit (DScript, paste, …).
    pub fn begin_external_edit(&mut self) {
        self.begin_edit(EditKind::Other);
    }

    /// End the current coalescing group (called when the cursor moves).
    pub fn break_undo_group(&mut self) {
        self.history.last = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.history.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.history.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(snap) = self.history.undo.pop() else {
            return false;
        };
        let current = self.snapshot();
        self.history.redo.push(current);
        self.restore_snapshot(snap);
        self.history.last = None;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snap) = self.history.redo.pop() else {
            return false;
        };
        let current = self.snapshot();
        self.history.undo.push(current);
        self.restore_snapshot(snap);
        self.history.last = None;
        true
    }

    fn restore_snapshot(&mut self, snap: Snapshot) {
        self.buffer.restore_lines(snap.lines);
        self.cursors = if snap.cursors.is_empty() {
            vec![Cursor::collapsed(0, 0)]
        } else {
            snap.cursors
        };
        self.dedupe_cursors();
        self.sync_primary();
        self.invalidate_folds();
        self.buffer.dirty = self.buffer.snapshot_lines() != self.history.saved_lines;
        self.refresh_search();
    }

    /// Mark the current contents as saved (clears the dirty flag).
    pub fn mark_saved(&mut self) {
        self.history.saved_lines = self.buffer.snapshot_lines();
        self.buffer.dirty = false;
    }

    /// Forget all history (used when a document is replaced or reset).
    #[allow(dead_code)]
    pub fn reset_history(&mut self) {
        self.history.undo.clear();
        self.history.redo.clear();
        self.history.last = None;
        self.history.saved_lines = self.buffer.snapshot_lines();
        self.buffer.dirty = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;

    fn core_with(text: &str) -> Core {
        let mut buffer = Buffer::empty();
        buffer.insert_str(text);
        let mut core = Core::new(buffer);
        core.buffer.dirty = false;
        core
    }

    fn type_str(core: &mut Core, s: &str) {
        for c in s.chars() {
            core.edit_insert_char(c);
        }
    }

    #[test]
    fn undo_rewinds_a_whole_word() {
        let mut core = core_with("");
        type_str(&mut core, "hello");
        assert_eq!(core.buffer.line(0), "hello");
        assert!(core.undo());
        assert_eq!(core.buffer.line(0), "");
        assert!(core.redo());
        assert_eq!(core.buffer.line(0), "hello");
    }

    #[test]
    fn undo_splits_on_character_class() {
        let mut core = core_with("");
        type_str(&mut core, "ab cd");
        assert_eq!(core.buffer.line(0), "ab cd");

        core.undo();
        assert_eq!(core.buffer.line(0), "ab ");
        core.undo();
        assert_eq!(core.buffer.line(0), "ab");
        core.undo();
        assert_eq!(core.buffer.line(0), "");
    }

    #[test]
    fn pause_starts_a_new_group() {
        let mut core = core_with("");
        type_str(&mut core, "ab");
        core.break_undo_group(); // simulate a pause or cursor move
        type_str(&mut core, "cd");
        assert_eq!(core.buffer.line(0), "abcd");

        core.undo();
        assert_eq!(core.buffer.line(0), "ab");
        core.undo();
        assert_eq!(core.buffer.line(0), "");
    }

    #[test]
    fn backspaces_coalesce() {
        let mut core = core_with("abc");
        core.set_cursor(0, 3);
        core.edit_backspace();
        core.edit_backspace();
        core.edit_backspace();
        assert_eq!(core.buffer.line(0), "");
        core.undo();
        assert_eq!(core.buffer.line(0), "abc");
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut core = core_with("");
        type_str(&mut core, "a");
        core.undo();
        assert!(core.can_redo());

        type_str(&mut core, "b");
        assert!(!core.can_redo());
        assert_eq!(core.buffer.line(0), "b");
    }

    #[test]
    fn undo_restores_dirty_state() {
        let mut core = core_with("abc");
        assert!(!core.buffer.dirty);
        type_str(&mut core, "d");
        assert!(core.buffer.dirty);

        core.undo();
        assert_eq!(core.buffer.line(0), "abc");
        assert!(!core.buffer.dirty);
    }

    #[test]
    fn undo_restores_cursor() {
        let mut core = core_with("");
        type_str(&mut core, "abc");
        core.set_cursor(0, 1);
        core.break_undo_group();
        type_str(&mut core, "X");
        assert_eq!(core.buffer.line(0), "aXbc");

        core.undo();
        assert_eq!(core.buffer.line(0), "abc");
        assert_eq!(core.buffer.col, 1);
    }
}
