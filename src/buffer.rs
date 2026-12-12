//! Text buffer: holds the file contents and all editing operations.
//!
//! The buffer stores the document as a list of lines. The cursor is tracked as
//! a `(row, col)` pair where `col` is a *character* index (not a byte index) so
//! that editing behaves correctly with multi-byte UTF-8 input.

/// A single editable text buffer.
pub struct Buffer {
    /// One entry per line. An empty file has a single empty line.
    lines: Vec<String>,
    /// Cursor row (0-based).
    pub row: usize,
    /// Cursor column, measured in characters (0-based).
    pub col: usize,
    /// Whether the buffer has unsaved changes.
    pub dirty: bool,
    /// File this buffer is associated with, if any.
    pub path: Option<String>,
}

#[allow(dead_code)] // cursor-movement helpers are also part of the buffer's public API
impl Buffer {
    /// Create an empty, unnamed buffer.
    pub fn empty() -> Self {
        Buffer {
            lines: vec![String::new()],
            row: 0,
            col: 0,
            dirty: false,
            path: None,
        }
    }

    /// Load a buffer from the given file path.
    pub fn from_file(path: &str) -> std::io::Result<Self> {
        let contents = std::fs::read_to_string(path)?;
        let mut lines: Vec<String> = contents
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
            .collect();

        // `split` always yields at least one element, but a trailing newline
        // produces a final empty line which we want to keep for round-tripping.
        if lines.is_empty() {
            lines.push(String::new());
        }

        Ok(Buffer {
            lines,
            row: 0,
            col: 0,
            dirty: false,
            path: Some(path.to_string()),
        })
    }

    /// Save the buffer to its associated path. Returns an error if the buffer
    /// has no path (it was never given a filename).
    pub fn save(&mut self) -> std::io::Result<()> {
        let path = match &self.path {
            Some(p) => p.clone(),
            None => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "no filename",
                ))
            }
        };
        let contents = self.lines.join("\n");
        std::fs::write(path, contents)?;
        self.dirty = false;
        Ok(())
    }

    /// Total number of lines.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Read-only access to a line by index.
    #[allow(dead_code)] // used by tests; kept as a natural public accessor
    pub fn line(&self, index: usize) -> &str {
        &self.lines[index]
    }

    /// Like [`Buffer::line`] but returns `""` for out-of-range indices.
    pub fn line_or_empty(&self, index: usize) -> &str {
        self.lines.get(index).map(String::as_str).unwrap_or("")
    }

    /// All lines, for read-only consumers such as search.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Clone the current lines (used for undo snapshots).
    pub fn snapshot_lines(&self) -> Vec<String> {
        self.lines.clone()
    }

    /// Replace all lines (used when restoring an undo snapshot).
    pub fn restore_lines(&mut self, lines: Vec<String>) {
        self.lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
    }

    /// The character at `(row, col)`, if it exists.
    pub fn char_at(&self, row: usize, col: usize) -> Option<char> {
        self.lines.get(row).and_then(|line| line.chars().nth(col))
    }

    /// Insert a whole line at `index` (clamped).
    pub fn insert_line_at(&mut self, index: usize, line: String) {
        let index = index.min(self.lines.len());
        self.lines.insert(index, line);
        self.dirty = true;
    }

    /// Remove a line, returning it. Always keeps at least one line.
    pub fn remove_line(&mut self, index: usize) -> Option<String> {
        if index >= self.lines.len() {
            return None;
        }
        let line = self.lines.remove(index);
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.dirty = true;
        Some(line)
    }

    /// Number of characters (not bytes) on a line, or 0 if out of range.
    pub fn line_len(&self, index: usize) -> usize {
        self.lines
            .get(index)
            .map(|l| l.chars().count())
            .unwrap_or(0)
    }

    /// A slice of a line by *character* offsets, used by renderers that need to
    /// apply horizontal scrolling without touching UTF-8 bytes.
    pub fn subline(&self, index: usize, start: usize, len: usize) -> String {
        match self.lines.get(index) {
            Some(line) => line.chars().skip(start).take(len).collect(),
            None => String::new(),
        }
    }

    /// Insert a whole string (e.g. from a paste), splitting on newlines.
    pub fn insert_str(&mut self, text: &str) {
        for (i, part) in text.split('\n').enumerate() {
            if i > 0 {
                self.insert_newline();
            }
            for c in part.chars() {
                if c != '\r' {
                    self.insert_char(c);
                }
            }
        }
    }

    /// The number of characters in the current line.
    fn current_line_len(&self) -> usize {
        self.lines[self.row].chars().count()
    }

    /// Clamp the column to a valid position on the current line.
    fn clamp_col(&mut self) {
        let len = self.current_line_len();
        if self.col > len {
            self.col = len;
        }
    }

    /// Insert a character at the cursor and advance the cursor.
    pub fn insert_char(&mut self, c: char) {
        let col = self.col;
        let line = &mut self.lines[self.row];
        let byte_idx = char_to_byte(line, col);
        line.insert(byte_idx, c);
        self.col += 1;
        self.dirty = true;
    }

    /// Split the current line at the cursor, creating a new line.
    pub fn insert_newline(&mut self) {
        let col = self.col;
        let line = &mut self.lines[self.row];
        let byte_idx = char_to_byte(line, col);
        let remainder = line.split_off(byte_idx);
        self.lines.insert(self.row + 1, remainder);
        self.row += 1;
        self.col = 0;
        self.dirty = true;
    }

    /// Delete the character before the cursor (Backspace).
    pub fn backspace(&mut self) {
        if self.col > 0 {
            let col = self.col;
            let line = &mut self.lines[self.row];
            let end = char_to_byte(line, col);
            let start = char_to_byte(line, col - 1);
            line.replace_range(start..end, "");
            self.col -= 1;
            self.dirty = true;
        } else if self.row > 0 {
            // Join with the previous line.
            let current = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.lines[self.row].chars().count();
            self.lines[self.row].push_str(&current);
            self.dirty = true;
        }
    }

    /// Delete the character under the cursor (Delete).
    pub fn delete(&mut self) {
        let len = self.current_line_len();
        if self.col < len {
            let col = self.col;
            let line = &mut self.lines[self.row];
            let start = char_to_byte(line, col);
            let end = char_to_byte(line, col + 1);
            line.replace_range(start..end, "");
            self.dirty = true;
        } else if self.row + 1 < self.lines.len() {
            // Join with the next line.
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next);
            self.dirty = true;
        }
    }

    /// Delete a half-open character range `[start, end)` across lines.
    ///
    /// Used for selection deletion. Both endpoints are `(row, col)` pairs in
    /// character columns.
    pub fn delete_range(&mut self, start: (usize, usize), end: (usize, usize)) {
        let (r1, c1) = start;
        let (r2, c2) = end;
        if r1 >= self.lines.len() || r2 >= self.lines.len() || r1 > r2 {
            return;
        }

        if r1 == r2 {
            let line = &mut self.lines[r1];
            let s = char_to_byte(line, c1);
            let e = char_to_byte(line, c2);
            if s < e {
                line.replace_range(s..e, "");
            }
        } else {
            let prefix: String = self.lines[r1].chars().take(c1).collect();
            let suffix: String = self.lines[r2].chars().skip(c2).collect();
            let joined = format!("{prefix}{suffix}");
            self.lines.drain(r1 + 1..=r2);
            self.lines[r1] = joined;
        }
        self.dirty = true;
    }

    // --- Cursor movement -------------------------------------------------
    pub fn move_left(&mut self) {
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.current_line_len();
        }
    }

    pub fn move_right(&mut self) {
        if self.col < self.current_line_len() {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    pub fn move_up(&mut self) {
        if self.row > 0 {
            self.row -= 1;
            self.clamp_col();
        }
    }

    pub fn move_down(&mut self) {
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.clamp_col();
        }
    }

    pub fn move_home(&mut self) {
        self.col = 0;
    }

    pub fn move_end(&mut self) {
        self.col = self.current_line_len();
    }

    /// Move up by a page, returning the number of rows actually moved.
    pub fn page_up(&mut self, amount: usize) {
        for _ in 0..amount {
            if self.row == 0 {
                break;
            }
            self.move_up();
        }
    }

    /// Move down by a page.
    pub fn page_down(&mut self, amount: usize) {
        for _ in 0..amount {
            if self.row + 1 >= self.lines.len() {
                break;
            }
            self.move_down();
        }
    }

    /// Jump to the very first line.
    pub fn move_top(&mut self) {
        self.row = 0;
        self.clamp_col();
    }

    /// Jump to the very last line.
    pub fn move_bottom(&mut self) {
        self.row = self.lines.len().saturating_sub(1);
        self.clamp_col();
    }
}

/// Convert a character index into a byte index within `s`.
fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer_with(text: &str) -> Buffer {
        let mut b = Buffer::empty();
        b.lines = text.split('\n').map(|s| s.to_string()).collect();
        b
    }

    #[test]
    fn insert_chars_and_newlines() {
        let mut b = Buffer::empty();
        for c in "hello".chars() {
            b.insert_char(c);
        }
        assert_eq!(b.line(0), "hello");
        assert_eq!(b.col, 5);

        b.insert_newline();
        assert_eq!(b.line(0), "hello");
        assert_eq!(b.line(1), "");
        assert_eq!((b.row, b.col), (1, 0));

        for c in "world".chars() {
            b.insert_char(c);
        }
        assert_eq!(b.lines, vec!["hello", "world"]);
        assert!(b.dirty);
    }

    #[test]
    fn split_in_middle_of_line() {
        let mut b = buffer_with("abcdef");
        b.col = 3;
        b.insert_newline();
        assert_eq!(b.lines, vec!["abc", "def"]);
        assert_eq!((b.row, b.col), (1, 0));
    }

    #[test]
    fn backspace_joins_lines() {
        let mut b = buffer_with("abc\ndef");
        b.row = 1;
        b.col = 0;
        b.backspace();
        assert_eq!(b.lines, vec!["abcdef"]);
        assert_eq!((b.row, b.col), (0, 3));
    }

    #[test]
    fn delete_joins_next_line() {
        let mut b = buffer_with("abc\ndef");
        b.row = 0;
        b.col = 3;
        b.delete();
        assert_eq!(b.lines, vec!["abcdef"]);
        assert_eq!((b.row, b.col), (0, 3));
    }

    #[test]
    fn backspace_and_delete_mid_line() {
        let mut b = buffer_with("abc");
        b.col = 2;
        b.backspace();
        assert_eq!(b.line(0), "ac");
        assert_eq!(b.col, 1);
        b.delete();
        assert_eq!(b.line(0), "a");
    }

    #[test]
    fn unicode_is_char_indexed() {
        let mut b = buffer_with("héllo");
        // Move to just after the é and delete it.
        b.col = 2;
        b.backspace();
        assert_eq!(b.line(0), "hllo");
        b.insert_char('é');
        assert_eq!(b.line(0), "héllo");
    }

    #[test]
    fn vertical_movement_clamps_column() {
        let mut b = buffer_with("long line\nx");
        b.col = 8;
        b.move_down();
        assert_eq!((b.row, b.col), (1, 1));
        b.move_up();
        assert_eq!((b.row, b.col), (0, 1));
    }

    #[test]
    fn save_round_trips() {
        let dir = std::env::temp_dir().join("dao-test-save");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("roundtrip.txt");
        std::fs::write(&path, "line one\nline two\n").unwrap();

        let mut b = Buffer::from_file(path.to_str().unwrap()).unwrap();
        assert_eq!(b.line_count(), 3);
        b.dirty = false;
        b.save().unwrap();

        let saved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(saved, "line one\nline two\n");
        assert!(!b.dirty);
    }
}
