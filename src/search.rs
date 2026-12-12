//! Find & replace state and operations.
//!
//! Matching is case-insensitive and single-line. The search state lives in the
//! core so it can be driven by the interactive prompt (`Ctrl+F` / `Ctrl+H`),
//! DScript, or plugins.

use crate::core::Core;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchMode {
    Find,
    Replace,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchField {
    Query,
    Replacement,
}

#[derive(Clone, Debug)]
pub struct SearchMatch {
    pub row: usize,
    pub col: usize,
    pub len: usize,
}

pub struct SearchState {
    pub open: bool,
    pub mode: SearchMode,
    pub field: SearchField,
    pub query: String,
    pub query_cursor: usize,
    pub replacement: String,
    pub repl_cursor: usize,
    pub matches: Vec<SearchMatch>,
    /// Index into `matches` of the current match, if any.
    pub current: Option<usize>,
    pub error: Option<String>,
}

impl Default for SearchState {
    fn default() -> Self {
        SearchState {
            open: false,
            mode: SearchMode::Find,
            field: SearchField::Query,
            query: String::new(),
            query_cursor: 0,
            replacement: String::new(),
            repl_cursor: 0,
            matches: Vec::new(),
            current: None,
            error: None,
        }
    }
}

/// Find all case-insensitive, non-overlapping occurrences of `query`.
pub fn find_matches(lines: &[String], query: &str) -> Vec<SearchMatch> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (row, line) in lines.iter().enumerate() {
        for (col, len) in find_in_line(line, query) {
            out.push(SearchMatch { row, col, len });
        }
    }
    out
}

/// Character spans of `query` within one line.
fn find_in_line(line: &str, query: &str) -> Vec<(usize, usize)> {
    let hay: Vec<char> = line.chars().collect();
    let needle: Vec<char> = query.chars().collect();
    let mut spans = Vec::new();
    if needle.is_empty() || needle.len() > hay.len() {
        return spans;
    }

    let mut i = 0;
    while i + needle.len() <= hay.len() {
        let matched = (0..needle.len()).all(|j| chars_eq_ignore_case(hay[i + j], needle[j]));
        if matched {
            spans.push((i, needle.len()));
            i += needle.len();
        } else {
            i += 1;
        }
    }
    spans
}

fn chars_eq_ignore_case(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

impl Core {
    // --- Opening / closing ----------------------------------------------

    pub fn search_open(&mut self, mode: SearchMode) {
        self.prompt = None;
        self.collapse_cursors();
        let previous_query = self.search.query.clone();
        let replacement = self.search.replacement.clone();
        let repl_cursor = replacement.chars().count();

        let prefill = match self.selected_text() {
            Some(text) if !text.is_empty() && !text.contains('\n') => text,
            _ => previous_query,
        };
        let query_cursor = prefill.chars().count();

        self.search = SearchState {
            open: true,
            mode,
            field: SearchField::Query,
            query: prefill,
            query_cursor,
            replacement,
            repl_cursor,
            matches: Vec::new(),
            current: None,
            error: None,
        };
        self.search_recompute();
    }

    /// Close the prompt but keep the query for next time.
    pub fn search_close(&mut self) {
        self.search.open = false;
        self.search.matches.clear();
        self.search.current = None;
        self.search.error = None;
    }

    /// Close and forget everything (also removes highlighting).
    pub fn search_clear(&mut self) {
        self.search = SearchState::default();
    }

    // --- Editing the prompt ---------------------------------------------

    fn active_mut(&mut self) -> (&mut String, &mut usize) {
        if self.search.field == SearchField::Query {
            (&mut self.search.query, &mut self.search.query_cursor)
        } else {
            (&mut self.search.replacement, &mut self.search.repl_cursor)
        }
    }

    pub fn search_insert_char(&mut self, c: char) {
        let editing_query = self.search.field == SearchField::Query;
        {
            let (text, cursor) = self.active_mut();
            let byte = char_to_byte(text, *cursor);
            text.insert(byte, c);
            *cursor += 1;
        }
        self.search.error = None;
        if editing_query {
            self.search_recompute();
        }
    }

    pub fn search_backspace(&mut self) {
        let editing_query = self.search.field == SearchField::Query;
        {
            let (text, cursor) = self.active_mut();
            if *cursor > 0 {
                let start = char_to_byte(text, *cursor - 1);
                let end = char_to_byte(text, *cursor);
                text.replace_range(start..end, "");
                *cursor -= 1;
            }
        }
        self.search.error = None;
        if editing_query {
            self.search_recompute();
        }
    }

    pub fn search_delete(&mut self) {
        let editing_query = self.search.field == SearchField::Query;
        {
            let (text, cursor) = self.active_mut();
            let len = text.chars().count();
            if *cursor < len {
                let start = char_to_byte(text, *cursor);
                let end = char_to_byte(text, *cursor + 1);
                text.replace_range(start..end, "");
            }
        }
        self.search.error = None;
        if editing_query {
            self.search_recompute();
        }
    }

    pub fn search_left(&mut self) {
        let (_, cursor) = self.active_mut();
        *cursor = cursor.saturating_sub(1);
    }

    pub fn search_right(&mut self) {
        let (text, cursor) = self.active_mut();
        let len = text.chars().count();
        if *cursor < len {
            *cursor += 1;
        }
    }

    pub fn search_home(&mut self) {
        let (_, cursor) = self.active_mut();
        *cursor = 0;
    }

    pub fn search_end(&mut self) {
        let (text, cursor) = self.active_mut();
        *cursor = text.chars().count();
    }

    pub fn search_clear_field(&mut self) {
        let editing_query = self.search.field == SearchField::Query;
        let (text, cursor) = self.active_mut();
        text.clear();
        *cursor = 0;
        if editing_query {
            self.search_recompute();
        }
    }

    pub fn search_toggle_field(&mut self) {
        if self.search.mode == SearchMode::Replace {
            self.search.field = match self.search.field {
                SearchField::Query => SearchField::Replacement,
                SearchField::Replacement => SearchField::Query,
            };
        }
    }

    // --- Matching / navigation ------------------------------------------

    pub fn search_recompute(&mut self) {
        self.search.matches = find_matches(self.buffer.lines(), &self.search.query);
        self.search.current = None;
        self.search.error = None;
    }

    /// Set the query programmatically (DScript / plugins) and recompute matches.
    pub fn search_set_query(&mut self, query: &str) {
        self.search.query = query.to_string();
        self.search.query_cursor = query.chars().count();
        self.search.matches = find_matches(self.buffer.lines(), query);
        self.search.current = None;
        self.search.error = None;
    }

    /// Recompute matches after a buffer edit, if highlighting is active.
    pub fn refresh_search(&mut self) {
        if !self.search.query.is_empty() && (self.search.open || !self.search.matches.is_empty()) {
            self.search.matches = find_matches(self.buffer.lines(), &self.search.query);
            self.search.current = None;
        }
    }

    /// Jump to the first match at/after the cursor.
    pub fn search_jump_first(&mut self) -> bool {
        self.search.current = None;
        self.search_next(false)
    }

    /// Move to the next (or previous) match, selecting it.
    pub fn search_next(&mut self, backwards: bool) -> bool {
        let len = self.search.matches.len();
        if len == 0 {
            self.search.error = Some("no matches".to_string());
            return false;
        }

        let cursor = (self.buffer.row, self.buffer.col);
        let index = match self.search.current {
            Some(i) if i < len => {
                if backwards {
                    (i + len - 1) % len
                } else {
                    (i + 1) % len
                }
            }
            _ => {
                if backwards {
                    self.search
                        .matches
                        .iter()
                        .rposition(|m| (m.row, m.col) < cursor)
                        .unwrap_or(len - 1)
                } else {
                    self.search
                        .matches
                        .iter()
                        .position(|m| (m.row, m.col) >= cursor)
                        .unwrap_or(0)
                }
            }
        };

        self.search.current = Some(index);
        self.search.error = None;
        let m = self.search.matches[index].clone();
        self.set_selection(
            m.row as i64,
            m.col as i64,
            m.row as i64,
            (m.col + m.len) as i64,
        );
        self.ensure_cursor_visible();
        true
    }

    /// Enter in the prompt: replace when editing the replacement field,
    /// otherwise jump to the next match.
    pub fn search_accept(&mut self) {
        if self.search.mode == SearchMode::Replace
            && self.search.field == SearchField::Replacement
            && self.search.current.is_some()
        {
            self.search_replace_current();
        } else {
            self.search_next(false);
        }
    }

    /// Replace the current match with the replacement text, then advance.
    pub fn search_replace_current(&mut self) -> bool {
        self.collapse_cursors();
        let Some(index) = self.search.current else {
            return self.search_next(false);
        };
        let Some(m) = self.search.matches.get(index).cloned() else {
            return self.search_next(false);
        };

        let replacement = self.search.replacement.clone();
        self.begin_external_edit();

        self.buffer
            .delete_range((m.row, m.col), (m.row, m.col + m.len));
        self.buffer.row = m.row;
        self.buffer.col = m.col;
        self.buffer.insert_str(&replacement);
        self.clear_selection();

        self.search.matches = find_matches(self.buffer.lines(), &self.search.query);
        self.search.current = None;
        self.search_next(false);
        true
    }

    /// Replace every case-insensitive occurrence of `find` with `replace`.
    pub fn search_replace_all(&mut self, find: &str, replace: &str) -> usize {
        self.collapse_cursors();
        if find.is_empty() {
            return 0;
        }

        let mut new_lines = Vec::with_capacity(self.buffer.line_count());
        let mut count = 0usize;
        for line in self.buffer.lines() {
            let spans = find_in_line(line, find);
            if spans.is_empty() {
                new_lines.push(line.clone());
                continue;
            }
            let chars: Vec<char> = line.chars().collect();
            let mut out = String::new();
            let mut last = 0;
            for (col, len) in spans {
                out.extend(chars[last..col].iter());
                out.push_str(replace);
                last = col + len;
                count += 1;
            }
            out.extend(chars[last..].iter());
            new_lines.push(out);
        }

        if count == 0 {
            return 0;
        }

        self.begin_external_edit();
        self.buffer.restore_lines(new_lines);
        let max_row = self.buffer.line_count().saturating_sub(1);
        self.buffer.row = self.buffer.row.min(max_row);
        self.buffer.col = self.buffer.col.min(self.buffer.line_len(self.buffer.row));
        self.clear_selection();

        if !self.search.query.is_empty() {
            self.search.matches = find_matches(self.buffer.lines(), &self.search.query);
            self.search.current = None;
        }
        count
    }
}

fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;

    fn core_with(text: &str) -> Core {
        let mut buffer = Buffer::empty();
        buffer.insert_str(text);
        Core::new(buffer)
    }

    #[test]
    fn find_is_case_insensitive() {
        let lines = vec!["Foo foo".to_string(), "bar".to_string()];
        let m = find_matches(&lines, "foo");
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].row, m[0].col, m[0].len), (0, 0, 3));
        assert_eq!((m[1].row, m[1].col), (0, 4));
    }

    #[test]
    fn next_wraps_and_prev_reverses() {
        let mut core = core_with("one two one");
        core.search_set_query("one");

        assert!(core.search_next(false));
        assert_eq!(core.buffer.col, 3);
        assert_eq!(core.selected_text().as_deref(), Some("one"));

        assert!(core.search_next(false));
        assert_eq!(core.buffer.col, 11);

        assert!(core.search_next(false)); // wrap to the first
        assert_eq!(core.buffer.col, 3);

        assert!(core.search_next(true)); // back to the second
        assert_eq!(core.buffer.col, 11);
    }

    #[test]
    fn empty_search_reports_no_matches() {
        let mut core = core_with("abc");
        core.search_set_query("zzz");
        assert!(!core.search_next(false));
        assert_eq!(core.search.error.as_deref(), Some("no matches"));
    }

    #[test]
    fn replace_all_is_case_insensitive_and_undoable() {
        let mut core = core_with("foo bar foo\nFOO");
        let count = core.search_replace_all("foo", "X");
        assert_eq!(count, 3);
        assert_eq!(core.buffer.line(0), "X bar X");
        assert_eq!(core.buffer.line(1), "X");

        assert!(core.undo());
        assert_eq!(core.buffer.line(0), "foo bar foo");
        assert_eq!(core.buffer.line(1), "FOO");
    }

    #[test]
    fn replace_current_advances() {
        let mut core = core_with("a b a");
        core.search_set_query("a");
        core.search.replacement = "X".to_string();
        core.search.repl_cursor = 1;

        assert!(core.search_next(false));
        assert!(core.search_replace_current());
        assert_eq!(core.buffer.line(0), "X b a");

        // The next match is selected for the following replace.
        assert_eq!(core.selected_text().as_deref(), Some("a"));
    }
}
