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

use crate::buffer::Buffer;
use crate::core::{Core, Prompt, Status};
use crate::plugin::Host;
use crate::render::{Op, WindowFrame};
use crate::search::SearchMode;
use crate::ui;
use crate::windows::{SplitDirection, WindowDirection};

/// Mouse drag state for resizing a vertical split boundary.
#[derive(Clone, Copy)]
struct ResizeDrag {
    left: Option<u32>,
    right: Option<u32>,
    last_col: u16,
}

/// Top-level editor state. The document lives in [`Core`], which is shared with
/// the Luau API; the host owns the plugin VM.
pub struct App {
    core: Rc<RefCell<Core>>,
    host: Host,
    /// Draw ops produced by plugins for the current frame.
    ops: Vec<Op>,
    /// Cursor position requested by plugins for the current frame.
    cursor: Option<(u16, u16)>,
    /// Draw output for each tiled window in the current frame.
    window_frames: Vec<WindowFrame>,
    /// Pane receiving a drag/up sequence started inside its content.
    mouse_capture: Option<Option<u32>>,
    /// Waiting for the key after Ctrl+W.
    window_prefix: bool,
    /// Active vertical-separator resize drag.
    resize: Option<ResizeDrag>,
    /// Last left click: (time, column, row, count) for double/triple click.
    last_click: Option<(Instant, u16, u16, u8)>,
}

impl App {
    pub fn new(core: Rc<RefCell<Core>>, host: Host) -> Self {
        let app = App {
            core,
            host,
            ops: Vec::new(),
            cursor: None,
            window_frames: Vec::new(),
            mouse_capture: None,
            window_prefix: false,
            resize: None,
            last_click: None,
        };
        app.attach_pending_editor_windows();
        app
    }

    /// Run until the user quits.
    pub fn run<B: Backend>(&mut self, terminal: &mut Terminal<B>) -> io::Result<()> {
        loop {
            if self.core.borrow().should_quit {
                break;
            }
            let size = terminal.size()?;
            {
                let mut core = self.core.borrow_mut();
                core.set_geometry(size.width, size.height);
                core.sync_to_focus();
            }
            self.attach_pending_editor_windows();
            self.drain_pending_window_closes();

            // Background plugins always render the root document pane.
            self.core.borrow_mut().switch_document(None);
            let root = self.core.borrow().root_content_rect();
            let root_width = root.width.max(1);
            let root_height = root.height.max(1);
            match self.host.dispatch_render(root_width, root_height) {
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
            self.core.borrow_mut().sync_to_focus();

            // Plugin windows render after the background plugins so they sit on
            // top, in bottom-to-top z-order.
            self.window_frames = self.render_windows();
            self.core.borrow_mut().sync_to_focus();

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

    /// Attach the built-in editor callbacks to windows opened by DScript.
    fn attach_pending_editor_windows(&self) {
        let ids = self.core.borrow_mut().take_pending_editor_windows();
        for id in ids {
            if self.core.borrow().window(id).is_none() {
                continue;
            }
            match self.host.attach_editor_window(id) {
                Ok(true) => {}
                Ok(false) => {}
                Err(e) => log_error(&format!("window {id} attach"), &e),
            }
        }
    }

    /// Run `on_close` for windows that DScript asked to close, then remove them.
    fn drain_pending_window_closes(&self) {
        let ids = self.core.borrow_mut().take_pending_window_closes();
        for id in ids {
            if self.core.borrow().window(id).is_none() {
                continue;
            }
            if let Err(e) = self.host.close_window(id) {
                log_error(&format!("window {id} close"), &e);
            }
            self.core.borrow_mut().close_window(id);
        }
        self.core.borrow_mut().sync_to_focus();
    }

    /// Run every window pane's `on_render` hook and collect draw output.
    fn render_windows(&mut self) -> Vec<WindowFrame> {
        let panes: Vec<(u32, u16, u16)> = {
            let core = self.core.borrow();
            core.panes()
                .panes
                .into_iter()
                .filter_map(|pane| {
                    let id = pane.id?;
                    Some((id, pane.content.width, pane.content.height))
                })
                .collect()
        };

        let mut frames = Vec::new();
        for (id, width, height) in panes {
            if width == 0 || height == 0 {
                continue;
            }

            // Editor panes render their own document; plugin panes render
            // against the focused document.
            let target = {
                let core = self.core.borrow();
                if core.window_has_document(id) {
                    Some(id)
                } else {
                    core.current_document_id()
                }
            };
            self.core.borrow_mut().switch_document(target);

            match self.host.dispatch_window_render(id, width, height) {
                Ok((ops, cursor)) => frames.push(WindowFrame {
                    id: Some(id),
                    ops,
                    cursor,
                }),
                Err(e) => log_error(&format!("window {id} render"), &e),
            }
            self.core.borrow_mut().sync_to_focus();
        }
        frames
    }

    /// Close the focused window, refusing when an editor window is dirty.
    fn close_focused_window(&mut self, force: bool) {
        let Some(id) = self.core.borrow().focused_window_id() else {
            self.core.borrow_mut().status = Some(Status {
                text: "No window to close".to_string(),
                is_error: true,
            });
            return;
        };

        if !force && self.core.borrow().window_dirty(id) {
            self.core.borrow_mut().status = Some(Status {
                text: "Unsaved changes — save first, or use close!".to_string(),
                is_error: true,
            });
            return;
        }

        if let Err(e) = self.host.close_window(id) {
            log_error(&format!("window {id} close"), &e);
        }
        self.core.borrow_mut().close_window(id);
        self.core.borrow_mut().sync_to_focus();
        self.core.borrow_mut().status = Some(Status {
            text: "Closed window".to_string(),
            is_error: false,
        });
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

        if self.window_prefix {
            self.window_prefix = false;
            self.handle_window_prefix(key);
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
                Ok(true) => {
                    self.core.borrow_mut().sync_to_focus();
                    return;
                }
                Ok(false) => {}
                Err(e) => log_error(&format!("window {id} key"), &e),
            }
            self.core.borrow_mut().sync_to_focus();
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
        if ctrl && shift && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S')) {
            let (saved, errors) = self.core.borrow_mut().save_all();
            self.core.borrow_mut().status = Some(Status {
                text: if !errors.is_empty() {
                    format!("Saved {saved}; failed: {}", errors.join("; "))
                } else if saved == 0 {
                    "No changes to save".to_string()
                } else {
                    format!("Saved {saved} document(s)")
                },
                is_error: !errors.is_empty(),
            });
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S')) {
            self.core.borrow_mut().handle_save();
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('n') | KeyCode::Char('N')) {
            self.new_empty_window(SplitDirection::Horizontal);
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('w') | KeyCode::Char('W')) {
            self.window_prefix = true;
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            let backwards = shift || matches!(key.code, KeyCode::BackTab);
            self.core.borrow_mut().cycle_windows(backwards);
            self.core.borrow_mut().sync_to_focus();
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

    fn handle_window_prefix(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {}
            KeyCode::Char('h') | KeyCode::Left => self.focus_direction(WindowDirection::Left),
            KeyCode::Char('j') | KeyCode::Down => self.focus_direction(WindowDirection::Down),
            KeyCode::Char('k') | KeyCode::Up => self.focus_direction(WindowDirection::Up),
            KeyCode::Char('l') | KeyCode::Right => self.focus_direction(WindowDirection::Right),
            KeyCode::Char('w') => {
                self.core.borrow_mut().cycle_windows(false);
                self.core.borrow_mut().sync_to_focus();
            }
            KeyCode::Char('W') => {
                self.core.borrow_mut().cycle_windows(true);
                self.core.borrow_mut().sync_to_focus();
            }
            KeyCode::Char('c') => self.close_focused_window(false),
            KeyCode::Char('o') => self.only_focused_window(),
            KeyCode::Char('+') => {
                self.core
                    .borrow_mut()
                    .resize_focused(SplitDirection::Horizontal, 1);
                self.core.borrow_mut().sync_to_focus();
            }
            KeyCode::Char('-') => {
                self.core
                    .borrow_mut()
                    .resize_focused(SplitDirection::Horizontal, -1);
                self.core.borrow_mut().sync_to_focus();
            }
            KeyCode::Char('>') => {
                self.core
                    .borrow_mut()
                    .resize_focused(SplitDirection::Vertical, 1);
                self.core.borrow_mut().sync_to_focus();
            }
            KeyCode::Char('<') => {
                self.core
                    .borrow_mut()
                    .resize_focused(SplitDirection::Vertical, -1);
                self.core.borrow_mut().sync_to_focus();
            }
            KeyCode::Char('=') => {
                self.core.borrow_mut().equalize_windows();
                self.core.borrow_mut().sync_to_focus();
                self.core.borrow_mut().status = Some(Status {
                    text: "Windows are equal".to_string(),
                    is_error: false,
                });
            }
            _ => {}
        }
    }

    fn focus_direction(&mut self, direction: WindowDirection) {
        if self.core.borrow_mut().focus_direction(direction) {
            self.core.borrow_mut().sync_to_focus();
        }
    }

    fn new_empty_window(&mut self, direction: SplitDirection) {
        let id = self
            .core
            .borrow_mut()
            .open_editor_window(Buffer::empty(), direction, true);
        self.core.borrow_mut().focus_window(id);
        self.core.borrow_mut().sync_to_focus();
        self.core.borrow_mut().status = Some(Status {
            text: "New window".to_string(),
            is_error: false,
        });
    }

    fn only_focused_window(&mut self) {
        let keep = self.core.borrow().focused_window_id();
        let ids: Vec<u32> = self
            .core
            .borrow()
            .windows()
            .iter()
            .map(|window| window.id)
            .filter(|id| Some(*id) != keep)
            .collect();
        for id in ids {
            if let Err(e) = self.host.close_window(id) {
                log_error(&format!("window {id} close"), &e);
            }
        }
        self.core.borrow_mut().only_window(keep);
        self.core.borrow_mut().sync_to_focus();
        self.core.borrow_mut().status = Some(Status {
            text: "Only window".to_string(),
            is_error: false,
        });
    }

    /// Handle a key while the command prompt is open.
    fn handle_prompt_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.core.borrow_mut().prompt = None;
            }
            KeyCode::Enter => self.run_prompt(),
            KeyCode::Tab => self.prompt_complete(),
            KeyCode::Up => self.prompt_history(-1),
            KeyCode::Down => self.prompt_history(1),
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

    /// Browse previously executed prompt commands. `delta` is -1 for older
    /// entries and 1 for newer entries.
    fn prompt_history(&mut self, delta: i32) {
        let mut core = self.core.borrow_mut();
        let history = core.prompt_history.clone();
        let Some(prompt) = core.prompt.as_mut() else {
            return;
        };
        if history.is_empty() {
            return;
        }

        let next = match (prompt.history_index, delta) {
            (None, -1) => Some(history.len() - 1),
            (None, _) => None,
            (Some(0), -1) => Some(0),
            (Some(index), -1) => Some(index - 1),
            (Some(index), 1) if index + 1 < history.len() => Some(index + 1),
            (Some(_), 1) => None,
            (Some(index), _) => Some(index),
        };

        match next {
            Some(index) => {
                if prompt.history_index.is_none() {
                    prompt.history_stash = Some(prompt.input.clone());
                }
                prompt.input = history[index].clone();
                prompt.cursor = prompt.input.chars().count();
                prompt.history_index = Some(index);
            }
            None => {
                prompt.input = prompt.history_stash.take().unwrap_or_default();
                prompt.cursor = prompt.input.chars().count();
                prompt.history_index = None;
            }
        }
        prompt.error = None;
    }

    /// Tab completion for command names and file paths in the prompt.
    fn prompt_complete(&mut self) {
        let (input, cursor) = {
            let core = self.core.borrow();
            let Some(prompt) = &core.prompt else {
                return;
            };
            (prompt.input.clone(), prompt.cursor)
        };

        let chars: Vec<char> = input.chars().collect();
        let (start, end) = token_bounds(&chars, cursor);
        let token: String = chars[start..end].iter().collect();
        let candidates = if start == 0 {
            command_candidates(&token)
        } else {
            path_candidates(&token)
        };
        if candidates.is_empty() {
            return;
        }

        let next = candidates
            .iter()
            .position(|candidate| candidate == &token)
            .map(|index| (index + 1) % candidates.len())
            .unwrap_or(0);
        let mut replacement = candidates[next].clone();
        if start == 0 && candidates.len() == 1 {
            replacement.push(' ');
        }

        let mut new_input: String = chars[..start].iter().collect();
        new_input.push_str(&replacement);
        new_input.extend(chars[end..].iter());
        let new_cursor = start + replacement.chars().count();

        let mut core = self.core.borrow_mut();
        if let Some(prompt) = core.prompt.as_mut() {
            prompt.input = new_input;
            prompt.cursor = new_cursor;
            prompt.error = None;
            prompt.stop_history();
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

        {
            let mut core = self.core.borrow_mut();
            if core.prompt_history.last().map(String::as_str) != Some(source.as_str()) {
                core.prompt_history.push(source.clone());
            }
        }

        let result = {
            let mut core = self.core.borrow_mut();
            crate::script::run(&source, &mut core)
        };
        self.core.borrow_mut().sync_to_focus();
        self.drain_pending_window_closes();

        if let Err(e) = result {
            // Keep the prompt open so the user can fix the command.
            let mut core = self.core.borrow_mut();
            let mut prompt = Prompt::new();
            prompt.input = source;
            prompt.cursor = prompt.input.chars().count();
            prompt.error = Some(e.to_string());
            core.prompt = Some(prompt);
        }
    }

    fn handle_mouse(&mut self, m: MouseEvent) {
        // Prompts overlay the command line; ignore mouse while one is open.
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

        // Dragging a vertical separator resizes the two panes it separates.
        if is_down && self.vertical_separator_at(m.column, m.row) {
            let left = self
                .core
                .borrow()
                .window_at(m.column.saturating_sub(1), m.row);
            let right = self
                .core
                .borrow()
                .window_at(m.column.saturating_add(1), m.row);
            if let (Some(left), Some(right)) = (left, right) {
                self.resize = Some(ResizeDrag {
                    left,
                    right,
                    last_col: m.column,
                });
                return;
            }
        }
        if is_drag {
            if let Some(resize) = self.resize {
                let delta = m.column as i32 - resize.last_col as i32;
                if delta != 0 {
                    self.core
                        .borrow_mut()
                        .resize_between(resize.left, resize.right, delta);
                    if let Some(resize) = self.resize.as_mut() {
                        resize.last_col = m.column;
                    }
                }
                return;
            }
        }
        if is_up && self.resize.take().is_some() {
            return;
        }

        // Drag/up events stay captured by the pane where the press began.
        let pointer_pane = self.core.borrow().window_at(m.column, m.row);
        let target = if is_drag || is_up {
            self.mouse_capture.or(pointer_pane)
        } else {
            pointer_pane
        };

        let Some(pane) = target else {
            self.mouse_capture = None;
            return;
        };

        if is_down {
            self.core.borrow_mut().focus_pane(pane);
        }

        let target_context = {
            let core = self.core.borrow();
            match pane {
                Some(id) if core.window_has_document(id) => Some(id),
                _ => None,
            }
        };
        self.core.borrow_mut().switch_document(target_context);

        let content = self.core.borrow().pane_content_rect(pane);
        if let Some(content) = content {
            let inside_content = m.column >= content.x
                && m.column < content.x + content.width
                && m.row >= content.y
                && m.row < content.y + content.height;
            let captured = self.mouse_capture == Some(pane);

            if inside_content || captured {
                if is_down && inside_content {
                    self.mouse_capture = Some(pane);
                }
                let x = m.column as i64 - content.x as i64;
                let y = m.row as i64 - content.y as i64;
                if let Some(id) = pane {
                    if let Err(e) = self.host.dispatch_window_mouse(id, &m, x, y, clicks) {
                        log_error(&format!("window {id} mouse"), &e);
                    }
                } else {
                    let mut event = m;
                    event.column = m.column.saturating_sub(content.x);
                    event.row = m.row.saturating_sub(content.y);
                    if let Err(e) = self.host.dispatch_mouse(&event, clicks) {
                        log_error("mouse", &e);
                    }
                }
                if is_up || pane.is_some_and(|id| self.core.borrow().window(id).is_none()) {
                    self.mouse_capture = None;
                }
            }
        } else {
            self.mouse_capture = None;
        }

        self.core.borrow_mut().sync_to_focus();
        self.core.borrow_mut().ensure_cursor_visible();
    }

    /// Whether `(x, y)` is on a vertical split separator.
    fn vertical_separator_at(&self, x: u16, y: u16) -> bool {
        self.core
            .borrow()
            .panes()
            .separators
            .iter()
            .any(|separator| {
                x >= separator.x
                    && x < separator.x.saturating_add(separator.width)
                    && y >= separator.y
                    && y < separator.y.saturating_add(separator.height)
            })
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

/// Character range of the whitespace-delimited token containing `cursor`.
fn token_bounds(chars: &[char], cursor: usize) -> (usize, usize) {
    let cursor = cursor.min(chars.len());
    let mut start = cursor;
    while start > 0 && !chars[start - 1].is_whitespace() {
        start -= 1;
    }
    let mut end = cursor;
    while end < chars.len() && !chars[end].is_whitespace() {
        end += 1;
    }
    (start, end)
}

fn command_candidates(token: &str) -> Vec<String> {
    crate::script::COMMANDS
        .iter()
        .filter(|command| command.starts_with(token))
        .map(|command| command.to_string())
        .collect()
}

fn path_candidates(token: &str) -> Vec<String> {
    let (dir_token, prefix) = match token.rfind('/') {
        Some(index) => (&token[..=index], &token[index + 1..]),
        None => ("", token),
    };
    let read_dir = if dir_token.is_empty() {
        ".".to_string()
    } else {
        crate::script::expand_path(dir_token)
    };
    let Ok(entries) = std::fs::read_dir(&read_dir) else {
        return Vec::new();
    };

    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(prefix) {
            continue;
        }
        let mut candidate = String::from(dir_token);
        candidate.push_str(&name);
        if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            candidate.push('/');
        }
        candidates.push(candidate);
    }
    candidates.sort();
    candidates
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
                  title = "W",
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
                  title = "W",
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
        let content = app.core.borrow().pane_content_rect(Some(id)).unwrap();
        let root = app.core.borrow().pane_content_rect(None).unwrap();

        let point = (content.x + 1, content.y + 1);
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            point.0,
            point.1,
        ));
        assert_eq!(
            app.core.borrow().status.as_ref().unwrap().text,
            format!("down:1,1:{id}")
        );

        // Drags stay captured even after leaving the pane.
        let outside = (root.x + 2, root.y + 2);
        let expected_x = outside.0 as i64 - content.x as i64;
        let expected_y = outside.1 as i64 - content.y as i64;
        app.handle_mouse(mouse(
            MouseEventKind::Drag(MouseButton::Left),
            outside.0,
            outside.1,
        ));
        assert_eq!(
            app.core.borrow().status.as_ref().unwrap().text,
            format!("drag:{expected_x},{expected_y}:{id}")
        );
        assert_eq!(app.core.borrow().focused_window_id(), Some(id));

        app.handle_mouse(mouse(
            MouseEventKind::Up(MouseButton::Left),
            outside.0,
            outside.1,
        ));
        assert_eq!(
            app.core.borrow().status.as_ref().unwrap().text,
            format!("up:{expected_x},{expected_y}:{id}")
        );

        // Clicking the root pane focuses the editor again.
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            root.x + 1,
            root.y + 1,
        ));
        assert_eq!(app.core.borrow().focused_window_id(), None);
    }

    #[test]
    fn prompt_completes_commands_and_browses_history() {
        let mut app = app_with("return {}");
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        for c in "ec".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty()));
        }
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::empty()));
        assert_eq!(app.core.borrow().prompt.as_ref().unwrap().input, "echo ");

        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for c in "echo one".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty()));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()));
        assert_eq!(app.core.borrow().status.as_ref().unwrap().text, "one");

        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::empty()));
        assert_eq!(app.core.borrow().prompt.as_ref().unwrap().input, "echo one");
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::empty()));
        assert_eq!(app.core.borrow().prompt.as_ref().unwrap().input, "");
    }

    #[test]
    fn prompt_completes_file_paths() {
        let dir = std::env::temp_dir().join("dao-app-complete");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hello.txt"), "hi\n").unwrap();

        let mut app = app_with("return {}");
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        let prefix = format!("open {}/he", dir.display());
        for c in prefix.chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty()));
        }
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::empty()));
        let input = app.core.borrow().prompt.as_ref().unwrap().input.clone();
        assert!(input.ends_with("hello.txt"), "{input}");
    }

    #[test]
    fn opening_files_switches_edit_context_and_keeps_history() {
        let dir = std::env::temp_dir().join("dao-app-multiwindow");
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        std::fs::write(&a, "one\n").unwrap();
        std::fs::write(&b, "two\n").unwrap();

        let mut app = app_with("return {}");
        crate::script::run(&format!("open {}", a.display()), &mut app.core.borrow_mut()).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::empty()));
        assert_eq!(app.core.borrow().buffer.line(0), "Xone");

        crate::script::run(&format!("open {}", b.display()), &mut app.core.borrow_mut()).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::empty()));
        assert_eq!(app.core.borrow().buffer.line(0), "Ytwo");
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(app.core.borrow().buffer.line(0), "two");

        // Ctrl+Tab cycles through the tiled panes in layout order:
        // b, a, root.
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL));
        assert_eq!(app.core.borrow().buffer.line(0), "Xone");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL));
        assert_eq!(app.core.borrow().buffer.line(0), "base");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL));
        assert_eq!(app.core.borrow().buffer.line(0), "two");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::CONTROL));
        assert_eq!(app.core.borrow().buffer.line(0), "Xone");

        // Save, then Ctrl+W c closes the focused window.
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::empty()));
        assert_eq!(app.core.borrow().window_count(), 1);
    }
}
