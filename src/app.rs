//! The application: wires the core, the plugin host, and the UI together.

use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::backend::Backend;
use ratatui::Terminal;

use crate::core::{Core, Prompt, Status};
use crate::plugin::Host;
use crate::render::{Op, WindowFrame};
use crate::search::SearchMode;
use crate::ui;

/// Top-level editor state. The document lives in [`Core`], which is shared with
/// the Luau API; the host owns the plugin VM.
pub struct App {
    core: Rc<RefCell<Core>>,
    host: Host,
    /// Draw ops produced by plugins for the current frame.
    ops: Vec<Op>,
    /// Cursor position requested by plugins for the current frame.
    cursor: Option<(u16, u16)>,
    /// Draw output for each plugin window in the current frame.
    window_frames: Vec<WindowFrame>,
    /// Window that is receiving a drag/up sequence started inside its content.
    mouse_capture: Option<u32>,
    /// Last left click: (time, column, row, count) for double/triple click.
    last_click: Option<(Instant, u16, u16, u8)>,
}

impl App {
    pub fn new(core: Rc<RefCell<Core>>, host: Host) -> Self {
        App {
            core,
            host,
            ops: Vec::new(),
            cursor: None,
            window_frames: Vec::new(),
            mouse_capture: None,
            last_click: None,
        }
    }

    /// Run until the user quits.
    pub fn run<B: Backend>(&mut self, terminal: &mut Terminal<B>) -> io::Result<()> {
        loop {
            if self.core.borrow().should_quit {
                break;
            }
            let size = terminal.size()?;
            self.core.borrow_mut().set_geometry(size.width, size.height);

            // Let plugins render the frame.
            match self.host.dispatch_render(size.width, size.height) {
                Ok((ops, cursor)) => {
                    self.ops = ops;
                    self.cursor = cursor;
                }
                Err(e) => {
                    log_error("render", &e);
                    self.ops.clear();
                    self.cursor = None;
                }
            }

            // Plugin windows render after the background plugins so they sit on
            // top, in bottom-to-top z-order.
            self.window_frames = self.render_windows();

            // Draw. The status line is core-owned and always drawn last so it
            // stays on top of whatever plugins produced.
            {
                let core = self.core.clone();
                let ops = &self.ops;
                let cursor = self.cursor;
                let window_frames = &self.window_frames;
                terminal.draw(|frame| {
                    let c = core.borrow();
                    ui::draw(frame, &c, ops, cursor, window_frames);
                })?;
            }

            if event::poll(Duration::from_millis(200))? {
                let ev = event::read()?;
                if !self.handle_event(ev) {
                    break;
                }
            }
        }
        Ok(())
    }

    /// Run every window's `on_render` hook and collect their draw output.
    fn render_windows(&self) -> Vec<WindowFrame> {
        let windows: Vec<(u32, u16, u16)> = {
            let core = self.core.borrow();
            core.windows()
                .iter()
                .map(|window| {
                    let content = core.content_rect(window);
                    (window.id, content.width, content.height)
                })
                .collect()
        };

        let mut frames = Vec::new();
        for (id, width, height) in windows {
            if width == 0 || height == 0 {
                continue;
            }
            match self.host.dispatch_window_render(id, width, height) {
                Ok((ops, cursor)) => frames.push(WindowFrame { id, ops, cursor }),
                Err(e) => log_error(&format!("window {id} render"), &e),
            }
        }
        frames
    }

    /// Handle one terminal event. Returns `false` when the app should exit.
    fn handle_event(&mut self, ev: Event) -> bool {
        match ev {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.handle_key(key),
            Event::Mouse(m) => self.handle_mouse(m),
            Event::Paste(text) => {
                if self.core.borrow().prompt.is_some() {
                    if let Some(p) = self.core.borrow_mut().prompt.as_mut() {
                        for c in text.chars() {
                            if c != '\n' && c != '\r' {
                                p.insert_char(c);
                            }
                        }
                    }
                } else if self.core.borrow().search.open {
                    let mut core = self.core.borrow_mut();
                    for c in text.chars() {
                        if c != '\n' && c != '\r' {
                            core.search_insert_char(c);
                        }
                    }
                } else {
                    let mut core = self.core.borrow_mut();
                    core.insert_text(&text);
                    core.ensure_cursor_visible();
                }
            }
            _ => {}
        }
        !self.core.borrow().should_quit
    }

    fn handle_key(&mut self, key: KeyEvent) {
        // While the command prompt is open, it owns the keyboard.
        if self.core.borrow().prompt.is_some() {
            self.handle_prompt_key(key);
            return;
        }

        // The search prompt owns the keyboard while it is open.
        if self.core.borrow().search.open {
            self.handle_search_key(key);
            return;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let is_quit = ctrl && matches!(key.code, KeyCode::Char('q'));

        // Any key other than the quit sequence disarms a pending quit.
        if !is_quit {
            self.core.borrow_mut().quit_armed = false;
        }

        // A focused plugin window gets the first chance at every key. Global
        // shortcuts still apply when the window declines it.
        let focused = self.core.borrow().focused_window_id();
        if let Some(id) = focused {
            match self.host.dispatch_window_key(id, &key) {
                Ok(true) => return,
                Ok(false) => {}
                Err(e) => log_error(&format!("window {id} key"), &e),
            }
        }

        // Esc collapses extra cursors back to the primary one.
        if matches!(key.code, KeyCode::Esc) && self.core.borrow().cursor_count() > 1 {
            let mut core = self.core.borrow_mut();
            core.collapse_cursors();
            core.status = None;
            return;
        }

        // Ctrl+P / Alt+X open the DScript command prompt.
        if is_command_prompt_key(&key) {
            self.core.borrow_mut().prompt = Some(Prompt::new());
            return;
        }

        // Alt+Up/Down move lines; Alt+H opens replace (Ctrl+H fallback).
        if key.modifiers.contains(KeyModifiers::ALT) {
            match key.code {
                KeyCode::Up => {
                    self.core.borrow_mut().move_lines_up();
                    return;
                }
                KeyCode::Down => {
                    self.core.borrow_mut().move_lines_down();
                    return;
                }
                KeyCode::Char('h') | KeyCode::Char('H') => {
                    self.core.borrow_mut().search_open(SearchMode::Replace);
                    return;
                }
                _ => {}
            }
        }

        // Commands the core always owns.
        if is_quit {
            self.core.borrow_mut().handle_quit();
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('s')) {
            self.core.borrow_mut().handle_save();
            return;
        }

        // Clipboard, select-all, history, and search.
        if ctrl {
            if let KeyCode::Char(c) = key.code {
                match c.to_ascii_lowercase() {
                    'a' => {
                        self.core.borrow_mut().select_all();
                        return;
                    }
                    'c' => {
                        let mut core = self.core.borrow_mut();
                        core.copy();
                        core.status = Some(Status {
                            text: "Copied".to_string(),
                            is_error: false,
                        });
                        return;
                    }
                    'x' => {
                        let mut core = self.core.borrow_mut();
                        core.cut();
                        core.status = Some(Status {
                            text: "Cut".to_string(),
                            is_error: false,
                        });
                        return;
                    }
                    'v' => {
                        let mut core = self.core.borrow_mut();
                        let ok = core.paste();
                        core.status = Some(Status {
                            text: if ok {
                                "Pasted".to_string()
                            } else {
                                "Clipboard is empty".to_string()
                            },
                            is_error: !ok,
                        });
                        return;
                    }
                    'z' => {
                        let mut core = self.core.borrow_mut();
                        let ok = if shift { core.redo() } else { core.undo() };
                        core.status = Some(Status {
                            text: if ok {
                                if shift { "Redo" } else { "Undo" }.to_string()
                            } else {
                                if shift {
                                    "Nothing to redo"
                                } else {
                                    "Nothing to undo"
                                }
                                .to_string()
                            },
                            is_error: !ok,
                        });
                        return;
                    }
                    'y' => {
                        let mut core = self.core.borrow_mut();
                        let ok = core.redo();
                        core.status = Some(Status {
                            text: if ok { "Redo" } else { "Nothing to redo" }.to_string(),
                            is_error: !ok,
                        });
                        return;
                    }
                    'd' => {
                        let mut core = self.core.borrow_mut();
                        if shift {
                            core.duplicate_line();
                            core.status = Some(Status {
                                text: "Duplicated line".to_string(),
                                is_error: false,
                            });
                        } else if core.select_next_occurrence() {
                            let count = core.cursor_count();
                            core.status = Some(Status {
                                text: if count <= 1 {
                                    "Selected word".to_string()
                                } else {
                                    format!("{count} cursors")
                                },
                                is_error: false,
                            });
                        } else {
                            core.status = Some(Status {
                                text: "No more matches".to_string(),
                                is_error: true,
                            });
                        }
                        return;
                    }
                    'f' => {
                        self.core.borrow_mut().search_open(SearchMode::Find);
                        return;
                    }
                    'h' => {
                        self.core.borrow_mut().search_open(SearchMode::Replace);
                        return;
                    }
                    _ => {}
                }
            }
        }

        // Plugins get first refusal on every other key.
        let handled = match self.host.dispatch_key(&key) {
            Ok(h) => h,
            Err(e) => {
                log_error("key", &e);
                false
            }
        };
        if !handled {
            self.core.borrow_mut().handle_default(&key);
        }
        self.core.borrow_mut().ensure_cursor_visible();
    }

    /// Handle a key while the command prompt is open.
    fn handle_prompt_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.core.borrow_mut().prompt = None;
            }
            KeyCode::Enter => self.run_prompt(),
            KeyCode::Char('c') if ctrl => {
                self.core.borrow_mut().prompt = None;
            }
            KeyCode::Char('u') if ctrl => {
                if let Some(p) = self.core.borrow_mut().prompt.as_mut() {
                    p.clear();
                    p.error = None;
                }
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some(p) = self.core.borrow_mut().prompt.as_mut() {
                    p.insert_char(c);
                    p.error = None;
                }
            }
            KeyCode::Backspace => {
                if let Some(p) = self.core.borrow_mut().prompt.as_mut() {
                    p.backspace();
                    p.error = None;
                }
            }
            KeyCode::Delete => {
                if let Some(p) = self.core.borrow_mut().prompt.as_mut() {
                    p.delete();
                    p.error = None;
                }
            }
            KeyCode::Left => {
                if let Some(p) = self.core.borrow_mut().prompt.as_mut() {
                    p.move_left();
                }
            }
            KeyCode::Right => {
                if let Some(p) = self.core.borrow_mut().prompt.as_mut() {
                    p.move_right();
                }
            }
            KeyCode::Home => {
                if let Some(p) = self.core.borrow_mut().prompt.as_mut() {
                    p.move_home();
                }
            }
            KeyCode::End => {
                if let Some(p) = self.core.borrow_mut().prompt.as_mut() {
                    p.move_end();
                }
            }
            _ => {}
        }
    }

    /// Handle a key while the find/replace prompt is open.
    fn handle_search_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);

        match key.code {
            KeyCode::Esc => self.core.borrow_mut().search_close(),
            KeyCode::Enter => {
                let mut core = self.core.borrow_mut();
                if shift {
                    core.search_next(true);
                } else {
                    core.search_accept();
                }
            }
            KeyCode::Char('n') if ctrl => {
                self.core.borrow_mut().search_next(false);
            }
            KeyCode::Char('p') if ctrl => {
                self.core.borrow_mut().search_next(true);
            }
            KeyCode::Char('u') if ctrl => {
                self.core.borrow_mut().search_clear_field();
            }
            KeyCode::Tab => {
                self.core.borrow_mut().search_toggle_field();
            }
            KeyCode::Backspace => {
                self.core.borrow_mut().search_backspace();
            }
            KeyCode::Delete => {
                self.core.borrow_mut().search_delete();
            }
            KeyCode::Left => {
                self.core.borrow_mut().search_left();
            }
            KeyCode::Right => {
                self.core.borrow_mut().search_right();
            }
            KeyCode::Home => {
                self.core.borrow_mut().search_home();
            }
            KeyCode::End => {
                self.core.borrow_mut().search_end();
            }
            KeyCode::Up => {
                self.core.borrow_mut().search_next(true);
            }
            KeyCode::Down => {
                self.core.borrow_mut().search_next(false);
            }
            KeyCode::Char(c) if !ctrl => {
                self.core.borrow_mut().search_insert_char(c);
            }
            _ => {}
        }
    }

    /// Execute the current prompt text as DScript.
    fn run_prompt(&mut self) {
        let source = {
            let mut core = self.core.borrow_mut();
            match core.prompt.take() {
                Some(p) => p.input,
                None => return,
            }
        };

        if source.trim().is_empty() {
            return; // closing an empty prompt is fine
        }

        let result = {
            let mut core = self.core.borrow_mut();
            crate::script::run(&source, &mut core)
        };

        if let Err(e) = result {
            // Keep the prompt open so the user can fix the command.
            let mut core = self.core.borrow_mut();
            let cursor = source.chars().count();
            core.prompt = Some(Prompt {
                input: source,
                cursor,
                error: Some(e.to_string()),
            });
        }
    }

    fn handle_mouse(&mut self, m: MouseEvent) {
        // Prompts overlay the status line; ignore mouse while one is open.
        if self.core.borrow().prompt.is_some() || self.core.borrow().search.open {
            return;
        }

        // Count rapid left clicks so plugins can implement double/triple click.
        let clicks = if matches!(m.kind, MouseEventKind::Down(MouseButton::Left)) {
            self.register_click(m.column, m.row)
        } else {
            0
        };

        let is_down = matches!(m.kind, MouseEventKind::Down(_));
        let is_drag = matches!(m.kind, MouseEventKind::Drag(_));
        let is_up = matches!(m.kind, MouseEventKind::Up(_));

        // Drag/up events stay captured by the window where the press began,
        // even if the pointer moves outside it.
        let pointer_window = self.core.borrow().window_at(m.column, m.row);
        let target = if is_drag || is_up {
            self.mouse_capture.or(pointer_window)
        } else {
            pointer_window
        };

        if let Some(id) = target {
            if is_down {
                self.core.borrow_mut().focus_window(id);
            }

            let content = {
                let core = self.core.borrow();
                core.window(id).map(|window| core.content_rect(window))
            };

            if let Some(content) = content {
                let inside_content = m.column >= content.x
                    && m.column < content.x + content.width
                    && m.row >= content.y
                    && m.row < content.y + content.height;
                let captured = self.mouse_capture == Some(id);

                if inside_content || captured {
                    if is_down && inside_content {
                        self.mouse_capture = Some(id);
                    }
                    let x = m.column as i64 - content.x as i64;
                    let y = m.row as i64 - content.y as i64;
                    if let Err(e) = self.host.dispatch_window_mouse(id, &m, x, y, clicks) {
                        log_error(&format!("window {id} mouse"), &e);
                    }
                    if is_up || self.core.borrow().window(id).is_none() {
                        self.mouse_capture = None;
                    }
                }
            } else {
                self.mouse_capture = None;
            }

            // The window layer owns every mouse event over a window or one of
            // its borders, even when the plugin declines it: the editor
            // underneath must not receive clicks through a popup.
            return;
        }

        // Clicking outside all windows returns focus to the editor.
        if is_down {
            self.mouse_capture = None;
            self.core.borrow_mut().focus_editor();
        }

        let handled = match self.host.dispatch_mouse(&m, clicks) {
            Ok(h) => h,
            Err(e) => {
                log_error("mouse", &e);
                false
            }
        };
        // A click or drag may move the cursor; keep it on screen. Wheel
        // scrolling must not be undone, so only re-clamp on button events.
        if handled && matches!(m.kind, MouseEventKind::Down(_) | MouseEventKind::Drag(_)) {
            self.core.borrow_mut().ensure_cursor_visible();
        }
    }

    /// Track consecutive left clicks at (roughly) the same cell.
    fn register_click(&mut self, column: u16, row: u16) -> u8 {
        let now = Instant::now();
        let count = match self.last_click {
            Some((time, last_col, last_row, n))
                if now.duration_since(time) <= Duration::from_millis(400)
                    && last_row == row
                    && last_col.abs_diff(column) <= 1 =>
            {
                (n % 3) + 1
            }
            _ => 1,
        };
        self.last_click = Some((now, column, row, count));
        count
    }
}

/// Ctrl+P or Alt+X opens the DScript command prompt.
fn is_command_prompt_key(key: &KeyEvent) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Char(c) => {
            (ctrl && c.eq_ignore_ascii_case(&'p')) || (alt && c.eq_ignore_ascii_case(&'x'))
        }
        _ => false,
    }
}

/// Write a plugin/dispatch error to the log file (never the terminal, which
/// would corrupt the TUI).
fn log_error(context: &str, err: &dyn std::fmt::Display) {
    use std::io::Write;
    let path = std::env::var_os("DAO_LOG")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("dao.log"));
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "[{context}] {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;

    fn app_with(source: &str) -> App {
        let mut buffer = Buffer::empty();
        buffer.insert_str("base");
        let core = Rc::new(RefCell::new(Core::new(buffer)));
        core.borrow_mut().set_geometry(80, 24);
        let host = Host::new(core.clone()).unwrap();
        host.load_plugin("test.luau", source).unwrap();
        App::new(core, host)
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        }
    }

    #[test]
    fn focused_window_receives_keys_before_editor() {
        let mut app = app_with(
            r#"
            return {
              on_load = function()
                dao.windows.create({
                  title = "W", x = 2, y = 2, width = 20, height = 8,
                  on_key = function(k)
                    if k.code == "char" and k.char == "x" then
                      dao.status.set("window key", false)
                      return true
                    end
                    return false
                  end,
                })
              end,
            }
            "#,
        );

        assert!(app.core.borrow().focused_window_id().is_some());
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::empty()));
        assert_eq!(
            app.core.borrow().status.as_ref().unwrap().text,
            "window key"
        );
        assert_eq!(app.core.borrow().buffer.line(0), "base");

        // Unconsumed keys fall through to normal editor handling.
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty()));
        assert_eq!(app.core.borrow().buffer.line(0), "ybase");
    }

    #[test]
    fn mouse_targets_windows_and_keeps_drag_capture() {
        let mut app = app_with(
            r#"
            return {
              on_load = function()
                dao.windows.create({
                  title = "W", x = 5, y = 2, width = 20, height = 8,
                  on_mouse = function(m)
                    dao.status.set(m.kind .. ":" .. m.x .. "," .. m.y .. ":" .. m.window, false)
                    return true
                  end,
                })
              end,
            }
            "#,
        );
        let id = app.core.borrow().focused_window_id().unwrap();

        // Content rect is (6, 3), so screen (7, 4) is content-relative (1, 1).
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 7, 4));
        assert_eq!(
            app.core.borrow().status.as_ref().unwrap().text,
            format!("down:1,1:{id}")
        );

        // Drags stay captured even after leaving the window.
        app.handle_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), 30, 20));
        assert_eq!(
            app.core.borrow().status.as_ref().unwrap().text,
            format!("drag:24,17:{id}")
        );
        assert_eq!(app.core.borrow().focused_window_id(), Some(id));

        app.handle_mouse(mouse(MouseEventKind::Up(MouseButton::Left), 30, 20));
        assert_eq!(
            app.core.borrow().status.as_ref().unwrap().text,
            format!("up:24,17:{id}")
        );

        // Clicking outside focuses the editor again.
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 30, 20));
        assert_eq!(app.core.borrow().focused_window_id(), None);
    }
}
