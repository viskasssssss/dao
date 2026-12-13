//! Terminal rendering.
//!
//! The UI is intentionally thin: it replays the draw ops produced by plugins
//! into tiled pane content, then draws separators, per-pane status lines, and
//! the command line. It contains no knowledge of buffers or gutters.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use crate::core::{Core, Prompt};
use crate::render::{Op, WindowFrame};
use crate::search::{SearchField, SearchMode, SearchState};
use crate::windows::PaneLayout;

const STATUS_BG: Color = Color::Rgb(30, 32, 40);
const STATUS_FG: Color = Color::Rgb(200, 205, 215);
const GUTTER_FG: Color = Color::Rgb(90, 95, 110);
const ACCENT: Color = Color::Rgb(120, 180, 255);
const DIRTY_FG: Color = Color::Rgb(240, 190, 90);

/// Draw a frame: tiled pane content, separators/status lines, then the command
/// line and cursor.
pub fn draw(
    frame: &mut Frame,
    core: &Core,
    ops: &[Op],
    cursor: Option<(u16, u16)>,
    windows: &[WindowFrame],
) {
    let area = frame.area();
    if area.height == 0 || area.width == 0 {
        return;
    }

    let layout = core.panes();
    let text_area = core.text_area();
    frame.render_widget(Clear, text_area);

    for pane in &layout.panes {
        let pane_ops = match pane.id {
            None => ops,
            Some(id) => windows
                .iter()
                .find(|window| window.id == Some(id))
                .map(|window| window.ops.as_slice())
                .unwrap_or(&[]),
        };
        draw_ops(frame, pane.content, pane_ops);
    }

    for separator in &layout.separators {
        draw_separator(frame, *separator);
    }

    if layout.panes.len() > 1 {
        for pane in &layout.panes {
            draw_pane_status(frame, core, *pane);
        }
    }

    let status_area = Rect {
        x: area.x,
        y: area.y + area.height.saturating_sub(1),
        width: area.width,
        height: 1,
    };

    let focused = core.focused_window_id();
    let effective_cursor = layout
        .panes
        .iter()
        .find(|pane| pane.id == focused)
        .and_then(|pane| {
            let local = match focused {
                None => cursor,
                Some(id) => windows
                    .iter()
                    .find(|window| window.id == Some(id))
                    .and_then(|window| window.cursor),
            }?;
            if local.0 < pane.content.width && local.1 < pane.content.height {
                Some((pane.content.x + local.0, pane.content.y + local.1))
            } else {
                None
            }
        });

    // The command prompt overlays the command line when open.
    if let Some(prompt) = &core.prompt {
        draw_prompt(frame, prompt, status_area);
    } else if core.search.open {
        draw_search(frame, &core.search, status_area);
    } else {
        if layout.panes.len() > 1 {
            draw_command_line(frame, core, status_area);
        } else {
            draw_status(frame, core, status_area);
        }
        if let Some((x, y)) = effective_cursor {
            if x < area.width && y < area.height {
                frame.set_cursor_position((x, y));
            }
        }
    }
}

fn draw_ops(frame: &mut Frame, content: Rect, ops: &[Op]) {
    if content.width == 0 || content.height == 0 {
        return;
    }
    let buf = frame.buffer_mut();
    for op in ops {
        if op.x >= content.width || op.y >= content.height {
            continue;
        }
        buf.set_stringn(
            content.x + op.x,
            content.y + op.y,
            &op.text,
            (content.width - op.x) as usize,
            op.style.to_style(),
        );
    }
}

fn draw_separator(frame: &mut Frame, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let buf = frame.buffer_mut();
    for y in area.y..area.y.saturating_add(area.height) {
        buf.set_stringn(
            area.x,
            y,
            "│",
            area.width as usize,
            Style::default().fg(GUTTER_FG),
        );
    }
}

fn draw_pane_status(frame: &mut Frame, core: &Core, pane: PaneLayout) {
    let Some(area) = pane.status else {
        return;
    };
    let focused = core.focused_window_id() == pane.id;
    let style = if focused {
        Style::default()
            .fg(Color::Rgb(16, 16, 20))
            .bg(ACCENT)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(GUTTER_FG).bg(STATUS_BG)
    };

    let title = core
        .pane_display_title(pane.id)
        .or_else(|| {
            pane.id
                .and_then(|id| core.window(id).map(|window| window.title.clone()))
        })
        .unwrap_or_else(|| "editor".to_string());
    let label = match pane.id {
        Some(id) => format!(" {id}: {title}"),
        None => format!(" {title}"),
    };
    let position = core
        .pane_buffer(pane.id)
        .map(|buffer| format!("  Ln {}, Col {} ", buffer.row + 1, buffer.col + 1))
        .unwrap_or_default();
    let text = truncate_to(&format!("{label}{position}"), area.width as usize);
    let line = Paragraph::new(Line::from(Span::styled(text, style))).style(style);
    frame.render_widget(line, area);
}

fn draw_command_line(frame: &mut Frame, core: &Core, area: Rect) {
    let (text, color) = match &core.status {
        Some(status) => (
            format!(" {} ", status.text),
            if status.is_error { DIRTY_FG } else { STATUS_FG },
        ),
        None => (
            " Ctrl+W window commands  Ctrl+P cmd  Ctrl+S save  Ctrl+Q quit ".to_string(),
            GUTTER_FG,
        ),
    };
    let text = truncate_to(&text, area.width as usize);
    let line = Paragraph::new(Line::from(Span::styled(text, Style::default().fg(color))))
        .style(Style::default().bg(STATUS_BG));
    frame.render_widget(line, area);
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

    if core.window_count() > 0 {
        let label = format!("{} win ", core.window_count());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;
    use crate::render::StyleSpec;
    use crate::windows::SplitDirection;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn core_with_window() -> Core {
        let mut core = Core::new(Buffer::empty());
        core.set_geometry(40, 10);
        core.create_window("Test".to_string(), SplitDirection::Horizontal, true);
        core
    }

    #[test]
    fn draws_tiled_content_status_and_cursor_without_borders() {
        let core = core_with_window();
        let id = core.focused_window_id().unwrap();
        let content = core.pane_content_rect(Some(id)).unwrap();
        let root = core.pane_content_rect(None).unwrap();
        let frames = vec![WindowFrame {
            id: Some(id),
            ops: vec![Op {
                x: 0,
                y: 0,
                text: "hello".to_string(),
                style: StyleSpec::default(),
            }],
            cursor: Some((1, 1)),
        }];
        let root_ops = vec![Op {
            x: 0,
            y: 0,
            text: "root".to_string(),
            style: StyleSpec::default(),
        }];

        let mut terminal = Terminal::new(TestBackend::new(40, 10)).unwrap();
        terminal
            .draw(|frame| draw(frame, &core, &root_ops, None, &frames))
            .unwrap();

        let cursor = terminal.get_cursor_position().unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer.cell((content.x, content.y)).unwrap().symbol(), "h");
        assert_eq!(
            buffer.cell((content.x + 4, content.y)).unwrap().symbol(),
            "o"
        );
        assert_eq!(buffer.cell((root.x, root.y)).unwrap().symbol(), "r");
        assert_eq!(
            cursor,
            ratatui::layout::Position::new(content.x + 1, content.y + 1)
        );

        // The first row is content, not a title/border.
        let title_row: String = (0..10)
            .map(|x| buffer.cell((x, 0)).unwrap().symbol())
            .collect();
        assert!(!title_row.contains("Test"), "{title_row}");
        assert!(title_row.starts_with("hello"), "{title_row}");

        let layout = core.panes();
        let status = layout.panes[0].status.unwrap();
        let status_text: String = (0..status.width)
            .map(|x| buffer.cell((x, status.y)).unwrap().symbol())
            .collect();
        assert!(status_text.contains("Test"), "{status_text}");
    }

    #[test]
    fn vertical_split_draws_separator_and_clips_to_pane() {
        let mut core = Core::new(Buffer::empty());
        core.set_geometry(40, 10);
        let id = core.create_window("Left".to_string(), SplitDirection::Vertical, true);
        let content = core.pane_content_rect(Some(id)).unwrap();
        let root = core.pane_content_rect(None).unwrap();
        let separator = core.panes().separators[0];
        let frames = vec![WindowFrame {
            id: Some(id),
            ops: vec![Op {
                x: 0,
                y: 0,
                text: "012345678901234567890123".to_string(),
                style: StyleSpec::default(),
            }],
            cursor: None,
        }];
        let root_ops = vec![Op {
            x: 1,
            y: 0,
            text: "B".to_string(),
            style: StyleSpec::default(),
        }];

        let mut terminal = Terminal::new(TestBackend::new(40, 10)).unwrap();
        terminal
            .draw(|frame| draw(frame, &core, &root_ops, None, &frames))
            .unwrap();

        let buffer = terminal.backend().buffer();
        assert_eq!(
            buffer.cell((separator.x, separator.y)).unwrap().symbol(),
            "│"
        );
        assert_eq!(buffer.cell((root.x + 1, root.y)).unwrap().symbol(), "B");
        // The long left-pane run is clipped before the separator/root pane.
        assert!(content.x + content.width <= separator.x);
    }
}
