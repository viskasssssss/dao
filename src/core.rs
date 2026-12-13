//! The editor core: documents, cursors, view state, and default editing.
//!
//! The core knows nothing about how text is *drawn* — that is the job of
//! plugins. It owns the active document model, per-window documents, multi-cursor
//! editing, undo/redo integration, search state, and folding state.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::buffer::Buffer;
use crate::clipboard::Clipboard;
use crate::folding::Folding;
use crate::history::{EditKind, History};
use crate::search::SearchState;
use crate::windows::{SplitDirection, WindowManager};

/// A transient status-line message (e.g. save results, quit confirmation).
pub struct Status {
    pub text: String,
    pub is_error: bool,
}

/// One editable document. The root editor and every editor window own one.
pub struct Document {
    pub buffer: Buffer,
    pub scroll: usize,
    pub hscroll: usize,
    pub status: Option<Status>,
    pub cursors: Vec<Cursor>,
    pub history: History,
    pub search: SearchState,
    pub folding: Folding,
}

impl Document {
    fn new(buffer: Buffer) -> Self {
        let saved_lines = buffer.snapshot_lines();
        Document {
            buffer,
            scroll: 0,
            hscroll: 0,
            status: None,
            cursors: vec![Cursor::collapsed(0, 0)],
            history: History::new(saved_lines),
            search: SearchState::default(),
            folding: Folding::new(),
        }
    }

    fn empty() -> Self {
        Self::new(Buffer::empty())
    }
}

/// A cursor with an optional selection anchor. The cursor is the moving end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    pub anchor: Option<(usize, usize)>,
}

impl Cursor {
    pub fn collapsed(row: usize, col: usize) -> Self {
        Cursor {
            row,
            col,
            anchor: None,
        }
    }
}

/// One replace-edit used by the multi-cursor engine.
struct CursorEdit {
    index: usize,
    start: (usize, usize),
    end: (usize, usize),
    insert: String,
    /// Flat characters from `start` to the cursor after the edit.
    cursor_offset: usize,
}

/// The command prompt (minibuffer) used to run DScript commands.
pub struct Prompt {
    /// The text being edited.
    pub input: String,
    /// Cursor position within `input`, in characters.
    pub cursor: usize,
    /// Last execution error, shown inline until the user edits the input.
    pub error: Option<String>,
    /// Position while browsing command history; `None` means a fresh line.
    pub history_index: Option<usize>,
    /// Line stashed while browsing history, restored when returning to the end.
    pub history_stash: Option<String>,
}

impl Prompt {
    pub fn new() -> Self {
        Prompt {
            input: String::new(),
            cursor: 0,
            error: None,
            history_index: None,
            history_stash: None,
        }
    }

    /// Stop browsing history after the user edits the line.
    pub fn stop_history(&mut self) {
        self.history_index = None;
        self.history_stash = None;
    }

    pub fn insert_char(&mut self, c: char) {
        self.stop_history();
        let byte = char_to_byte(&self.input, self.cursor);
        self.input.insert(byte, c);
        self.cursor += 1;
    }

    pub fn backspace(&mut self) {
        self.stop_history();
        if self.cursor > 0 {
            let start = char_to_byte(&self.input, self.cursor - 1);
            let end = char_to_byte(&self.input, self.cursor);
            self.input.replace_range(start..end, "");
            self.cursor -= 1;
        }
    }

    pub fn delete(&mut self) {
        self.stop_history();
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
        self.stop_history();
        self.input.clear();
        self.cursor = 0;
    }
}

/// The editor's mutable model and view state.
pub struct Core {
    pub buffer: Buffer,
    /// First visible *display* row (folds are accounted for).
    pub scroll: usize,
    /// First visible column (horizontal scroll offset).
    pub hscroll: usize,
    /// Current status-line message, if any.
    pub status: Option<Status>,
    /// Active command prompt, if the user is entering a DScript command.
    pub prompt: Option<Prompt>,
    /// Previously executed DScript commands from the prompt.
    pub prompt_history: Vec<String>,
    /// Editor options set via DScript (`set <name> <value>`).
    pub options: HashMap<String, String>,
    /// DScript variables (persist across prompt invocations and `.daorc`).
    pub vars: HashMap<String, String>,
    /// All cursors. Index 0 is the primary cursor (mirrored by `buffer.row/col`).
    pub cursors: Vec<Cursor>,
    /// System clipboard (with an in-process fallback).
    pub clipboard: Clipboard,
    /// Undo/redo history.
    pub history: History,
    /// Find & replace state.
    pub search: SearchState,
    /// Code folding state.
    pub folding: Folding,
    /// Plugin-managed windows.
    pub windows: WindowManager,
    /// Documents owned by editor windows, keyed by window id. The focused
    /// document is loaded into the fields above and is not present here.
    pub(crate) window_documents: HashMap<u32, Document>,
    /// Saved root document while an editor window is focused.
    pub(crate) root_document: Option<Document>,
    /// Window id whose document is currently loaded above; `None` means root.
    pub(crate) current_document: Option<u32>,
    /// Drawable width/height of the current document (window content or root).
    pub(crate) view_width: u16,
    pub(crate) view_height: u16,
    /// Editor windows waiting for their built-in plugin callbacks to be attached.
    pub(crate) pending_editor_windows: Vec<u32>,
    /// Windows waiting for their plugin `on_close` callback before removal.
    pub(crate) pending_window_closes: Vec<u32>,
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
        options.insert("folding".to_string(), "off".to_string());
        options.insert("list".to_string(), "off".to_string());
        let saved_lines = buffer.snapshot_lines();
        Core {
            buffer,
            scroll: 0,
            hscroll: 0,
            status: None,
            prompt: None,
            prompt_history: Vec::new(),
            options,
            vars: HashMap::new(),
            cursors: vec![Cursor::collapsed(0, 0)],
            clipboard: Clipboard::new(),
            history: History::new(saved_lines),
            search: SearchState::default(),
            folding: Folding::new(),
            windows: WindowManager::new(),
            window_documents: HashMap::new(),
            root_document: None,
            current_document: None,
            view_width: 80,
            view_height: 23,
            pending_editor_windows: Vec::new(),
            pending_window_closes: Vec::new(),
            quit_armed: false,
            should_quit: false,
            width: 80,
            height: 24,
        }
    }

    // --- Document contexts ----------------------------------------------

    /// Move the current document fields into their stored slot.
    fn save_current_document(&mut self) {
        let document = self.take_document();
        match self.current_document {
            None => self.root_document = Some(document),
            Some(id) => {
                if self.window(id).is_some() {
                    self.window_documents.insert(id, document);
                }
            }
        }
    }

    fn take_document(&mut self) -> Document {
        let document = Document {
            buffer: std::mem::replace(&mut self.buffer, Buffer::empty()),
            scroll: self.scroll,
            hscroll: self.hscroll,
            status: self.status.take(),
            cursors: std::mem::take(&mut self.cursors),
            history: std::mem::replace(&mut self.history, History::new(Vec::new())),
            search: std::mem::take(&mut self.search),
            folding: std::mem::replace(&mut self.folding, Folding::new()),
        };
        self.scroll = 0;
        self.hscroll = 0;
        document
    }

    fn apply_document(&mut self, document: Document) {
        self.buffer = document.buffer;
        self.scroll = document.scroll;
        self.hscroll = document.hscroll;
        self.status = document.status;
        self.cursors = document.cursors;
        self.history = document.history;
        self.search = document.search;
        self.folding = document.folding;
        self.sync_primary();
    }

    /// Switch the editable fields to the root document (`None`) or a window
    /// document. Focus metadata is intentionally separate so plugin callbacks
    /// can control exactly when the context changes.
    pub fn switch_document(&mut self, target: Option<u32>) {
        let target = match target {
            Some(id) if self.window_has_document(id) => Some(id),
            Some(_) => None,
            None => None,
        };
        if target == self.current_document {
            self.update_view_size();
            return;
        }
        self.save_current_document();
        let document = match target {
            None => self.root_document.take().unwrap_or_else(Document::empty),
            Some(id) => self
                .window_documents
                .remove(&id)
                .unwrap_or_else(Document::empty),
        };
        self.apply_document(document);
        self.current_document = target;
        self.update_view_size();
    }

    /// Load the document for the currently focused editor window, or the root
    /// document when no editor window is focused.
    pub fn sync_to_focus(&mut self) {
        let target = self
            .focused_window_id()
            .filter(|id| self.window_has_document(*id));
        self.switch_document(target);
    }

    pub fn window_has_document(&self, id: u32) -> bool {
        self.current_document == Some(id) || self.window_documents.contains_key(&id)
    }

    pub fn document_buffer(&self, id: u32) -> Option<&Buffer> {
        if self.current_document == Some(id) {
            Some(&self.buffer)
        } else {
            self.window_documents.get(&id).map(|doc| &doc.buffer)
        }
    }

    /// Buffer for any pane: `None` is the root editor.
    pub fn pane_buffer(&self, pane: Option<u32>) -> Option<&Buffer> {
        match pane {
            None => {
                if self.current_document.is_none() {
                    Some(&self.buffer)
                } else {
                    self.root_document.as_ref().map(|doc| &doc.buffer)
                }
            }
            Some(id) => self.document_buffer(id),
        }
    }

    pub fn window_dirty(&self, id: u32) -> bool {
        self.document_buffer(id).is_some_and(|buffer| buffer.dirty)
    }

    pub fn window_display_title(&self, id: u32) -> Option<String> {
        self.pane_display_title(Some(id))
    }

    pub fn pane_display_title(&self, pane: Option<u32>) -> Option<String> {
        let buffer = self.pane_buffer(pane)?;
        let name = buffer_name(buffer);
        Some(if buffer.dirty {
            format!("{name} ●")
        } else {
            name
        })
    }

    pub(crate) fn update_view_size(&mut self) {
        let root = self.root_content_rect();
        let (width, height) = match self.current_document {
            Some(id) => self
                .pane_content_rect(Some(id))
                .map(|content| (content.width, content.height))
                .unwrap_or((root.width, root.height)),
            None => (root.width, root.height),
        };
        self.view_width = width;
        self.view_height = height;
    }

    /// Create a new tiled editor window with its own document and return its id.
    pub fn open_editor_window(
        &mut self,
        buffer: Buffer,
        direction: SplitDirection,
        before: bool,
    ) -> u32 {
        let title = buffer_name(&buffer);
        let id = self.create_window(title, direction, before);
        let mut document = Document::new(buffer);
        document.folding.enabled = self.folding.enabled;
        self.window_documents.insert(id, document);
        self.pending_editor_windows.push(id);
        id
    }

    pub fn take_pending_editor_windows(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.pending_editor_windows)
    }

    /// Ask the application to run a window's `on_close` callback and remove it.
    pub fn request_close_window(&mut self, id: u32) {
        if !self.pending_window_closes.contains(&id) {
            self.pending_window_closes.push(id);
        }
    }

    pub fn take_pending_window_closes(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.pending_window_closes)
    }

    pub fn find_editor_window(&self, path: &str) -> Option<u32> {
        if self.current_document.is_some() && self.buffer.path.as_deref() == Some(path) {
            return self.current_document;
        }
        self.window_documents
            .iter()
            .find(|(_, doc)| doc.buffer.path.as_deref() == Some(path))
            .map(|(id, _)| *id)
    }

    pub fn current_document_id(&self) -> Option<u32> {
        self.current_document
    }

    pub fn root_path(&self) -> Option<&str> {
        if self.current_document.is_none() {
            self.buffer.path.as_deref()
        } else {
            self.root_document
                .as_ref()
                .and_then(|doc| doc.buffer.path.as_deref())
        }
    }

    /// Whether any document (root or window) has unsaved changes.
    pub fn any_dirty(&self) -> bool {
        if self.buffer.dirty {
            return true;
        }
        if self
            .root_document
            .as_ref()
            .is_some_and(|doc| doc.buffer.dirty)
        {
            return true;
        }
        self.window_documents.values().any(|doc| doc.buffer.dirty)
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
            Some(value) => parse_bool(value, default),
            None => default,
        }
    }

    /// Set an option, applying side effects (e.g. enabling folding).
    pub fn set_option(&mut self, key: &str, value: &str) {
        if key == "folding" {
            self.set_folding_enabled(parse_bool(value, false));
        }
        self.options.insert(key.to_string(), value.to_string());
    }

    /// Record the current terminal size.
    pub fn set_geometry(&mut self, width: u16, height: u16) {
        self.width = width;
        self.height = height;
        self.clamp_windows();
        self.update_view_size();
    }

    /// Rows available for the active document's text area.
    pub fn text_height(&self) -> usize {
        self.view_height as usize
    }

    // --- Cursor helpers --------------------------------------------------

    fn clamp_cursor(&self, row: i64, col: i64) -> (usize, usize) {
        let max_row = self.buffer.line_count().saturating_sub(1);
        let row = row.clamp(0, max_row as i64) as usize;
        let col = col.clamp(0, self.buffer.line_len(row) as i64) as usize;
        (row, col)
    }

    pub(crate) fn sync_primary(&mut self) {
        if let Some(c) = self.cursors.first().copied() {
            let (row, col) = self.clamp_cursor(c.row as i64, c.col as i64);
            self.cursors[0].row = row;
            self.cursors[0].col = col;
            self.buffer.row = row;
            self.buffer.col = col;
        }
    }

    pub(crate) fn dedupe_cursors(&mut self) {
        let old = std::mem::take(&mut self.cursors);
        let mut unique: Vec<Cursor> = Vec::new();
        for c in old {
            let (row, col) = self.clamp_cursor(c.row as i64, c.col as i64);
            let anchor = c
                .anchor
                .map(|(r, col)| self.clamp_cursor(r as i64, col as i64));
            let c = Cursor { row, col, anchor };
            if !unique.iter().any(|u| u.row == c.row && u.col == c.col) {
                unique.push(c);
            }
        }
        if unique.is_empty() {
            unique.push(Cursor::collapsed(self.buffer.row, self.buffer.col));
        }
        self.cursors = unique;
    }

    pub fn cursor_count(&self) -> usize {
        self.cursors.len()
    }

    #[allow(dead_code)] // exposed for plugins/future use
    pub fn cursors(&self) -> &[Cursor] {
        &self.cursors
    }

    /// The normalized range of a cursor's selection, if it has one.
    fn range_of(&self, c: &Cursor) -> Option<((usize, usize), (usize, usize))> {
        let (cr, cc) = self.clamp_cursor(c.row as i64, c.col as i64);
        let (ar, ac) = c.anchor?;
        let (ar, ac) = self.clamp_cursor(ar as i64, ac as i64);
        let pos = (cr, cc);
        let anchor = (ar, ac);
        if pos == anchor {
            None
        } else if anchor < pos {
            Some((anchor, pos))
        } else {
            Some((pos, anchor))
        }
    }

    fn text_in_range(&self, start: (usize, usize), end: (usize, usize)) -> String {
        let ((r1, c1), (r2, c2)) = (start, end);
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
        out
    }

    // --- Selection (primary cursor) --------------------------------------

    /// The primary cursor's normalized selection, if any.
    pub fn selection_range(&self) -> Option<((usize, usize), (usize, usize))> {
        self.cursors.first().and_then(|c| self.range_of(c))
    }

    pub fn has_selection(&self) -> bool {
        self.selection_range().is_some()
    }

    #[allow(dead_code)] // convenient for plugins and future callers
    pub fn any_selection(&self) -> bool {
        self.cursors.iter().any(|c| self.range_of(c).is_some())
    }

    pub fn clear_selection(&mut self) {
        for c in &mut self.cursors {
            c.anchor = None;
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection_range()?;
        Some(self.text_in_range(start, end))
    }

    /// All selections, in document order.
    pub fn selected_texts(&self) -> Vec<String> {
        let mut items: Vec<((usize, usize), String)> = Vec::new();
        for c in &self.cursors {
            if let Some((start, end)) = self.range_of(c) {
                items.push((start, self.text_in_range(start, end)));
            }
        }
        items.sort_by_key(|(start, _)| *start);
        items.into_iter().map(|(_, text)| text).collect()
    }

    /// Delete every cursor's selection. Returns whether anything was deleted.
    #[allow(dead_code)] // kept as the single-selection convenience API
    pub fn delete_selection(&mut self) -> bool {
        self.delete_all_selections()
    }

    fn delete_all_selections(&mut self) -> bool {
        let mut edits = Vec::new();
        for (index, cur) in self.cursors.iter().enumerate() {
            if let Some((start, end)) = self.range_of(cur) {
                edits.push(CursorEdit {
                    index,
                    start,
                    end,
                    insert: String::new(),
                    cursor_offset: 0,
                });
            }
        }
        if edits.is_empty() {
            return false;
        }
        self.apply_edits(edits);
        true
    }

    // --- Setting cursors -------------------------------------------------

    /// Move to a single cursor, clamped to the buffer.
    pub fn set_cursor(&mut self, row: i64, col: i64) {
        self.break_undo_group();
        let (row, col) = self.clamp_cursor(row, col);
        self.cursors = vec![Cursor::collapsed(row, col)];
        self.sync_primary();
    }

    /// Move the primary cursor without collapsing other cursors or its anchor.
    pub fn move_cursor(&mut self, row: i64, col: i64) {
        self.break_undo_group();
        let (row, col) = self.clamp_cursor(row, col);
        if let Some(c) = self.cursors.first_mut() {
            c.row = row;
            c.col = col;
        }
        self.sync_primary();
    }

    /// Add a collapsed cursor and make it primary.
    pub fn add_cursor(&mut self, row: i64, col: i64) {
        self.break_undo_group();
        let (row, col) = self.clamp_cursor(row, col);
        self.cursors.insert(0, Cursor::collapsed(row, col));
        self.dedupe_cursors();
        self.sync_primary();
    }

    /// Add a cursor with a selection and make it primary.
    pub fn add_cursor_with_selection(&mut self, sr: i64, sc: i64, er: i64, ec: i64) {
        self.break_undo_group();
        let (sr, sc) = self.clamp_cursor(sr, sc);
        let (er, ec) = self.clamp_cursor(er, ec);
        self.cursors.insert(
            0,
            Cursor {
                row: er,
                col: ec,
                anchor: Some((sr, sc)),
            },
        );
        self.dedupe_cursors();
        self.sync_primary();
    }

    /// Collapse to the primary cursor. Returns whether any were removed.
    pub fn collapse_cursors(&mut self) -> bool {
        if self.cursors.len() <= 1 {
            return false;
        }
        self.cursors.truncate(1);
        self.sync_primary();
        true
    }

    /// Select the next occurrence of the current word/selection (Ctrl+D).
    pub fn select_next_occurrence(&mut self) -> bool {
        self.break_undo_group();

        if !self.has_selection() {
            let row = self.buffer.row;
            let col = self.buffer.col;
            self.select_word(row as i64, col as i64);
            return self.has_selection();
        }

        let needle = match self.selected_text() {
            Some(text) if !text.is_empty() => text,
            _ => return false,
        };

        let mut max_end = (0usize, 0usize);
        for c in &self.cursors {
            let end = self
                .range_of(c)
                .map(|(_, end)| end)
                .unwrap_or((c.row, c.col));
            if end > max_end {
                max_end = end;
            }
        }

        let next = crate::search::find_matches(self.buffer.lines(), &needle)
            .into_iter()
            .find(|m| (m.row, m.col) > max_end);

        match next {
            Some(m) => {
                self.add_cursor_with_selection(
                    m.row as i64,
                    m.col as i64,
                    m.row as i64,
                    (m.col + m.len) as i64,
                );
                true
            }
            None => false,
        }
    }

    /// Select the entire buffer.
    pub fn select_all(&mut self) {
        self.break_undo_group();
        let last = self.buffer.line_count().saturating_sub(1);
        let col = self.buffer.line_len(last);
        self.cursors = vec![Cursor {
            row: last,
            col,
            anchor: Some((0, 0)),
        }];
        self.sync_primary();
    }

    /// Set the primary cursor's selection anchor.
    pub fn set_anchor(&mut self, row: i64, col: i64) {
        self.break_undo_group();
        let (row, col) = self.clamp_cursor(row, col);
        if let Some(c) = self.cursors.first_mut() {
            c.anchor = Some((row, col));
        }
        self.sync_primary();
    }

    /// Replace everything with a single explicit selection.
    pub fn set_selection(&mut self, sr: i64, sc: i64, er: i64, ec: i64) {
        self.break_undo_group();
        let (sr, sc) = self.clamp_cursor(sr, sc);
        let (er, ec) = self.clamp_cursor(er, ec);
        self.cursors = vec![Cursor {
            row: er,
            col: ec,
            anchor: Some((sr, sc)),
        }];
        self.sync_primary();
    }

    /// Select the word around a position (double-click / Ctrl+D first press).
    pub fn select_word(&mut self, row: i64, col: i64) {
        self.break_undo_group();
        let (row, col) = self.clamp_cursor(row, col);
        let len = self.buffer.line_len(row);
        if len == 0 {
            self.cursors = vec![Cursor {
                row,
                col: 0,
                anchor: Some((row, 0)),
            }];
            self.sync_primary();
            return;
        }

        let col = col.min(len - 1);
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

        self.cursors = vec![Cursor {
            row,
            col: end,
            anchor: Some((row, start)),
        }];
        self.sync_primary();
    }

    /// Select a whole line, including its trailing newline when possible.
    pub fn select_line(&mut self, row: i64) {
        self.break_undo_group();
        let (row, _) = self.clamp_cursor(row, 0);
        let (end_row, end_col) = if row + 1 < self.buffer.line_count() {
            (row + 1, 0)
        } else {
            (row, self.buffer.line_len(row))
        };
        self.cursors = vec![Cursor {
            row: end_row,
            col: end_col,
            anchor: Some((row, 0)),
        }];
        self.sync_primary();
    }

    // --- Clipboard -------------------------------------------------------

    /// Copy all selections (or the current line) to the clipboard.
    pub fn copy(&mut self) -> Option<String> {
        let texts = self.selected_texts();
        let text = if texts.is_empty() {
            let mut line = self.buffer.line_or_empty(self.buffer.row).to_string();
            line.push('\n');
            line
        } else {
            texts.join("\n")
        };
        self.clipboard.set(&text);
        Some(text)
    }

    /// Cut all selections (or the current line).
    pub fn cut(&mut self) -> Option<String> {
        let texts = self.selected_texts();
        if texts.is_empty() {
            self.collapse_cursors();
            self.select_line(self.buffer.row as i64);
            let text = self.selected_text()?;
            self.clipboard.set(&text);
            self.begin_external_edit();
            self.delete_all_selections();
            self.finish_multi_edit();
            return Some(text);
        }

        let text = texts.join("\n");
        self.clipboard.set(&text);
        self.begin_external_edit();
        self.delete_all_selections();
        self.finish_multi_edit();
        Some(text)
    }

    /// Paste the clipboard at every cursor, replacing selections.
    pub fn paste(&mut self) -> bool {
        let Some(text) = self.clipboard.get() else {
            return false;
        };
        self.insert_text(&text);
        true
    }

    /// Insert text at every cursor as one undo group.
    pub fn insert_text(&mut self, text: &str) {
        let mut edits = Vec::with_capacity(self.cursors.len());
        for (index, cur) in self.cursors.iter().enumerate() {
            let (start, end) = self
                .range_of(cur)
                .unwrap_or(((cur.row, cur.col), (cur.row, cur.col)));
            edits.push(CursorEdit {
                index,
                start,
                end,
                insert: text.to_string(),
                cursor_offset: text.chars().count(),
            });
        }

        let no_change = text.is_empty() && self.cursors.iter().all(|c| self.range_of(c).is_none());
        if no_change {
            return;
        }
        self.begin_external_edit();
        self.apply_edits(edits);
    }

    // --- Core-owned commands ---------------------------------------------

    /// Handle Ctrl+Q: quit, or arm a confirmation if there are unsaved changes.
    pub fn handle_quit(&mut self) {
        if self.any_dirty() && !self.quit_armed {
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

    /// Save every dirty document. Returns `(saved_count, errors)`.
    pub fn save_all(&mut self) -> (usize, Vec<String>) {
        let mut saved = 0;
        let mut errors = Vec::new();
        if save_document(&mut self.buffer, &mut self.history, &mut errors) {
            saved += 1;
        }
        if let Some(document) = self.root_document.as_mut() {
            if save_document(&mut document.buffer, &mut document.history, &mut errors) {
                saved += 1;
            }
        }
        for document in self.window_documents.values_mut() {
            if save_document(&mut document.buffer, &mut document.history, &mut errors) {
                saved += 1;
            }
        }
        (saved, errors)
    }

    // --- Multi-cursor editing -------------------------------------------

    fn finish_multi_edit(&mut self) {
        self.dedupe_cursors();
        self.sync_primary();
        self.invalidate_folds();
        self.refresh_search();
    }

    fn flat_offset(&self, pos: (usize, usize)) -> usize {
        let (row, col) = pos;
        let row = row.min(self.buffer.line_count().saturating_sub(1));
        let mut offset = 0;
        for r in 0..row {
            offset += self.buffer.line_len(r) + 1;
        }
        offset + col.min(self.buffer.line_len(row))
    }

    fn position_at_flat(&self, flat: usize) -> (usize, usize) {
        let mut remaining = flat;
        let count = self.buffer.line_count();
        for row in 0..count {
            let len = self.buffer.line_len(row);
            if remaining <= len {
                return (row, remaining);
            }
            remaining -= len + 1;
        }
        let last = count.saturating_sub(1);
        (last, self.buffer.line_len(last))
    }

    /// Apply one replace-edit per cursor, from the end of the document
    /// backwards, then recompute every cursor position. This keeps
    /// multi-cursor edits correct even when selections span lines.
    fn apply_edits(&mut self, mut edits: Vec<CursorEdit>) {
        if edits.is_empty() {
            return;
        }
        edits.sort_by(|a, b| (b.start, b.end).cmp(&(a.start, a.end)));

        let mut final_flat: Vec<i64> = vec![0; self.cursors.len()];
        let mut applied: Vec<usize> = Vec::with_capacity(edits.len());

        for edit in edits {
            let start_flat = self.flat_offset(edit.start) as i64;
            let end_flat = self.flat_offset(edit.end) as i64;
            let deleted = end_flat - start_flat;

            if deleted > 0 {
                self.buffer.delete_range(edit.start, edit.end);
            }
            if !edit.insert.is_empty() {
                self.buffer.row = edit.start.0;
                self.buffer.col = edit.start.1;
                self.buffer.insert_str(&edit.insert);
            }

            let inserted = edit.insert.chars().count() as i64;
            let delta = inserted - deleted;
            final_flat[edit.index] = start_flat + edit.cursor_offset as i64;
            for &index in &applied {
                final_flat[index] += delta;
            }
            applied.push(edit.index);
        }

        for (index, flat) in final_flat.iter().enumerate() {
            let (row, col) = self.position_at_flat((*flat).max(0) as usize);
            self.cursors[index] = Cursor::collapsed(row, col);
        }
        self.finish_multi_edit();
    }

    /// Type one character at every cursor.
    pub fn edit_insert_char(&mut self, c: char) {
        self.status = None;
        let auto_close = self.option_bool("auto_close", true);
        let mut edits = Vec::with_capacity(self.cursors.len());

        for (index, cur) in self.cursors.iter().enumerate() {
            let selection = self.range_of(cur);
            let (start, end) = selection.unwrap_or(((cur.row, cur.col), (cur.row, cur.col)));
            let type_over = auto_close && selection.is_none() && {
                let next = self.buffer.char_at(cur.row, cur.col);
                if let Some(close) = closing_pair(c) {
                    c == close && next == Some(close)
                } else {
                    matches!(c, ')' | ']' | '}') && next == Some(c)
                }
            };

            let insert = if type_over {
                String::new()
            } else if auto_close {
                match closing_pair(c) {
                    Some(close) => format!("{c}{close}"),
                    None => c.to_string(),
                }
            } else {
                c.to_string()
            };

            edits.push(CursorEdit {
                index,
                start,
                end,
                insert,
                cursor_offset: 1,
            });
        }

        let type_over_only = edits
            .iter()
            .all(|e| e.insert.is_empty() && e.start == e.end);
        if !type_over_only {
            self.begin_edit(EditKind::Insert(char_class(c)));
        }
        self.apply_edits(edits);
    }

    /// Insert a newline (with auto-indent) at every cursor.
    pub fn edit_newline(&mut self) {
        self.status = None;
        let auto_indent = self.option_bool("auto_indent", true);
        let mut edits = Vec::with_capacity(self.cursors.len());

        for (index, cur) in self.cursors.iter().enumerate() {
            let (start, end) = self
                .range_of(cur)
                .unwrap_or(((cur.row, cur.col), (cur.row, cur.col)));
            let indent = if auto_indent {
                self.buffer
                    .line_or_empty(start.0)
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect::<String>()
            } else {
                String::new()
            };
            let insert = format!("\n{indent}");
            let cursor_offset = insert.chars().count();
            edits.push(CursorEdit {
                index,
                start,
                end,
                insert,
                cursor_offset,
            });
        }

        self.begin_edit(EditKind::Other);
        self.apply_edits(edits);
    }

    /// Backspace at every cursor.
    pub fn edit_backspace(&mut self) {
        self.status = None;
        let auto_close = self.option_bool("auto_close", true);
        let mut edits = Vec::new();

        for (index, cur) in self.cursors.iter().enumerate() {
            if let Some((start, end)) = self.range_of(cur) {
                edits.push(CursorEdit {
                    index,
                    start,
                    end,
                    insert: String::new(),
                    cursor_offset: 0,
                });
                continue;
            }

            if cur.row == 0 && cur.col == 0 {
                continue;
            }

            if auto_close && cur.col > 0 {
                let before = self.buffer.char_at(cur.row, cur.col - 1);
                let at = self.buffer.char_at(cur.row, cur.col);
                if let (Some(open), Some(close)) = (before, at) {
                    if closing_pair(open) == Some(close) {
                        edits.push(CursorEdit {
                            index,
                            start: (cur.row, cur.col - 1),
                            end: (cur.row, cur.col + 1),
                            insert: String::new(),
                            cursor_offset: 0,
                        });
                        continue;
                    }
                }
            }

            let (start, end) = if cur.col > 0 {
                ((cur.row, cur.col - 1), (cur.row, cur.col))
            } else {
                (
                    (cur.row - 1, self.buffer.line_len(cur.row - 1)),
                    (cur.row, 0),
                )
            };
            edits.push(CursorEdit {
                index,
                start,
                end,
                insert: String::new(),
                cursor_offset: 0,
            });
        }

        if edits.is_empty() {
            return;
        }
        self.begin_edit(EditKind::Backspace);
        self.apply_edits(edits);
    }

    /// Delete at every cursor.
    pub fn edit_delete(&mut self) {
        self.status = None;
        let auto_close = self.option_bool("auto_close", true);
        let mut edits = Vec::new();

        for (index, cur) in self.cursors.iter().enumerate() {
            if let Some((start, end)) = self.range_of(cur) {
                edits.push(CursorEdit {
                    index,
                    start,
                    end,
                    insert: String::new(),
                    cursor_offset: 0,
                });
                continue;
            }

            let len = self.buffer.line_len(cur.row);
            if auto_close {
                let at = self.buffer.char_at(cur.row, cur.col);
                let next = self.buffer.char_at(cur.row, cur.col + 1);
                if let (Some(open), Some(close)) = (at, next) {
                    if closing_pair(open) == Some(close) {
                        edits.push(CursorEdit {
                            index,
                            start: (cur.row, cur.col),
                            end: (cur.row, cur.col + 2),
                            insert: String::new(),
                            cursor_offset: 0,
                        });
                        continue;
                    }
                }
            }

            if cur.col < len {
                edits.push(CursorEdit {
                    index,
                    start: (cur.row, cur.col),
                    end: (cur.row, cur.col + 1),
                    insert: String::new(),
                    cursor_offset: 0,
                });
            } else if cur.row + 1 < self.buffer.line_count() {
                edits.push(CursorEdit {
                    index,
                    start: (cur.row, cur.col),
                    end: (cur.row + 1, 0),
                    insert: String::new(),
                    cursor_offset: 0,
                });
            }
        }

        if edits.is_empty() {
            return;
        }
        self.begin_edit(EditKind::Delete);
        self.apply_edits(edits);
    }

    /// Insert indentation at every cursor.
    pub fn edit_tab(&mut self) {
        self.status = None;
        let insert = "\t";
        let cursor_offset = 1;
        let mut edits = Vec::with_capacity(self.cursors.len());

        for (index, cur) in self.cursors.iter().enumerate() {
            let (start, end) = self
                .range_of(cur)
                .unwrap_or(((cur.row, cur.col), (cur.row, cur.col)));
            edits.push(CursorEdit {
                index,
                start,
                end,
                insert: insert.to_string(),
                cursor_offset,
            });
        }

        self.begin_edit(EditKind::Insert(0));
        self.apply_edits(edits);
    }

    // --- Line operations -------------------------------------------------

    /// The line block covered by the primary selection, or the current line.
    fn primary_line_block(&self) -> (usize, usize) {
        if let Some(((sr, _), (er, ec))) = self.selection_range() {
            let mut end = er;
            if ec == 0 && er > sr {
                end -= 1;
            }
            (sr, end)
        } else {
            (self.buffer.row, self.buffer.row)
        }
    }

    /// Duplicate the current line(s) below (Ctrl+Shift+D).
    pub fn duplicate_line(&mut self) -> bool {
        self.collapse_cursors();
        let (start, end) = self.primary_line_block();
        let lines: Vec<String> = (start..=end)
            .map(|row| self.buffer.line_or_empty(row).to_string())
            .collect();
        let count = lines.len();

        self.begin_external_edit();
        for (offset, line) in lines.into_iter().enumerate() {
            self.buffer.insert_line_at(end + 1 + offset, line);
        }
        let target = end + 1;
        let col = self.buffer.col.min(self.buffer.line_len(target));
        self.cursors = vec![Cursor::collapsed(target, col)];
        self.sync_primary();
        self.finish_multi_edit();
        let _ = count;
        true
    }

    /// Move the current line block up (Alt+Up).
    pub fn move_lines_up(&mut self) -> bool {
        self.collapse_cursors();
        let (start, end) = self.primary_line_block();
        if start == 0 {
            return false;
        }
        self.begin_external_edit();
        if let Some(line) = self.buffer.remove_line(start - 1) {
            self.buffer.insert_line_at(end, line);
            self.shift_cursor_rows(-1);
        }
        self.finish_multi_edit();
        true
    }

    /// Move the current line block down (Alt+Down).
    pub fn move_lines_down(&mut self) -> bool {
        self.collapse_cursors();
        let (start, end) = self.primary_line_block();
        if end + 1 >= self.buffer.line_count() {
            return false;
        }
        self.begin_external_edit();
        if let Some(line) = self.buffer.remove_line(end + 1) {
            self.buffer.insert_line_at(start, line);
            self.shift_cursor_rows(1);
        }
        self.finish_multi_edit();
        true
    }

    fn shift_cursor_rows(&mut self, delta: i32) {
        for c in &mut self.cursors {
            c.row = shift_row(c.row, delta);
            if let Some((r, col)) = c.anchor {
                c.anchor = Some((shift_row(r, delta), col));
            }
        }
    }

    // --- Navigation ------------------------------------------------------

    fn move_one(
        &self,
        row: usize,
        col: usize,
        code: KeyCode,
        ctrl: bool,
        page: usize,
    ) -> (usize, usize) {
        let last = self.buffer.line_count().saturating_sub(1);
        match code {
            KeyCode::Left if ctrl => self.word_or_bracket_left(row, col),
            KeyCode::Right if ctrl => self.word_or_bracket_right(row, col),
            KeyCode::Left => {
                if col > 0 {
                    (row, col - 1)
                } else if row > 0 {
                    (row - 1, self.buffer.line_len(row - 1))
                } else {
                    (row, col)
                }
            }
            KeyCode::Right => {
                let len = self.buffer.line_len(row);
                if col < len {
                    (row, col + 1)
                } else if row < last {
                    (row + 1, 0)
                } else {
                    (row, col)
                }
            }
            KeyCode::Up => {
                if row > 0 {
                    let r = row - 1;
                    (r, col.min(self.buffer.line_len(r)))
                } else {
                    (row, col)
                }
            }
            KeyCode::Down => {
                if row < last {
                    let r = row + 1;
                    (r, col.min(self.buffer.line_len(r)))
                } else {
                    (row, col)
                }
            }
            KeyCode::Home if ctrl => (0, col.min(self.buffer.line_len(0))),
            KeyCode::End if ctrl => (last, col.min(self.buffer.line_len(last))),
            KeyCode::Home => (row, 0),
            KeyCode::End => (row, self.buffer.line_len(row)),
            KeyCode::PageUp => {
                let r = row.saturating_sub(page);
                (r, col.min(self.buffer.line_len(r)))
            }
            KeyCode::PageDown => {
                let r = (row + page).min(last);
                (r, col.min(self.buffer.line_len(r)))
            }
            _ => (row, col),
        }
    }

    /// All buffer characters with `\n` between lines.
    fn buffer_chars(&self) -> Vec<char> {
        let mut chars = Vec::new();
        for (index, line) in self.buffer.lines().iter().enumerate() {
            if index > 0 {
                chars.push('\n');
            }
            chars.extend(line.chars());
        }
        chars
    }

    fn word_or_bracket_right(&self, row: usize, col: usize) -> (usize, usize) {
        self.matching_bracket(row, col, true)
            .unwrap_or_else(|| self.next_word(row, col))
    }

    fn word_or_bracket_left(&self, row: usize, col: usize) -> (usize, usize) {
        self.matching_bracket(row, col, false)
            .unwrap_or_else(|| self.previous_word(row, col))
    }

    fn next_word(&self, row: usize, col: usize) -> (usize, usize) {
        let chars = self.buffer_chars();
        if chars.is_empty() {
            return (row, col);
        }
        let start = self.flat_offset((row, col)).min(chars.len() - 1);
        for index in start + 1..chars.len() {
            if is_word_boundary(chars[index - 1], chars[index]) {
                return self.position_at_flat(index);
            }
        }
        let last = chars.len() - 1;
        self.position_at_flat(last)
    }

    fn previous_word(&self, row: usize, col: usize) -> (usize, usize) {
        let chars = self.buffer_chars();
        if chars.is_empty() {
            return (row, col);
        }
        let start = self.flat_offset((row, col)).min(chars.len() - 1);
        for index in (1..start).rev() {
            if is_word_boundary(chars[index - 1], chars[index]) {
                return self.position_at_flat(index);
            }
        }
        (0, 0)
    }

    /// Match the bracket at (or just before) the cursor. Only jumps when the
    /// cursor is actually on a bracket.
    fn matching_bracket(&self, row: usize, col: usize, forward: bool) -> Option<(usize, usize)> {
        let chars = self.buffer_chars();
        if chars.is_empty() {
            return None;
        }
        let flat = self.flat_offset((row, col)).min(chars.len() - 1);

        if forward {
            let open = chars[flat];
            if !is_open_bracket(open) {
                return None;
            }
            let close = matching_close(open)?;
            let mut depth = 0;
            for index in flat..chars.len() {
                if chars[index] == open {
                    depth += 1;
                } else if chars[index] == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some(self.position_at_flat(index));
                    }
                }
            }
            None
        } else {
            let index = if flat > 0 && is_close_bracket(chars[flat - 1]) {
                flat - 1
            } else if is_close_bracket(chars[flat]) {
                flat
            } else {
                return None;
            };
            let close = chars[index];
            let open = matching_open(close)?;
            let mut depth = 0;
            for index in (0..=index).rev() {
                if chars[index] == close {
                    depth += 1;
                } else if chars[index] == open {
                    depth -= 1;
                    if depth == 0 {
                        return Some(self.position_at_flat(index));
                    }
                }
            }
            None
        }
    }

    /// Move every cursor (collapsing selections).
    pub fn move_cursors(&mut self, code: KeyCode, ctrl: bool) {
        self.clear_selection();
        self.break_undo_group();
        let page = self.text_height().max(1);
        let mut moved = Vec::with_capacity(self.cursors.len());
        for c in &self.cursors {
            let (row, col) = self.move_one(c.row, c.col, code, ctrl, page);
            moved.push(Cursor::collapsed(row, col));
        }
        self.cursors = moved;
        self.dedupe_cursors();
        self.sync_primary();
        self.ensure_cursor_visible();
    }

    // --- Default editing behaviour ---------------------------------------

    /// Apply a key event to the buffer. Plugins get a chance to consume keys
    /// before this runs; if none do, this default modeless editing applies.
    pub fn handle_default(&mut self, key: &KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        match key.code {
            KeyCode::Char(c) if !ctrl => self.edit_insert_char(c),
            KeyCode::Enter => self.edit_newline(),
            KeyCode::Backspace => self.edit_backspace(),
            KeyCode::Delete => self.edit_delete(),
            KeyCode::Tab => self.edit_tab(),

            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::PageUp
            | KeyCode::PageDown => self.move_cursors(key.code, ctrl),

            _ => {}
        }
    }

    /// Keep the primary cursor visible, accounting for folds.
    pub fn ensure_cursor_visible(&mut self) {
        self.unfold_for_cursor();
        let view_height = self.text_height();
        if view_height > 0 {
            let display = self.display_row_of(self.buffer.row).unwrap_or(0);
            if display < self.scroll {
                self.scroll = display;
            } else if display >= self.scroll + view_height {
                self.scroll = display + 1 - view_height;
            }
        }
        self.clamp_scroll();

        let view_width = text_width(self.view_width, self.buffer.line_count()) as usize;
        if view_width > 0 {
            let tab_width = self.tab_width();
            let line = self.buffer.line_or_empty(self.buffer.row);
            let cursor_display = display_col(line, self.buffer.col, tab_width);
            let hscroll_display = display_col(line, self.hscroll, tab_width);
            if cursor_display < hscroll_display {
                self.hscroll = self.buffer.col;
            } else if cursor_display >= hscroll_display + view_width {
                let target = cursor_display + 1 - view_width;
                self.hscroll = char_index_at_col(line, target, tab_width).min(self.buffer.col);
            }
        }
    }
}

// --- Geometry helpers shared by the core and the plugin API --------------

/// Save one stored document if it is dirty. Returns whether it was written.
fn save_document(buffer: &mut Buffer, history: &mut History, errors: &mut Vec<String>) -> bool {
    if !buffer.dirty {
        return false;
    }
    match buffer.save() {
        Ok(()) => {
            history.mark_saved_lines(buffer.snapshot_lines());
            true
        }
        Err(e) => {
            errors.push(format!("{}: {e}", buffer_name(buffer)));
            false
        }
    }
}

/// File name shown in window titles and the status line.
pub fn buffer_name(buffer: &Buffer) -> String {
    buffer
        .path
        .as_deref()
        .and_then(|path| std::path::Path::new(path).file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "[No Name]".to_string())
}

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

/// Display column of a character index, expanding tabs to `tab_width`.
pub fn display_col(line: &str, char_index: usize, tab_width: usize) -> usize {
    let mut column = 0;
    for (index, c) in line.chars().enumerate() {
        if index >= char_index {
            break;
        }
        if c == '\t' {
            column += tab_width - (column % tab_width);
        } else {
            column += 1;
        }
    }
    column
}

/// Character index at (or before) a display column, expanding tabs.
pub fn char_index_at_col(line: &str, target: usize, tab_width: usize) -> usize {
    let mut column = 0;
    for (index, c) in line.chars().enumerate() {
        let width = if c == '\t' {
            tab_width - (column % tab_width)
        } else {
            1
        };
        if target < column + width {
            return index;
        }
        column += width;
    }
    line.chars().count()
}

/// Convert a character index into a byte index within `s`.
fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

/// Classify a character for word selection: whitespace, word, or punctuation.
fn char_class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

/// Whether a word motion should stop between `prev` and `cur`. Handles
/// whitespace, punctuation, snake_case, and camelCase boundaries.
fn is_word_boundary(prev: char, cur: char) -> bool {
    if prev == '_' || cur == '_' {
        return true;
    }
    let prev_class = char_class(prev);
    let cur_class = char_class(cur);
    if prev_class != cur_class {
        return true;
    }
    if prev_class == 1 {
        if prev.is_lowercase() && cur.is_uppercase() {
            return true;
        }
        if prev.is_ascii_digit() != cur.is_ascii_digit() {
            return true;
        }
    }
    false
}

fn is_open_bracket(c: char) -> bool {
    matches!(c, '(' | '[' | '{')
}

fn is_close_bracket(c: char) -> bool {
    matches!(c, ')' | ']' | '}')
}

fn matching_close(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

fn matching_open(close: char) -> Option<char> {
    match close {
        ')' => Some('('),
        ']' => Some('['),
        '}' => Some('{'),
        _ => None,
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

fn parse_bool(value: &str, default: bool) -> bool {
    match value.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => true,
        "off" | "false" | "0" | "no" => false,
        _ => default,
    }
}

fn shift_row(row: usize, delta: i32) -> usize {
    if delta < 0 {
        row.saturating_sub((-delta) as usize)
    } else {
        row.saturating_add(delta as usize)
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
        core.set_geometry(80, 11);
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
        core.set_cursor(0, 1);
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
        core.set_cursor(0, 0);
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
        core.set_cursor(0, 7);
        core.edit_newline();
        assert_eq!(core.buffer.line(1), "    ");
        assert_eq!(core.buffer.col, 4);
    }

    #[test]
    fn auto_indent_can_be_disabled() {
        let mut core = core_with("  foo");
        core.options
            .insert("auto_indent".to_string(), "off".to_string());
        core.set_cursor(0, 5);
        core.edit_newline();
        assert_eq!(core.buffer.line(1), "");
    }

    #[test]
    fn multicursor_inserts_at_all_cursors() {
        let mut core = core_with("a\nb\nc");
        core.set_cursor(0, 0);
        core.add_cursor(1, 0);
        core.add_cursor(2, 0);
        assert_eq!(core.cursor_count(), 3);
        core.edit_insert_char('>');
        assert_eq!(core.buffer.lines(), &[">a", ">b", ">c"]);
        assert_eq!(core.cursor_count(), 3);
    }

    #[test]
    fn ctrl_d_adds_next_occurrence() {
        let mut core = core_with("foo bar foo baz foo");
        core.set_cursor(0, 0);
        assert!(core.select_next_occurrence()); // selects the first "foo"
        assert_eq!(core.selected_text().as_deref(), Some("foo"));
        assert!(core.select_next_occurrence()); // adds the second
        assert_eq!(core.cursor_count(), 2);
        assert!(core.select_next_occurrence()); // adds the third
        assert_eq!(core.cursor_count(), 3);
        assert!(!core.select_next_occurrence()); // no more
    }

    #[test]
    fn multicursor_typing_replaces_all_selections() {
        let mut core = core_with("foo foo");
        core.set_cursor(0, 0);
        core.select_next_occurrence();
        core.select_next_occurrence();
        assert_eq!(core.cursor_count(), 2);
        core.edit_insert_char('X');
        assert_eq!(core.buffer.line(0), "X X");
    }

    #[test]
    fn duplicate_line_copies_below() {
        let mut core = core_with("one\ntwo");
        core.set_cursor(0, 1);
        assert!(core.duplicate_line());
        assert_eq!(core.buffer.lines(), &["one", "one", "two"]);
        assert_eq!(core.buffer.row, 1);
    }

    #[test]
    fn move_line_up_and_down() {
        let mut core = core_with("one\ntwo\nthree");
        core.set_cursor(1, 0);
        assert!(core.move_lines_up());
        assert_eq!(core.buffer.lines(), &["two", "one", "three"]);
        assert_eq!(core.buffer.row, 0);
        assert!(core.move_lines_down());
        assert_eq!(core.buffer.lines(), &["one", "two", "three"]);
        assert_eq!(core.buffer.row, 1);
    }

    #[test]
    fn move_line_up_at_top_is_noop() {
        let mut core = core_with("one\ntwo");
        core.set_cursor(0, 0);
        assert!(!core.move_lines_up());
        assert_eq!(core.buffer.lines(), &["one", "two"]);
    }

    #[test]
    fn ctrl_word_motion_handles_snake_and_camel_case() {
        let mut core = core_with("fooBar baz_qux");
        core.set_cursor(0, 0);
        core.move_cursors(KeyCode::Right, true);
        assert_eq!((core.buffer.row, core.buffer.col), (0, 3));
        core.move_cursors(KeyCode::Right, true);
        assert_eq!((core.buffer.row, core.buffer.col), (0, 6));
        core.move_cursors(KeyCode::Right, true);
        assert_eq!((core.buffer.row, core.buffer.col), (0, 7));
        core.move_cursors(KeyCode::Left, true);
        assert_eq!((core.buffer.row, core.buffer.col), (0, 6));
        core.move_cursors(KeyCode::Left, true);
        assert_eq!((core.buffer.row, core.buffer.col), (0, 3));
    }

    #[test]
    fn tab_inserts_a_literal_tab() {
        let mut core = core_with("");
        core.edit_tab();
        assert_eq!(core.buffer.line(0), "\t");
    }

    #[test]
    fn display_columns_expand_tabs_to_tab_stops() {
        assert_eq!(display_col("a\tb", 2, 4), 4);
        assert_eq!(char_index_at_col("a\tb", 4, 4), 2);
        assert_eq!(display_col("ab\tc", 3, 4), 4);
        assert_eq!(char_index_at_col("ab\tc", 4, 4), 3);
    }

    #[test]
    fn ctrl_arrow_jumps_between_matching_brackets() {
        let mut core = core_with("(abc)");
        core.set_cursor(0, 0);
        core.move_cursors(KeyCode::Right, true);
        assert_eq!((core.buffer.row, core.buffer.col), (0, 4));
        core.set_cursor(0, 4);
        core.move_cursors(KeyCode::Left, true);
        assert_eq!((core.buffer.row, core.buffer.col), (0, 0));
    }

    #[test]
    fn undo_restores_multicursor_edit() {
        let mut core = core_with("a\nb");
        core.set_cursor(0, 0);
        core.add_cursor(1, 0);
        core.edit_insert_char('X');
        assert_eq!(core.buffer.lines(), &["Xa", "Xb"]);

        assert!(core.undo());
        assert_eq!(core.buffer.lines(), &["a", "b"]);
        assert!(core.redo());
        assert_eq!(core.buffer.lines(), &["Xa", "Xb"]);
    }
}
