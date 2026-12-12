//! The application: wires the core, the plugin host, and the UI together.

use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use std::time::Duration;

use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind,
};
use ratatui::backend::Backend;
use ratatui::Terminal;

use crate::core::{Core, Prompt};
use crate::plugin::Host;
use crate::render::Op;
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
}

impl App {
    pub fn new(core: Rc<RefCell<Core>>, host: Host) -> Self {
        App {
            core,
            host,
            ops: Vec::new(),
            cursor: None,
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

            // Draw. The status line is core-owned and always drawn last so it
            // stays on top of whatever plugins produced.
            {
                let core = self.core.clone();
                let ops = &self.ops;
                let cursor = self.cursor;
                terminal.draw(|frame| {
                    let c = core.borrow();
                    ui::draw(frame, &c, ops, cursor);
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

    /// Handle one terminal event. Returns `false` when the app should exit.
    fn handle_event(&mut self, ev: Event) -> bool {
        match ev {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.handle_key(key),
            Event::Mouse(m) => self.handle_mouse(m),
            Event::Paste(text) => {
                self.core.borrow_mut().buffer.insert_str(&text);
                self.core.borrow_mut().ensure_cursor_visible();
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

        // Ctrl+P / Alt+X open the DScript command prompt.
        if is_command_prompt_key(&key) {
            self.core.borrow_mut().prompt = Some(Prompt::new());
            return;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let is_quit = ctrl && matches!(key.code, KeyCode::Char('q'));

        // Any key other than the quit sequence disarms a pending quit.
        if !is_quit {
            self.core.borrow_mut().quit_armed = false;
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
        // The prompt overlays the status line; ignore mouse while it's open.
        if self.core.borrow().prompt.is_some() {
            return;
        }
        let handled = match self.host.dispatch_mouse(&m) {
            Ok(h) => h,
            Err(e) => {
                log_error("mouse", &e);
                false
            }
        };
        // A click may move the cursor; keep it on screen. Wheel scrolling must
        // not be undone, so only re-clamp after a button press.
        if handled && matches!(m.kind, MouseEventKind::Down(_)) {
            self.core.borrow_mut().ensure_cursor_visible();
        }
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
