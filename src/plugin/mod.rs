//! The Luau plugin host.
//!
//! Dao loads a set of Luau plugins at startup. Each plugin is a chunk that
//! returns a table with optional lifecycle hooks:
//!
//! | Hook | Signature | Purpose |
//! | --- | --- | --- |
//! | `on_load()` | `function()` | Called once after registration. |
//! | `on_render(canvas)` | `function(canvas)` | Draw each frame. |
//! | `on_key(key)` | `function(key) -> boolean` | Handle a key press; return `true` to consume it. |
//! | `on_mouse(mouse)` | `function(mouse) -> boolean` | Handle a mouse event; return `true` to consume it. |
//!
//! Plugins are dispatched in reverse registration order for input (later
//! plugins get first chance) and in registration order for rendering (earlier
//! plugins draw first). The host itself only brokers these calls; all drawing
//! and input behaviour lives in plugins.

pub mod api;

use std::cell::RefCell;
use std::rc::Rc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use mlua::{Function, Lua, Result as LuaResult, Table, Value};

use crate::core::Core;
use crate::render::Op;

/// Luau code that keeps the plugin list and dispatches hooks. Kept tiny and
/// separate from the Rust side so the dispatch policy is easy to read and change.
const BOOTSTRAP: &str = r#"
local plugins = {}
__dao_windows = {}

function __dao_register(p)
  if type(p) ~= "table" then
    error("plugin must return a table, got " .. type(p), 2)
  end
  table.insert(plugins, p)
  if p.on_load then p.on_load() end
end

function __dao_render(canvas)
  for _, p in ipairs(plugins) do
    if p.on_render then p.on_render(canvas) end
  end
end

function __dao_key(key)
  for i = #plugins, 1, -1 do
    local p = plugins[i]
    if p.on_key and p.on_key(key) then return true end
  end
  return false
end

function __dao_mouse(mouse)
  for i = #plugins, 1, -1 do
    local p = plugins[i]
    if p.on_mouse and p.on_mouse(mouse) then return true end
  end
  return false
end

function __dao_window_render(id, canvas)
  local h = __dao_windows[id]
  if h and h.on_render then h.on_render(canvas) end
end

function __dao_window_key(id, key)
  local h = __dao_windows[id]
  if h and h.on_key then return h.on_key(key) end
  return false
end

function __dao_window_mouse(id, mouse)
  local h = __dao_windows[id]
  if h and h.on_mouse then return h.on_mouse(mouse) end
  return false
end

function __dao_window_close(id)
  local h = __dao_windows[id]
  __dao_windows[id] = nil
  if h and h.on_close then h.on_close() end
end
"#;

/// Owns the Luau VM and the registered plugins.
pub struct Host {
    lua: Lua,
}

impl Host {
    /// Create the VM, install the `dao` API, and load the dispatch bootstrap.
    pub fn new(core: Rc<RefCell<Core>>) -> LuaResult<Self> {
        let lua = Lua::new();
        api::install(&lua, core)?;
        lua.load(BOOTSTRAP).set_name("@dao/bootstrap").exec()?;
        Ok(Host { lua })
    }

    /// Load a plugin from source. The chunk must `return` a plugin table.
    pub fn load_plugin(&self, name: &str, source: &str) -> LuaResult<()> {
        let value: Value = self.lua.load(source).set_name(format!("@{name}")).eval()?;
        let register: Function = self.lua.globals().get("__dao_register")?;
        register.call::<()>(value)
    }

    /// Run every plugin's `on_render` and collect the resulting draw ops and
    /// cursor position.
    pub fn dispatch_render(
        &self,
        width: u16,
        height: u16,
    ) -> LuaResult<(Vec<Op>, Option<(u16, u16)>)> {
        let canvas = self.lua.create_userdata(api::Canvas::new(width, height))?;
        let render: Function = self.lua.globals().get("__dao_render")?;
        render.call::<()>(canvas.clone())?;
        let c = canvas.borrow::<api::Canvas>()?;
        Ok((c.ops.clone(), c.cursor))
    }

    /// Offer a key press to the plugins. Returns whether one consumed it.
    pub fn dispatch_key(&self, key: &KeyEvent) -> LuaResult<bool> {
        let t = self.key_table(key)?;
        let f: Function = self.lua.globals().get("__dao_key")?;
        f.call::<bool>(t)
    }

    /// Offer a mouse event to the plugins. `clicks` is the rapid-click count
    /// (1 = single, 2 = double, 3 = triple) for button-down events.
    pub fn dispatch_mouse(&self, m: &MouseEvent, clicks: u8) -> LuaResult<bool> {
        let t = self.mouse_table(m, m.column as i64, m.row as i64, clicks)?;
        let f: Function = self.lua.globals().get("__dao_mouse")?;
        f.call::<bool>(t)
    }

    /// Render one plugin window's content into a fresh canvas.
    pub fn dispatch_window_render(
        &self,
        id: u32,
        width: u16,
        height: u16,
    ) -> LuaResult<(Vec<Op>, Option<(u16, u16)>)> {
        let canvas = self.lua.create_userdata(api::Canvas::new(width, height))?;
        let render: Function = self.lua.globals().get("__dao_window_render")?;
        render.call::<()>((id as i64, canvas.clone()))?;
        let c = canvas.borrow::<api::Canvas>()?;
        Ok((c.ops.clone(), c.cursor))
    }

    /// Attach the built-in editor plugin's window callbacks to an existing
    /// editor window. Returns `false` when the built-in plugin is disabled.
    pub fn attach_editor_window(&self, id: u32) -> LuaResult<bool> {
        let attach: Option<Function> = self.lua.globals().get("__dao_editor_attach")?;
        if let Some(attach) = attach {
            attach.call::<()>(id as i64)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Run a window's `on_close` handler and forget its callbacks.
    pub fn close_window(&self, id: u32) -> LuaResult<()> {
        let close: Function = self.lua.globals().get("__dao_window_close")?;
        close.call::<()>(id as i64)
    }

    /// Offer a key to a focused window. Returns whether the window consumed it.
    pub fn dispatch_window_key(&self, id: u32, key: &KeyEvent) -> LuaResult<bool> {
        let t = self.key_table(key)?;
        let f: Function = self.lua.globals().get("__dao_window_key")?;
        f.call::<bool>((id as i64, t))
    }

    /// Offer a mouse event to a window with content-relative coordinates.
    /// Coordinates may be negative during a drag that leaves the content area.
    pub fn dispatch_window_mouse(
        &self,
        id: u32,
        m: &MouseEvent,
        x: i64,
        y: i64,
        clicks: u8,
    ) -> LuaResult<bool> {
        let t = self.mouse_table(m, x, y, clicks)?;
        t.set("window", id as i64)?;
        t.set("screen_x", m.column as i64)?;
        t.set("screen_y", m.row as i64)?;
        let f: Function = self.lua.globals().get("__dao_window_mouse")?;
        f.call::<bool>((id as i64, t))
    }

    fn key_table(&self, key: &KeyEvent) -> LuaResult<Table> {
        let t = self.lua.create_table()?;
        let (code, ch) = key_code_name(key.code);
        t.set("code", code)?;
        if let Some(c) = ch {
            t.set("char", c.to_string())?;
        }
        t.set("ctrl", key.modifiers.contains(KeyModifiers::CONTROL))?;
        t.set("alt", key.modifiers.contains(KeyModifiers::ALT))?;
        t.set("shift", key.modifiers.contains(KeyModifiers::SHIFT))?;
        Ok(t)
    }

    fn mouse_table(&self, m: &MouseEvent, x: i64, y: i64, clicks: u8) -> LuaResult<Table> {
        let t = self.lua.create_table()?;
        let (kind, button) = mouse_kind_name(m.kind);
        t.set("kind", kind)?;
        if let Some(b) = button {
            t.set("button", b)?;
        }
        t.set("x", x)?;
        t.set("y", y)?;
        t.set("clicks", clicks as i64)?;
        t.set("ctrl", m.modifiers.contains(KeyModifiers::CONTROL))?;
        t.set("alt", m.modifiers.contains(KeyModifiers::ALT))?;
        t.set("shift", m.modifiers.contains(KeyModifiers::SHIFT))?;
        Ok(t)
    }
}

fn key_code_name(code: KeyCode) -> (&'static str, Option<char>) {
    match code {
        KeyCode::Char(c) => ("char", Some(c)),
        KeyCode::Enter => ("enter", None),
        KeyCode::Backspace => ("backspace", None),
        KeyCode::Delete => ("delete", None),
        KeyCode::Left => ("left", None),
        KeyCode::Right => ("right", None),
        KeyCode::Up => ("up", None),
        KeyCode::Down => ("down", None),
        KeyCode::Home => ("home", None),
        KeyCode::End => ("end", None),
        KeyCode::PageUp => ("pageup", None),
        KeyCode::PageDown => ("pagedown", None),
        KeyCode::Tab => ("tab", None),
        KeyCode::BackTab => ("backtab", None),
        KeyCode::Esc => ("esc", None),
        KeyCode::Insert => ("insert", None),
        _ => ("other", None),
    }
}

fn mouse_kind_name(kind: MouseEventKind) -> (&'static str, Option<&'static str>) {
    match kind {
        MouseEventKind::Down(b) => ("down", Some(button_name(b))),
        MouseEventKind::Up(b) => ("up", Some(button_name(b))),
        MouseEventKind::Drag(b) => ("drag", Some(button_name(b))),
        MouseEventKind::Moved => ("moved", None),
        MouseEventKind::ScrollUp => ("scroll_up", None),
        MouseEventKind::ScrollDown => ("scroll_down", None),
        MouseEventKind::ScrollLeft => ("scroll_left", None),
        MouseEventKind::ScrollRight => ("scroll_right", None),
    }
}

fn button_name(b: MouseButton) -> &'static str {
    match b {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;
    use crate::windows::SplitDirection;

    fn host_with(source: &str) -> (Host, Rc<RefCell<Core>>) {
        let mut buffer = Buffer::empty();
        buffer.insert_str("hello\nworld");
        let core = Rc::new(RefCell::new(Core::new(buffer)));
        let host = Host::new(core.clone()).unwrap();
        host.load_plugin("test.luau", source).unwrap();
        (host, core)
    }

    fn host_with_text(text: &str, source: &str) -> (Host, Rc<RefCell<Core>>) {
        let mut buffer = Buffer::empty();
        buffer.insert_str(text);
        let core = Rc::new(RefCell::new(Core::new(buffer)));
        let host = Host::new(core.clone()).unwrap();
        host.load_plugin("test.luau", source).unwrap();
        (host, core)
    }

    #[test]
    fn plugin_can_read_buffer_and_draw() {
        let (host, _core) = host_with(
            r##"
            return {
              on_render = function(canvas)
                canvas:text(1, 2, dao.buffer.line(0), { fg = "#ff0000" })
              end,
            }
            "##,
        );

        let (ops, cursor) = host.dispatch_render(20, 10).unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].text, "hello");
        assert_eq!((ops[0].x, ops[0].y), (1, 2));
        assert!(cursor.is_none());
    }

    #[test]
    fn plugin_can_move_cursor() {
        let (host, core) = host_with(
            r#"
            return {
              on_render = function(canvas)
                dao.set_cursor(1, 3)
                canvas:set_cursor(5, 5)
              end,
            }
            "#,
        );

        let (_ops, cursor) = host.dispatch_render(20, 10).unwrap();
        assert_eq!(cursor, Some((5, 5)));
        let c = core.borrow();
        assert_eq!((c.buffer.row, c.buffer.col), (1, 3));
    }

    #[test]
    fn plugin_can_consume_keys() {
        let (host, _core) = host_with(
            r#"
            return {
              on_key = function(k)
                if k.code == "char" and k.char == "x" then return true end
                return false
              end,
            }
            "#,
        );

        let x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::empty());
        let y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty());
        assert!(host.dispatch_key(&x).unwrap());
        assert!(!host.dispatch_key(&y).unwrap());
    }

    #[test]
    fn plugin_receives_mouse_events() {
        let (host, core) = host_with(
            r#"
            return {
              on_mouse = function(m)
                if m.kind == "down" and m.button == "left" then
                  dao.set_cursor(m.y, m.x)
                  return true
                end
                return false
              end,
            }
            "#,
        );

        let ev = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 2,
            row: 1,
            modifiers: KeyModifiers::empty(),
        };
        assert!(host.dispatch_mouse(&ev, 1).unwrap());
        let c = core.borrow();
        assert_eq!((c.buffer.row, c.buffer.col), (1, 2));
    }

    #[test]
    fn plugin_can_run_dscript_and_see_errors() {
        let (host, core) = host_with(
            r##"
            return {
              on_render = function(canvas)
                local ok = dao.ds.run("goto 2 2")
                local ok2, err = dao.ds.run("bogus")
                canvas:text(0, 0, tostring(ok) .. "|" .. tostring(ok2) .. "|" .. tostring(err))
              end,
            }
            "##,
        );

        let (ops, _) = host.dispatch_render(60, 10).unwrap();
        assert_eq!(ops.len(), 1);
        assert!(ops[0].text.starts_with("true|false|"), "{}", ops[0].text);
        assert!(
            ops[0].text.contains("unknown command 'bogus'"),
            "{}",
            ops[0].text
        );

        let c = core.borrow();
        assert_eq!((c.buffer.row, c.buffer.col), (1, 1));
    }

    #[test]
    fn plugin_can_read_options() {
        let (host, core) = host_with(
            r##"
            return {
              on_render = function(canvas)
                canvas:text(0, 0, tostring(dao.options.get("tab_width")))
              end,
            }
            "##,
        );
        let (ops, _) = host.dispatch_render(20, 5).unwrap();
        assert_eq!(ops[0].text, "4");
        let _ = core;
    }

    #[test]
    fn plugin_can_manipulate_selection_and_clipboard() {
        let (host, core) = host_with(
            r##"
            return {
              on_render = function(canvas)
                dao.selection.set(0, 1, 0, 4)
                local sel = dao.selection.range()
                local copied = dao.copy()
                dao.selection.select_word(1, 0)
                canvas:text(0, 0, dao.selection.text() .. "|" .. tostring(sel.start_col)
                  .. "|" .. tostring(copied) .. "|" .. tostring(dao.clipboard.get()))
              end,
            }
            "##,
        );

        let (ops, _) = host.dispatch_render(80, 10).unwrap();
        // Buffer is "hello\nworld": chars 1..4 are "ell", and (1,0) starts "world".
        assert_eq!(ops[0].text, "world|1|ell|ell", "{}", ops[0].text);
        let c = core.borrow();
        assert_eq!(c.selected_text().as_deref(), Some("world"));
    }

    #[test]
    fn plugin_can_use_history_and_search() {
        let (host, core) = host_with(
            r##"
            return {
              on_render = function(canvas)
                local n = dao.search.find("o")
                local ok = dao.search.next()
                local sel = dao.selection.text()
                local replaced = dao.search.replace_all("o", "0")
                local undone = dao.history.undo()
                canvas:text(0, 0, n .. "|" .. tostring(ok) .. "|" .. sel .. "|"
                  .. replaced .. "|" .. tostring(undone))
              end,
            }
            "##,
        );

        let (ops, _) = host.dispatch_render(80, 10).unwrap();
        // "hello\nworld": two "o" matches; next selects the first; replace_all
        // changes both; undo restores the buffer.
        assert_eq!(ops[0].text, "2|true|o|2|true", "{}", ops[0].text);
        let c = core.borrow();
        assert_eq!(c.buffer.line(0), "hello");
        assert_eq!(c.buffer.line(1), "world");
    }

    #[test]
    fn plugin_can_use_multicursors() {
        let (host, core) = host_with(
            r##"
            return {
              on_render = function(canvas)
                dao.cursors.add(1, 0)
                local list = dao.cursors.list()
                local count = dao.cursors.count()
                local first_row = list[1].row
                dao.cursors.clear()
                local after = dao.cursors.count()
                canvas:text(0, 0, count .. "|" .. first_row .. "|" .. after)
              end,
            }
            "##,
        );

        let (ops, _) = host.dispatch_render(40, 10).unwrap();
        assert_eq!(ops[0].text, "2|1|1", "{}", ops[0].text);
        let c = core.borrow();
        assert_eq!(c.cursor_count(), 1);
    }

    #[test]
    fn plugin_can_configure_folding() {
        let (host, core) = host_with_text(
            "a\n\tb\n\tc\nd",
            r##"
            return {
              on_render = function(canvas)
                dao.folding.set_enabled(true)
                local before = #dao.folding.visible_rows()
                local ok = dao.folding.toggle(0)
                local after = #dao.folding.visible_rows()
                local hidden = dao.folding.display_row(2)
                local regions = #dao.folding.regions()
                dao.folding.use_builtin()
                canvas:text(0, 0, before .. "|" .. tostring(ok) .. "|" .. after
                  .. "|" .. tostring(hidden) .. "|" .. regions)
              end,
            }
            "##,
        );

        let (ops, _) = host.dispatch_render(40, 10).unwrap();
        assert_eq!(ops[0].text, "4|true|2|nil|1", "{}", ops[0].text);
        let c = core.borrow();
        assert!(c.folding.enabled);
    }

    #[test]
    fn plugin_can_install_custom_fold_ranges() {
        let (host, core) = host_with_text(
            "{\n  a\n  b\n}\nz",
            r##"
            return {
              on_render = function(canvas)
                dao.folding.set_ranges({
                  { start_row = 0, end_row = 3 },
                })
                local regions = dao.folding.regions()
                canvas:text(0, 0, tostring(#regions) .. "|" .. tostring(regions[1].start_row)
                  .. "|" .. tostring(regions[1].end_row))
              end,
            }
            "##,
        );

        let (ops, _) = host.dispatch_render(40, 10).unwrap();
        assert_eq!(ops[0].text, "1|0|3", "{}", ops[0].text);
        let c = core.borrow();
        assert_eq!(c.folding.custom.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn window_hooks_render_input_and_close() {
        let (host, core) = host_with(
            r##"
            local id
            return {
              on_load = function()
                id = dao.windows.create({
                  title = "Console",
                  on_render = function(canvas)
                    canvas:text(0, 0, "window body")
                    canvas:set_cursor(2, 1)
                  end,
                  on_key = function(k)
                    if k.code == "char" and k.char == "c" then
                      dao.windows.close(id)
                      return true
                    end
                    if k.code == "char" and k.char == "x" then
                      dao.status.set("window key", false)
                      return true
                    end
                    return false
                  end,
                  on_mouse = function(m)
                    dao.status.set(m.kind .. ":" .. m.x .. "," .. m.y .. ":" .. m.window, false)
                    return true
                  end,
                  on_close = function() dao.status.set("window closed", false) end,
                })
              end,
            }
            "##,
        );

        let id = {
            let c = core.borrow();
            assert_eq!(c.window_count(), 1);
            c.focused_window_id().unwrap()
        };

        let (ops, cursor) = host.dispatch_window_render(id, 18, 6).unwrap();
        assert_eq!(ops[0].text, "window body");
        assert_eq!(cursor, Some((2, 1)));

        let x = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::empty());
        assert!(host.dispatch_window_key(id, &x).unwrap());
        assert_eq!(core.borrow().status.as_ref().unwrap().text, "window key");

        let y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty());
        assert!(!host.dispatch_window_key(id, &y).unwrap());

        let ev = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 9,
            row: 4,
            modifiers: KeyModifiers::empty(),
        };
        assert!(host.dispatch_window_mouse(id, &ev, 3, 2, 1).unwrap());
        assert_eq!(
            core.borrow().status.as_ref().unwrap().text,
            format!("down:3,2:{id}")
        );

        let close = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::empty());
        assert!(host.dispatch_window_key(id, &close).unwrap());
        assert_eq!(core.borrow().status.as_ref().unwrap().text, "window closed");
        assert_eq!(core.borrow().window_count(), 0);
    }

    #[test]
    fn plugin_can_manage_window_geometry_and_focus() {
        let (host, core) = host_with(
            r##"
            return {
              on_render = function(canvas)
                local a = dao.windows.create({ title = "A", split = "horizontal" })
                local b = dao.windows.create({ title = "B", split = "vertical" })
                dao.windows.focus(a)
                dao.windows.set_title(a, "AA")
                local list = dao.windows.list()
                canvas:text(0, 0, tostring(dao.windows.count()) .. "|" .. tostring(dao.windows.focused())
                  .. "|" .. list[1].title .. "|" .. tostring(list[2].focused))
              end,
            }
            "##,
        );
        core.borrow_mut().set_geometry(80, 24);

        let (ops, _) = host.dispatch_render(80, 24).unwrap();
        assert_eq!(ops[0].text, "2|1|AA|false", "{}", ops[0].text);
        let c = core.borrow();
        assert_eq!(c.window(1).unwrap().title, "AA");
        assert!(c.pane_content_rect(Some(1)).is_some());
        assert_eq!(c.focused_window_id(), Some(1));
    }

    #[test]
    fn plugin_can_cycle_window_focus() {
        let (host, _core) = host_with(
            r##"
            return {
              on_render = function(canvas)
                dao.windows.create({ title = "A" })
                dao.windows.create({ title = "B" })
                dao.windows.cycle()
                local editor = dao.windows.focused()
                dao.windows.cycle()
                local first = dao.windows.focused()
                dao.windows.cycle(true)
                local back_to_editor = dao.windows.focused()
                canvas:text(0, 0, tostring(editor) .. "|" .. tostring(first) .. "|" .. tostring(back_to_editor))
              end,
            }
            "##,
        );

        let (ops, _) = host.dispatch_render(40, 12).unwrap();
        assert_eq!(ops[0].text, "1|nil|1", "{}", ops[0].text);
    }

    #[test]
    fn builtin_editor_renders_editor_windows() {
        let (host, core) = host_with("return {}");
        host.load_plugin(
            "builtin/editor.luau",
            include_str!("../plugins/editor.luau"),
        )
        .unwrap();

        let mut buffer = Buffer::empty();
        buffer.insert_str("window text");
        let (id, width, height) = {
            let mut core = core.borrow_mut();
            let id = core.open_editor_window(buffer, SplitDirection::Horizontal, true);
            core.switch_document(Some(id));
            let content = core.pane_content_rect(Some(id)).unwrap();
            (id, content.width, content.height)
        };

        assert!(host.attach_editor_window(id).unwrap());
        let (ops, cursor) = host.dispatch_window_render(id, width, height).unwrap();
        assert!(
            ops.iter().any(|op| op.text.contains("window text")),
            "{ops:?}"
        );
        assert!(cursor.is_some());
    }

    #[test]
    fn builtin_editor_expands_tabs_to_tab_stops() {
        let (host, core) = host_with("return {}");
        host.load_plugin(
            "builtin/editor.luau",
            include_str!("../plugins/editor.luau"),
        )
        .unwrap();

        let mut buffer = Buffer::empty();
        buffer.insert_str("a\tb");
        let (id, width, height) = {
            let mut core = core.borrow_mut();
            let id = core.open_editor_window(buffer, SplitDirection::Horizontal, true);
            core.switch_document(Some(id));
            let content = core.pane_content_rect(Some(id)).unwrap();
            (id, content.width, content.height)
        };
        assert!(host.attach_editor_window(id).unwrap());

        let (ops, _) = host.dispatch_window_render(id, width, height).unwrap();
        assert!(ops.iter().any(|op| op.text.contains("a   b")), "{ops:?}");
    }

    #[test]
    fn builtin_editor_renders_list_markers() {
        let (host, core) = host_with("return {}");
        host.load_plugin(
            "builtin/editor.luau",
            include_str!("../plugins/editor.luau"),
        )
        .unwrap();
        core.borrow_mut().set_option("list", "on");

        let mut buffer = Buffer::empty();
        buffer.insert_str("a b\tc ");
        let (id, width, height) = {
            let mut core = core.borrow_mut();
            let id = core.open_editor_window(buffer, SplitDirection::Horizontal, true);
            core.switch_document(Some(id));
            let content = core.pane_content_rect(Some(id)).unwrap();
            (id, content.width, content.height)
        };
        assert!(host.attach_editor_window(id).unwrap());

        let (ops, _) = host.dispatch_window_render(id, width, height).unwrap();
        assert!(ops.iter().any(|op| op.text == "·"), "{ops:?}");
        assert!(ops.iter().any(|op| op.text == "→"), "{ops:?}");
        assert!(
            ops.iter().any(|op| op.text == "·" && op.style.bg.is_some()),
            "{ops:?}"
        );
    }
}
