//! The editor core: the document, cursor, view offsets, and status line.
//!
//! The core knows nothing about how text is *drawn* — that is the job of
//! plugins. It owns the model and the default keyboard editing behaviour, and
//! exposes everything a plugin needs through the Luau API (see `plugin::api`).

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::buffer::Buffer;

/// A transient status-line message (e.g. save results, quit confirmation).
pub struct Status {
    pub text: String,
    pub is_error: bool,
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
        Core {
            buffer,
            scroll: 0,
            hscroll: 0,
            status: None,
            prompt: None,
            options,
            vars: HashMap::new(),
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
        let max_row = self.buffer.line_count().saturating_sub(1);
        let row = row.clamp(0, max_row as i64) as usize;
        let max_col = self.buffer.line_len(row);
        let col = col.clamp(0, max_col as i64) as usize;
        self.buffer.row = row;
        self.buffer.col = col;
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
        self.status = Some(match self.buffer.save() {
            Ok(()) => Status {
                text: "Saved".into(),
                is_error: false,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Status {
                text: "Cannot save: no filename (open a file first)".into(),
                is_error: true,
            },
            Err(e) => Status {
                text: format!("Save failed: {e}"),
                is_error: true,
            },
        });
    }

    // --- Default editing behaviour ---------------------------------------

    /// Apply a key event to the buffer. Plugins get a chance to consume keys
    /// before this runs; if none do, this default modeless editing applies.
    pub fn handle_default(&mut self, key: &KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let page = self.text_height().max(1);

        match key.code {
            KeyCode::Char(c) if !ctrl => {
                self.buffer.insert_char(c);
                self.status = None;
            }
            KeyCode::Enter => {
                self.buffer.insert_newline();
                self.status = None;
            }
            KeyCode::Backspace => {
                self.buffer.backspace();
                self.status = None;
            }
            KeyCode::Delete => {
                self.buffer.delete();
                self.status = None;
            }
            KeyCode::Tab => {
                let width = self.tab_width();
                for _ in 0..width {
                    self.buffer.insert_char(' ');
                }
                self.status = None;
            }

            KeyCode::Left => self.buffer.move_left(),
            KeyCode::Right => self.buffer.move_right(),
            KeyCode::Up => self.buffer.move_up(),
            KeyCode::Down => self.buffer.move_down(),
            KeyCode::Home if ctrl => self.buffer.move_top(),
            KeyCode::End if ctrl => self.buffer.move_bottom(),
            KeyCode::Home => self.buffer.move_home(),
            KeyCode::End => self.buffer.move_end(),
            KeyCode::PageUp => self.buffer.page_up(page),
            KeyCode::PageDown => self.buffer.page_down(page),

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
}
