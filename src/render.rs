//! Shared drawing primitives produced by plugins and consumed by the UI.
//!
//! Plugins never touch ratatui directly. During a render pass they push `Op`s
//! onto a canvas, and the UI replays those ops onto the terminal frame. Keeping
//! the interface this small makes the plugin API stable and easy to document.

use ratatui::style::{Color, Modifier, Style};

/// A text style a plugin can request. Unset colors inherit the terminal default.
#[derive(Clone, Debug, Default)]
pub struct StyleSpec {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

impl StyleSpec {
    pub fn to_style(&self) -> Style {
        let mut style = Style::default();
        if let Some(fg) = self.fg {
            style = style.fg(fg);
        }
        if let Some(bg) = self.bg {
            style = style.bg(bg);
        }
        if self.bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        if self.italic {
            style = style.add_modifier(Modifier::ITALIC);
        }
        if self.underline {
            style = style.add_modifier(Modifier::UNDERLINED);
        }
        style
    }
}

/// A single drawing operation: draw `text` at `(x, y)` with `style`.
#[derive(Clone, Debug)]
pub struct Op {
    pub x: u16,
    pub y: u16,
    pub text: String,
    pub style: StyleSpec,
}

/// Draw output for one tiled pane for the current frame. Ops and cursor
/// coordinates are relative to the pane's content area.
#[derive(Clone, Debug)]
pub struct WindowFrame {
    pub id: Option<u32>,
    pub ops: Vec<Op>,
    pub cursor: Option<(u16, u16)>,
}
