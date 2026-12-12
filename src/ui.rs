//! Terminal rendering.
//!
//! The UI is intentionally thin: it replays the draw ops produced by plugins
//! onto the frame and then draws the core-owned status line on top. It contains
//! no knowledge of buffers, gutters, or how code is displayed.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::core::{Core, Prompt};
use crate::render::Op;
use crate::search::{SearchField, SearchMode, SearchState};

const STATUS_BG: Color = Color::Rgb(30, 32, 40);
const STATUS_FG: Color = Color::Rgb(200, 205, 215);
const GUTTER_FG: Color = Color::Rgb(90, 95, 110);
const ACCENT: Color = Color::Rgb(120, 180, 255);
const DIRTY_FG: Color = Color::Rgb(240, 190, 90);

/// Draw a frame: plugin ops first, then the status line, then the cursor.
pub fn draw(frame: &mut Frame, core: &Core, ops: &[Op], cursor: Option<(u16, u16)>) {
    let area = frame.area();
    if area.height == 0 || area.width == 0 {
        return;
    }

    // Replay plugin draw operations.
    {
        let buf = frame.buffer_mut();
        for op in ops {
            buf.set_string(op.x, op.y, &op.text, op.style.to_style());
        }
    }

    let status_area = Rect {
        x: area.x,
        y: area.y + area.height.saturating_sub(1),
        width: area.width,
        height: 1,
    };

    // The command prompt overlays the status line when open.
    if let Some(prompt) = &core.prompt {
        draw_prompt(frame, prompt, status_area);
    } else if core.search.open {
        draw_search(frame, &core.search, status_area);
    } else {
        draw_status(frame, core, status_area);
        if let Some((x, y)) = cursor {
            if x < area.width && y < area.height {
                frame.set_cursor_position((x, y));
            }
        }
    }
}

fn draw_search(frame: &mut Frame, search: &SearchState, area: Rect) {
    let width = area.width as usize;
    let find_label = "Find: ";
    let repl_label = "  Replace: ";
    let query_len = search.query.chars().count();
    let active_query = search.field == SearchField::Query;

    let label_style = |active: bool| {
        if active {
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(GUTTER_FG)
        }
    };

    let mut spans = vec![
        Span::styled(find_label, label_style(active_query)),
        Span::styled(search.query.clone(), Style::default().fg(STATUS_FG)),
    ];

    if search.mode == SearchMode::Replace {
        let active_repl = search.field == SearchField::Replacement;
        spans.push(Span::styled(repl_label, label_style(active_repl)));
        spans.push(Span::styled(
            search.replacement.clone(),
            Style::default().fg(STATUS_FG),
        ));
    }

    if !search.matches.is_empty() {
        let count = match search.current {
            Some(i) => format!("  [{}/{}]", i + 1, search.matches.len()),
            None => format!("  [{}]", search.matches.len()),
        };
        spans.push(Span::styled(count, Style::default().fg(ACCENT)));
    }

    if let Some(err) = &search.error {
        let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
        let remaining = width.saturating_sub(used + 2);
        if remaining > 2 {
            spans.push(Span::styled("  ", Style::default().fg(STATUS_FG)));
            spans.push(Span::styled(
                truncate_to(&format!("⚠ {err}"), remaining),
                Style::default().fg(DIRTY_FG),
            ));
        }
    }

    let line = Paragraph::new(Line::from(spans)).style(Style::default().bg(STATUS_BG));
    frame.render_widget(line, area);

    let cursor_x = if search.mode == SearchMode::Replace && search.field == SearchField::Replacement
    {
        find_label.chars().count() + query_len + repl_label.chars().count() + search.repl_cursor
    } else {
        find_label.chars().count() + search.query_cursor
    };
    let cx = area.x + cursor_x.min(width.saturating_sub(1)) as u16;
    frame.set_cursor_position((cx, area.y));
}

fn draw_prompt(frame: &mut Frame, prompt: &Prompt, area: Rect) {
    let prefix = ": ";
    let width = area.width as usize;
    let chars: Vec<char> = prompt.input.chars().collect();
    let cursor = prompt.cursor.min(chars.len());

    // Reserve room for an error message, if present, and clip the input so the
    // cursor stays visible.
    let error = prompt
        .error
        .as_ref()
        .map(|e| truncate_to(&format!("  ⚠ {e}"), (width / 2).max(8)));
    let error_len = error.as_ref().map(|e| e.chars().count()).unwrap_or(0);

    let input_avail = width.saturating_sub(prefix.len() + error_len).max(1);
    let offset = if cursor >= input_avail {
        cursor + 1 - input_avail
    } else {
        0
    };
    let visible: String = chars.iter().skip(offset).take(input_avail).collect();

    let mut spans = vec![
        Span::styled(
            prefix,
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(visible, Style::default().fg(STATUS_FG)),
    ];
    if let Some(error) = error {
        spans.push(Span::styled(error, Style::default().fg(DIRTY_FG)));
    }

    let line = Paragraph::new(Line::from(spans)).style(Style::default().bg(STATUS_BG));
    frame.render_widget(line, area);

    let cx = area.x + (prefix.len() + (cursor - offset)) as u16;
    frame.set_cursor_position((cx.min(area.x + area.width.saturating_sub(1)), area.y));
}

fn draw_status(frame: &mut Frame, core: &Core, area: Rect) {
    let buffer = &core.buffer;
    let width = area.width as usize;

    let name = buffer
        .path
        .as_deref()
        .map(|p| {
            std::path::Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.to_string())
        })
        .unwrap_or_else(|| "[No Name]".to_string());

    let mut left = vec![Span::styled(
        format!(" {name}"),
        Style::default().fg(STATUS_FG).add_modifier(Modifier::BOLD),
    )];
    if buffer.dirty {
        left.push(Span::styled(" ●", Style::default().fg(DIRTY_FG)));
    }
    let left_len: usize = left.iter().map(|s| s.content.chars().count()).sum();

    let position = format!("Ln {}, Col {} ", buffer.row + 1, buffer.col + 1);
    let pos_len = position.chars().count();

    // Build the right-hand side with graceful degradation: the position is
    // always shown; the status message is truncated to fit; the key hints are
    // dropped when there isn't room.
    let mut right: Vec<Span> = Vec::new();
    let mut right_len = pos_len;

    if let Some(status) = &core.status {
        let avail = width.saturating_sub(left_len + 1 + pos_len + 2);
        let text = truncate_to(&status.text, avail);
        let text_len = text.chars().count();
        if text_len > 0 {
            let color = if status.is_error { DIRTY_FG } else { ACCENT };
            right.push(Span::styled(text, Style::default().fg(color)));
            right.push(Span::styled("  ", Style::default().fg(STATUS_FG)));
            right_len += text_len + 2;
        }
    }

    if core.has_selection() {
        let label = "SEL ";
        right.push(Span::styled(label, Style::default().fg(ACCENT)));
        right_len += label.chars().count();
    }

    if core.cursor_count() > 1 {
        let label = format!("{} cur ", core.cursor_count());
        right_len += label.chars().count();
        right.push(Span::styled(label, Style::default().fg(ACCENT)));
    }

    right.push(Span::styled(position, Style::default().fg(STATUS_FG)));

    let hint = "│ Ctrl+P cmd  Ctrl+S save  Ctrl+Q quit ";
    let hint_len = hint.chars().count();
    if left_len + right_len + hint_len <= width {
        right.push(Span::styled(hint, Style::default().fg(GUTTER_FG)));
        right_len += hint_len;
    }

    let gap = width.saturating_sub(left_len + right_len);
    let mut spans = left;
    spans.push(Span::raw(" ".repeat(gap)));
    spans.extend(right);

    let bar = Paragraph::new(Line::from(spans)).style(Style::default().bg(STATUS_BG));
    frame.render_widget(bar, area);
}

/// Truncate `s` to at most `max` characters, appending `…` when shortened.
fn truncate_to(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}
