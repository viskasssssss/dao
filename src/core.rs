//! The editor core: the document, cursor, view offsets, and status line.
//!
//! The core knows nothing about how text is *drawn* — that is the job of
//! plugins. It owns the model and the default keyboard editing behaviour, and
//! exposes everything a plugin needs through the Luau API (see `plugin::api`).

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::buffer::Buffer;
use crate::clipboard::Clipboard;
use crate::history::{EditKind, History};
use crate::search::SearchState;

/// A transient status-line message (e.g. save results, quit confirmation).
pub struct Status {
    pub text: String,
    pub is_error: bool,
}

/// The fixed end of a selection. The cursor is the moving end.
#[derive(Clone, Copy, Debug)]
pub struct Selection {
    pub anchor_row: usize,
    pub anchor_col: usize,
}

/// The command prompt (minibuffer) used to run DScript commands.
pub struct Prompt {
    /// The text being edited.
    pub input: String,
    /// Cursor position within `input`, in characters.
    pub cursor: usize,
    /// Last execution error, shown inline until the user edits the input.
    pub error: Option<String>,
}

impl Prompt {
    pub fn new() -> Self {
        Prompt {
            input: String::new(),
            cursor: 0,
            error: None,
        }
    }

    pub fn insert_char(&mut self, c: char) {
        let byte = char_to_byte(&self.input, self.cursor);
        self.input.insert(byte, c);
        self.cursor += 1;
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let start = char_to_byte(&self.input, self.cursor - 1);
            let end = char_to_byte(&self.input, self.cursor);
            self.input.replace_range(start..end, "");
            self.cursor -= 1;
        }
    }

    pub fn delete(&mut self) {
        let len = self.input.chars().count();
        if self.cursor < len {
            let start = char_to_byte(&self.input, self.cursor);
            let end = char_to_byte(&self.input, self.cursor + 1);
            self.input.replace_range(start..end, "");
        }
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        if self.cursor < self.input.chars().count() {
            self.cursor += 1;
        }
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.input.chars().count();
    }

    pub fn clear(&mut self) {
        self.input.clear();
        self.cursor = 0;
    }
}

/// The editor's mutable model and view state.
pub struct Core {
    pub buffer: Buffer,
    /// First visible line (vertical scroll offset).
    pub scroll: usize,
    /// First visible column (horizontal scroll offset).
    pub hscroll: usize,
    /// Current status-line message, if any.
    pub status: Option<Status>,
    /// Active command prompt, if the user is entering a DScript command.
    pub prompt: Option<Prompt>,
    /// Editor options set via DScript (`set <name> <value>`).
    pub options: HashMap<String, String>,
    /// DScript variables (persist across prompt invocations and `.daorc`).
    pub vars: HashMap<String, String>,
    /// Fixed end of the current selection, if any.
    pub selection: Option<Selection>,
    /// System clipboard (with an in-process fallback).
    pub clipboard: Clipboard,
    /// Undo/redo history.
    pub history: History,
    /// Find & replace state.
    pub search: SearchState,
    /// Whether the user has already confirmed quitting with unsaved changes.
    pub quit_armed: bool,
    /// Whether the user asked to quit.
    pub should_quit: bool,
    /// Full terminal width, updated every frame.
    pub width: u16,
    /// Full terminal height, updated every frame.
    pub height: u16,
}

impl Core {
    pub fn new(buffer: Buffer) -> Self {
        let mut options = HashMap::new();
        options.insert("tab_width".to_string(), "4".to_string());
        options.insert("auto_indent".to_string(), "on".to_string());
        options.insert("auto_close".to_string(), "on".to_string());
        let saved_lines = buffer.snapshot_lines();
        Core {
            buffer,
            scroll: 0,
            hscroll: 0,
            status: None,
            prompt: None,
            options,
            vars: HashMap::new(),
            selection: None,
            clipboard: Clipboard::new(),
            history: History::new(saved_lines),
            search: SearchState::default(),
            quit_armed: false,
            should_quit: false,
            width: 0,
            height: 0,
        }
    }

    /// The configured tab width (number of spaces inserted by Tab).
    pub fn tab_width(&self) -> usize {
        self.options
            .get("tab_width")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(4)
            .max(1)
    }

    /// Read a boolean option (`on/off`, `true/false`, `1/0`, `yes/no`).
    pub fn option_bool(&self, name: &str, default: bool) -> bool {
        match self.options.get(name) {
            Some(value) => match value.trim().to_ascii_lowercase().as_str() {
                "on" | "true" | "1" | "yes" => true,
                "off" | "false" | "0" | "no" => false,
                _ => default,
            },
            None => default,
        }
    }

    /// Record the current terminal size.
    pub fn set_geometry(&mut self, width: u16, height: u16) {
        self.width = width;
        self.height = height;
    }

    /// Rows available for text (everything above the status line).
    pub fn text_height(&self) -> usize {
        self.height.saturating_sub(1) as usize
    }

    /// Move the cursor, clamping to valid buffer positions. Coordinates are
    /// clamped so a plugin (or a mouse click) can pass any value safely.
    pub fn set_cursor(&mut self, row: i64, col: i64) {
        self.break_undo_group();
        let max_row = self.buffer.line_count().saturating_sub(1);
        let row = row.clamp(0, max_row as i64) as usize;
        let max_col = self.buffer.line_len(row);
        let col = col.clamp(0, max_col as i64) as usize;
        self.buffer.row = row;
        self.buffer.col = col;
    }

    // --- Selection -------------------------------------------------------

    fn clamp_row(&self, row: i64) -> usize {
        row.clamp(0, self.buffer.line_count().saturating_sub(1) as i64) as usize
    }

    fn clamp_col(&self, row: usize, col: i64) -> usize {
        col.clamp(0, self.buffer.line_len(row) as i64) as usize
    }

    /// The normalized selection as `(start, end)` in document order, with an
    /// exclusive end. Returns `None` when nothing is selected.
    pub fn selection_range(&self) -> Option<((usize, usize), (usize, usize))> {
        let sel = self.selection?;
        let ar = self.clamp_row(sel.anchor_row as i64);
        let ac = self.clamp_col(ar, sel.anchor_col as i64);
        let cr = self.clamp_row(self.buffer.row as i64);
        let cc = self.clamp_col(cr, self.buffer.col as i64);
        let anchor = (ar, ac);
        let cursor = (cr, cc);
        if anchor == cursor {
            None
        } else if anchor < cursor {
            Some((anchor, cursor))
        } else {
            Some((cursor, anchor))
        }
    }

    pub fn has_selection(&self) -> bool {
        self.selection_range().is_some()
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// The selected text, or `None` if nothing is selected.
    pub fn selected_text(&self) -> Option<String> {
        let ((r1, c1), (r2, c2)) = self.selection_range()?;
        let mut out = String::new();
        if r1 == r2 {
            out.push_str(&self.buffer.subline(r1, c1, c2.saturating_sub(c1)));
        } else {
            out.push_str(&self.buffer.subline(r1, c1, usize::MAX));
            for row in (r1 + 1)..r2 {
                out.push('\n');
                out.push_str(self.buffer.line_or_empty(row));
            }
            out.push('\n');
            out.push_str(&self.buffer.subline(r2, 0, c2));
        }
        Some(out)
    }

    /// Delete the current selection, moving the cursor to its start.
    pub fn delete_selection(&mut self) -> bool {
        if let Some((start, end)) = self.selection_range() {
            self.buffer.delete_range(start, end);
            self.buffer.row = start.0;
            self.buffer.col = start.1;
            self.selection = None;
            true
        } else {
            false
        }
    }

    /// Select the entire buffer.
    pub fn select_all(&mut self) {
        self.break_undo_group();
        self.selection = Some(Selection {
            anchor_row: 0,
            anchor_col: 0,
        });
        let last = self.buffer.line_count().saturating_sub(1);
        self.buffer.row = last;
        self.buffer.col = self.buffer.line_len(last);
    }

    /// Set the selection anchor (the fixed end). The cursor is the other end.
    pub fn set_anchor(&mut self, row: i64, col: i64) {
        self.break_undo_group();
        let r = self.clamp_row(row);
        let c = self.clamp_col(r, col);
        self.selection = Some(Selection {
            anchor_row: r,
            anchor_col: c,
        });
    }

    /// Set an explicit selection from start to end (both clamped).
    pub fn set_selection(&mut self, sr: i64, sc: i64, er: i64, ec: i64) {
        self.break_undo_group();
        let sr = self.clamp_row(sr);
        let sc = self.clamp_col(sr, sc);
        let er = self.clamp_row(er);
        let ec = self.clamp_col(er, ec);
        self.selection = Some(Selection {
            anchor_row: sr,
            anchor_col: sc,
        });
        self.buffer.row = er;
        self.buffer.col = ec;
    }

    /// Select the "word" (run of word chars, whitespace, or punctuation) around
    /// a position. Used for double-click.
    pub fn select_word(&mut self, row: i64, col: i64) {
        self.break_undo_group();
        let row = self.clamp_row(row);
        let len = self.buffer.line_len(row);
        if len == 0 {
            self.selection = Some(Selection {
                anchor_row: row,
                anchor_col: 0,
            });
            self.buffer.row = row;
            self.buffer.col = 0;
            return;
        }

        let mut col = self.clamp_col(row, col);
        if col >= len {
            col = len - 1;
        }
        let chars: Vec<char> = self.buffer.line_or_empty(row).chars().collect();
        let class = char_class(chars[col]);

        let mut start = col;
        while start > 0 && char_class(chars[start - 1]) == class {
            start -= 1;
        }
        let mut end = col + 1;
        while end < len && char_class(chars[end]) == class {
            end += 1;
        }

        self.selection = Some(Selection {
            anchor_row: row,
            anchor_col: start,
        });
        self.buffer.row = row;
        self.buffer.col = end;
    }

    /// Select a whole line, including its trailing newline when possible.
    /// Used for triple-click.
    pub fn select_line(&mut self, row: i64) {
        self.break_undo_group();
        let row = self.clamp_row(row);
        self.selection = Some(Selection {
            anchor_row: row,
            anchor_col: 0,
        });
        if row + 1 < self.buffer.line_count() {
            self.buffer.row = row + 1;
            self.buffer.col = 0;
        } else {
            self.buffer.row = row;
            self.buffer.col = self.buffer.line_len(row);
        }
    }

    /// Copy the selection, or the current line when nothing is selected.
    pub fn copy(&mut self) -> Option<String> {
        let text = match self.selected_text() {
            Some(text) => text,
            None => {
                let mut line = self.buffer.line_or_empty(self.buffer.row).to_string();
                line.push('\n');
                line
            }
        };
        self.clipboard.set(&text);
        Some(text)
    }

    /// Cut the selection, or the current line when nothing is selected.
    pub fn cut(&mut self) -> Option<String> {
        if !self.has_selection() {
            self.select_line(self.buffer.row as i64);
        }
        let text = self.selected_text()?;
        self.clipboard.set(&text);
        self.begin_external_edit();
        self.delete_selection();
        self.refresh_search();
        Some(text)
    }

    /// Paste the clipboard at the cursor, replacing any selection.
    pub fn paste(&mut self) -> bool {
        let Some(text) = self.clipboard.get() else {
            return false;
        };
        self.insert_text(&text);
        true
    }

    /// Insert arbitrary text (replacing any selection) as one undo group.
    pub fn insert_text(&mut self, text: &str) {
        self.begin_external_edit();
        if self.has_selection() {
            self.delete_selection();
        }
        self.buffer.insert_str(text);
        self.selection = None;
        self.refresh_search();
    }

    // --- Core-owned commands ---------------------------------------------

    /// Handle Ctrl+Q: quit, or arm a confirmation if there are unsaved changes.
    pub fn handle_quit(&mut self) {
        if self.buffer.dirty && !self.quit_armed {
            self.quit_armed = true;
            self.status = Some(Status {
                text: "Unsaved changes — press Ctrl+Q again to quit, Ctrl+S to save".into(),
                is_error: true,
            });
        } else {
            self.should_quit = true;
        }
    }

    /// Handle Ctrl+S: write the buffer to disk.
    pub fn handle_save(&mut self) {
        let status = match self.buffer.save() {
            Ok(()) => {
                self.mark_saved();
                Status {
                    text: "Saved".into(),
                    is_error: false,
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Status {
                text: "Cannot save: no filename (open a file first)".into(),
                is_error: true,
            },
            Err(e) => Status {
                text: format!("Save failed: {e}"),
                is_error: true,
            },
        };
        self.status = Some(status);
    }

    // --- Editing with history, auto-indent, and auto-close ---------------

    pub fn edit_insert_char(&mut self, c: char) {
        self.status = None;
        let has_selection = self.has_selection();
        let auto_close = self.option_bool("auto_close", true);

        // Typing over an auto-inserted closing character doesn't modify the
        // buffer, so it doesn't create an undo step.
        if auto_close && !has_selection {
            if let Some(close) = closing_pair(c) {
                if c == close
                    && self.buffer.char_at(self.buffer.row, self.buffer.col) == Some(close)
                {
                    self.buffer.move_right();
                    return;
                }
            } else if matches!(c, ')' | ']' | '}')
                && self.buffer.char_at(self.buffer.row, self.buffer.col) == Some(c)
            {
                self.buffer.move_right();
                return;
            }
        }

        self.begin_edit(EditKind::Insert(char_class(c)));
        if has_selection {
            self.delete_selection();
        }

        if auto_close {
            if let Some(close) = closing_pair(c) {
                self.buffer.insert_char(c);
                self.buffer.insert_char(close);
                self.buffer.move_left();
                self.refresh_search();
                return;
            }
        }

        self.buffer.insert_char(c);
        self.refresh_search();
    }

    pub fn edit_newline(&mut self) {
        self.status = None;
        self.begin_edit(EditKind::Other);
        if self.has_selection() {
            self.delete_selection();
        }
        let indent = if self.option_bool("auto_indent", true) {
            self.buffer
                .line_or_empty(self.buffer.row)
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect::<String>()
        } else {
            String::new()
        };
        self.buffer.insert_newline();
        for c in indent.chars() {
            self.buffer.insert_char(c);
        }
        self.refresh_search();
    }

    pub fn edit_backspace(&mut self) {
        self.status = None;
        let has_selection = self.has_selection();
        if !has_selection && self.buffer.row == 0 && self.buffer.col == 0 {
            return;
        }
        self.begin_edit(EditKind::Backspace);
        if has_selection {
            self.delete_selection();
            self.refresh_search();
            return;
        }

        // Deleting inside an empty auto-closed pair removes both characters.
        if self.option_bool("auto_close", true) && self.buffer.col > 0 {
            let before = self.buffer.char_at(self.buffer.row, self.buffer.col - 1);
            let at = self.buffer.char_at(self.buffer.row, self.buffer.col);
            if let (Some(open), Some(close)) = (before, at) {
                if closing_pair(open) == Some(close) {
                    self.buffer.backspace();
                    self.buffer.delete();
                    self.refresh_search();
                    return;
                }
            }
        }

        self.buffer.backspace();
        self.refresh_search();
    }

    pub fn edit_delete(&mut self) {
        self.status = None;
        let has_selection = self.has_selection();
        let at_end = self.buffer.row + 1 >= self.buffer.line_count()
            && self.buffer.col >= self.buffer.line_len(self.buffer.row);
        if !has_selection && at_end {
            return;
        }
        self.begin_edit(EditKind::Delete);
        if has_selection {
            self.delete_selection();
        } else {
            self.buffer.delete();
        }
        self.refresh_search();
    }

    pub fn edit_tab(&mut self) {
        self.status = None;
        self.begin_edit(EditKind::Insert(0));
        if self.has_selection() {
            self.delete_selection();
        }
        let width = self.tab_width();
        for _ in 0..width {
            self.buffer.insert_char(' ');
        }
        self.refresh_search();
    }

    // --- Default editing behaviour ---------------------------------------

    /// Apply a key event to the buffer. Plugins get a chance to consume keys
    /// before this runs; if none do, this default modeless editing applies.
    pub fn handle_default(&mut self, key: &KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let page = self.text_height().max(1);

        match key.code {
            KeyCode::Char(c) if !ctrl => self.edit_insert_char(c),
            KeyCode::Enter => self.edit_newline(),
            KeyCode::Backspace => self.edit_backspace(),
            KeyCode::Delete => self.edit_delete(),
            KeyCode::Tab => self.edit_tab(),

            // Movement collapses any selection and ends an undo group.
            KeyCode::Left => {
                self.clear_selection();
                self.break_undo_group();
                self.buffer.move_left();
            }
            KeyCode::Right => {
                self.clear_selection();
                self.break_undo_group();
                self.buffer.move_right();
            }
            KeyCode::Up => {
                self.clear_selection();
                self.break_undo_group();
                self.buffer.move_up();
            }
            KeyCode::Down => {
                self.clear_selection();
                self.break_undo_group();
                self.buffer.move_down();
            }
            KeyCode::Home if ctrl => {
                self.clear_selection();
                self.break_undo_group();
                self.buffer.move_top();
            }
            KeyCode::End if ctrl => {
                self.clear_selection();
                self.break_undo_group();
                self.buffer.move_bottom();
            }
            KeyCode::Home => {
                self.clear_selection();
                self.break_undo_group();
                self.buffer.move_home();
            }
            KeyCode::End => {
                self.clear_selection();
                self.break_undo_group();
                self.buffer.move_end();
            }
            KeyCode::PageUp => {
                self.clear_selection();
                self.break_undo_group();
                self.buffer.page_up(page);
            }
            KeyCode::PageDown => {
                self.clear_selection();
                self.break_undo_group();
                self.buffer.page_down(page);
            }

            _ => {}
        }
    }

    /// Keep the cursor within the visible region by adjusting the scroll
    /// offsets. Uses the same geometry helpers the built-in editor plugin uses,
    /// so the two never disagree about the layout.
    pub fn ensure_cursor_visible(&mut self) {
        let view_height = self.text_height();
        if view_height > 0 {
            if self.buffer.row < self.scroll {
                self.scroll = self.buffer.row;
            } else if self.buffer.row >= self.scroll + view_height {
                self.scroll = self.buffer.row + 1 - view_height;
            }
        }

        let view_width = text_width(self.width, self.buffer.line_count()) as usize;
        if view_width > 0 {
            if self.buffer.col < self.hscroll {
                self.hscroll = self.buffer.col;
            } else if self.buffer.col >= self.hscroll + view_width {
                self.hscroll = self.buffer.col + 1 - view_width;
            }
        }
    }
}

// --- Geometry helpers shared by the core and the plugin API --------------

/// Rows available for text given the full terminal height.
pub fn text_height(full_height: u16) -> u16 {
    full_height.saturating_sub(1)
}

/// Width of the line-number gutter for a document with `line_count` lines.
pub fn gutter_width(line_count: usize) -> u16 {
    line_count.max(1).to_string().len().max(3) as u16
}

/// Text columns available after the gutter.
pub fn text_width(full_width: u16, line_count: usize) -> u16 {
    full_width.saturating_sub(gutter_width(line_count) + 1)
}

/// Convert a character index into a byte index within `s`.
fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

/// Classify a character for double-click word selection: whitespace, word
/// (alphanumeric/underscore), or punctuation.
fn char_class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

/// The closing character auto-inserted for an opening one.
fn closing_pair(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' => Some('"'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core_with(text: &str) -> Core {
        let mut buffer = Buffer::empty();
        buffer.insert_str(text);
        Core::new(buffer)
    }

    #[test]
    fn set_cursor_clamps_to_buffer() {
        let mut core = core_with("abc\ndef");
        core.set_cursor(99, 99);
        assert_eq!((core.buffer.row, core.buffer.col), (1, 3));
        core.set_cursor(-5, -5);
        assert_eq!((core.buffer.row, core.buffer.col), (0, 0));
    }

    #[test]
    fn ensure_cursor_visible_scrolls_down() {
        let mut core = core_with(&"x\n".repeat(50));
        core.set_geometry(80, 11); // 10 text rows
        core.set_cursor(40, 0);
        core.ensure_cursor_visible();
        assert_eq!(core.scroll, 31);
        assert!(core.buffer.row >= core.scroll);
        assert!(core.buffer.row < core.scroll + 10);
    }

    #[test]
    fn ensure_cursor_visible_scrolls_left() {
        let mut core = core_with(&"a".repeat(200));
        core.set_geometry(20, 5);
        core.set_cursor(0, 150);
        core.ensure_cursor_visible();
        assert!(core.buffer.col >= core.hscroll);
        assert!(core.buffer.col < core.hscroll + text_width(20, 1) as usize);
    }

    #[test]
    fn selection_text_single_and_multi_line() {
        let mut core = core_with("abcdef\nghijkl\nmnop");
        core.set_selection(0, 2, 0, 5);
        assert_eq!(core.selected_text().as_deref(), Some("cde"));

        core.set_selection(0, 3, 2, 2);
        assert_eq!(core.selected_text().as_deref(), Some("def\nghijkl\nmn"));
    }

    #[test]
    fn selection_is_normalized_when_backwards() {
        let mut core = core_with("abcdef");
        core.buffer.row = 0;
        core.buffer.col = 1;
        core.set_anchor(0, 4);
        assert_eq!(core.selected_text().as_deref(), Some("bcd"));
    }

    #[test]
    fn delete_selection_joins_lines() {
        let mut core = core_with("abc\ndef");
        core.set_selection(0, 2, 1, 1);
        assert!(core.delete_selection());
        assert_eq!(core.buffer.line(0), "abef");
        assert_eq!(core.buffer.line_count(), 1);
        assert_eq!((core.buffer.row, core.buffer.col), (0, 2));
        assert!(!core.has_selection());
    }

    #[test]
    fn select_word_picks_word_run() {
        let mut core = core_with("foo bar_baz qux");
        core.select_word(0, 5);
        assert_eq!(core.selected_text().as_deref(), Some("bar_baz"));
        assert_eq!((core.buffer.row, core.buffer.col), (0, 11));
    }

    #[test]
    fn select_line_includes_newline() {
        let mut core = core_with("one\ntwo\nthree");
        core.select_line(1);
        assert_eq!(core.selected_text().as_deref(), Some("two\n"));
    }

    #[test]
    fn select_all_covers_buffer() {
        let mut core = core_with("ab\ncd");
        core.select_all();
        assert_eq!(core.selected_text().as_deref(), Some("ab\ncd"));
    }

    #[test]
    fn copy_cut_paste_round_trip() {
        let mut core = core_with("hello world");
        core.set_selection(0, 0, 0, 5);
        core.copy();
        assert_eq!(core.clipboard.get().as_deref(), Some("hello"));

        core.set_selection(0, 6, 0, 11);
        core.cut();
        assert_eq!(core.buffer.line(0), "hello ");
        assert_eq!(core.clipboard.get().as_deref(), Some("world"));

        core.paste();
        assert_eq!(core.buffer.line(0), "hello world");
    }

    #[test]
    fn typing_replaces_selection() {
        let mut core = core_with("abcdef");
        core.set_selection(0, 1, 0, 4);
        let key = KeyEvent::new(KeyCode::Char('X'), KeyModifiers::empty());
        core.handle_default(&key);
        assert_eq!(core.buffer.line(0), "aXef");
        assert!(!core.has_selection());
    }

    #[test]
    fn navigation_clears_selection() {
        let mut core = core_with("abcdef");
        core.set_selection(0, 1, 0, 4);
        let key = KeyEvent::new(KeyCode::Left, KeyModifiers::empty());
        core.handle_default(&key);
        assert!(!core.has_selection());
    }

    #[test]
    fn cut_without_selection_cuts_line() {
        let mut core = core_with("one\ntwo");
        core.buffer.row = 0;
        core.cut();
        assert_eq!(core.buffer.line(0), "two");
        assert_eq!(core.clipboard.get().as_deref(), Some("one\n"));
    }

    #[test]
    fn auto_close_inserts_and_types_over() {
        let mut core = core_with("");
        core.edit_insert_char('(');
        assert_eq!(core.buffer.line(0), "()");
        assert_eq!(core.buffer.col, 1);

        core.edit_insert_char(')');
        assert_eq!(core.buffer.line(0), "()");
        assert_eq!(core.buffer.col, 2);

        core.edit_insert_char('"');
        assert_eq!(core.buffer.line(0), "()\"\"");
        assert_eq!(core.buffer.col, 3);
        core.edit_insert_char('"');
        assert_eq!(core.buffer.line(0), "()\"\"");
        assert_eq!(core.buffer.col, 4);
    }

    #[test]
    fn backspace_deletes_empty_pair() {
        let mut core = core_with("");
        core.edit_insert_char('[');
        assert_eq!(core.buffer.line(0), "[]");
        core.edit_backspace();
        assert_eq!(core.buffer.line(0), "");
    }

    #[test]
    fn auto_close_can_be_disabled() {
        let mut core = core_with("");
        core.options
            .insert("auto_close".to_string(), "off".to_string());
        core.edit_insert_char('(');
        assert_eq!(core.buffer.line(0), "(");
    }

    #[test]
    fn enter_preserves_indentation() {
        let mut core = core_with("    foo");
        core.buffer.col = 7;
        core.edit_newline();
        assert_eq!(core.buffer.line(1), "    ");
        assert_eq!(core.buffer.col, 4);
    }

    #[test]
    fn auto_indent_can_be_disabled() {
        let mut core = core_with("  foo");
        core.options
            .insert("auto_indent".to_string(), "off".to_string());
        core.buffer.col = 5;
        core.edit_newline();
        assert_eq!(core.buffer.line(1), "");
    }
}
