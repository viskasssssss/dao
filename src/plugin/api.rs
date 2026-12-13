//! The `dao` Luau API exposed to plugins.
//!
//! This module builds the global `dao` table (buffer/view/cursor/status access)
//! and the `Canvas` userdata that plugins draw onto during a render pass.
//!
//! All coordinates and indices are 0-based. Lines are exposed by index; use
//! `dao.buffer.line_count()` to know the valid range.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Function, Lua, Result as LuaResult, Table, UserData, UserDataMethods, Value};
use ratatui::style::Color;

use crate::core::{self, Core};
use crate::render::{Op, StyleSpec};

/// Install the global `dao` table and its functions.
pub fn install(lua: &Lua, core: Rc<RefCell<Core>>) -> LuaResult<()> {
    let dao = lua.create_table()?;
    dao.set("version", env!("CARGO_PKG_VERSION"))?;

    // --- dao.buffer ------------------------------------------------------
    let buffer = lua.create_table()?;
    {
        let c = core.clone();
        buffer.set(
            "line_count",
            lua.create_function(move |_, ()| Ok(c.borrow().buffer.line_count() as i64))?,
        )?;
    }
    {
        let c = core.clone();
        buffer.set(
            "line",
            lua.create_function(move |_, i: i64| {
                let c = c.borrow();
                Ok(c.buffer.line_or_empty(i.max(0) as usize).to_string())
            })?,
        )?;
    }
    {
        let c = core.clone();
        buffer.set(
            "line_len",
            lua.create_function(move |_, i: i64| {
                Ok(c.borrow().buffer.line_len(i.max(0) as usize) as i64)
            })?,
        )?;
    }
    {
        let c = core.clone();
        buffer.set(
            "subline",
            lua.create_function(move |_, (i, start, len): (i64, i64, i64)| {
                let c = c.borrow();
                Ok(c.buffer.subline(
                    i.max(0) as usize,
                    start.max(0) as usize,
                    len.max(0) as usize,
                ))
            })?,
        )?;
    }
    {
        let c = core.clone();
        buffer.set(
            "path",
            lua.create_function(move |_, ()| Ok(c.borrow().buffer.path.clone()))?,
        )?;
    }
    {
        let c = core.clone();
        buffer.set(
            "dirty",
            lua.create_function(move |_, ()| Ok(c.borrow().buffer.dirty))?,
        )?;
    }
    dao.set("buffer", buffer)?;

    // --- dao.cursor / dao.set_cursor ------------------------------------
    {
        let c = core.clone();
        dao.set(
            "cursor",
            lua.create_function(move |_, ()| {
                let c = c.borrow();
                Ok((c.buffer.row as i64, c.buffer.col as i64))
            })?,
        )?;
    }
    {
        let c = core.clone();
        dao.set(
            "set_cursor",
            lua.create_function(move |_, (row, col): (i64, i64)| {
                c.borrow_mut().set_cursor(row, col);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        dao.set(
            "move_cursor",
            lua.create_function(move |_, (row, col): (i64, i64)| {
                c.borrow_mut().move_cursor(row, col);
                Ok(())
            })?,
        )?;
    }

    // --- dao.cursors -----------------------------------------------------
    let cursors = lua.create_table()?;
    {
        let c = core.clone();
        cursors.set(
            "list",
            lua.create_function(move |lua, ()| {
                let c = c.borrow();
                let arr = lua.create_table()?;
                for (i, cur) in c.cursors.iter().enumerate() {
                    let t = lua.create_table()?;
                    t.set("row", cur.row as i64)?;
                    t.set("col", cur.col as i64)?;
                    match cur.anchor {
                        Some((row, col)) => {
                            t.set("anchor_row", row as i64)?;
                            t.set("anchor_col", col as i64)?;
                        }
                        None => {
                            t.set("anchor_row", mlua::Value::Nil)?;
                            t.set("anchor_col", mlua::Value::Nil)?;
                        }
                    }
                    arr.set(i + 1, t)?;
                }
                Ok(arr)
            })?,
        )?;
    }
    {
        let c = core.clone();
        cursors.set(
            "count",
            lua.create_function(move |_, ()| Ok(c.borrow().cursors.len() as i64))?,
        )?;
    }
    {
        let c = core.clone();
        cursors.set(
            "add",
            lua.create_function(move |_, (row, col): (i64, i64)| {
                c.borrow_mut().add_cursor(row, col);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        cursors.set(
            "clear",
            lua.create_function(move |_, ()| {
                c.borrow_mut().collapse_cursors();
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        cursors.set(
            "select_next",
            lua.create_function(move |_, ()| Ok(c.borrow_mut().select_next_occurrence()))?,
        )?;
    }
    dao.set("cursors", cursors)?;

    // --- dao.folding -----------------------------------------------------
    let folding = lua.create_table()?;
    {
        let c = core.clone();
        folding.set(
            "enabled",
            lua.create_function(move |_, ()| {
                let mut c = c.borrow_mut();
                c.ensure_folds();
                Ok(c.folding.enabled)
            })?,
        )?;
    }
    {
        let c = core.clone();
        folding.set(
            "set_enabled",
            lua.create_function(move |_, on: bool| {
                c.borrow_mut().set_folding_enabled(on);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        folding.set(
            "toggle",
            lua.create_function(move |_, row: i64| {
                let row = row.max(0) as usize;
                Ok(c.borrow_mut().toggle_fold_at(row))
            })?,
        )?;
    }
    {
        let c = core.clone();
        folding.set(
            "is_fold_start",
            lua.create_function(move |_, row: i64| {
                Ok(c.borrow_mut().is_fold_start(row.max(0) as usize))
            })?,
        )?;
    }
    {
        let c = core.clone();
        folding.set(
            "is_folded",
            lua.create_function(move |_, row: i64| {
                Ok(c.borrow_mut().is_folded(row.max(0) as usize))
            })?,
        )?;
    }
    {
        let c = core.clone();
        folding.set(
            "is_hidden",
            lua.create_function(move |_, row: i64| {
                Ok(c.borrow_mut().is_hidden(row.max(0) as usize))
            })?,
        )?;
    }
    {
        let c = core.clone();
        folding.set(
            "regions",
            lua.create_function(move |lua, ()| {
                let mut c = c.borrow_mut();
                let regions = c.fold_regions();
                let arr = lua.create_table()?;
                for (i, r) in regions.iter().enumerate() {
                    let t = lua.create_table()?;
                    t.set("start_row", r.start as i64)?;
                    t.set("end_row", r.end as i64)?;
                    t.set("folded", c.folding.folded.contains(&r.start))?;
                    arr.set(i + 1, t)?;
                }
                Ok(arr)
            })?,
        )?;
    }
    {
        let c = core.clone();
        folding.set(
            "visible_rows",
            lua.create_function(move |lua, ()| {
                let mut c = c.borrow_mut();
                let rows = c.visible_rows();
                let arr = lua.create_table()?;
                for (i, row) in rows.iter().enumerate() {
                    arr.set(i + 1, *row as i64)?;
                }
                Ok(arr)
            })?,
        )?;
    }
    {
        let c = core.clone();
        folding.set(
            "display_row",
            lua.create_function(move |_, row: i64| {
                let mut c = c.borrow_mut();
                Ok(c.display_row_of(row.max(0) as usize).map(|d| d as i64))
            })?,
        )?;
    }
    {
        let c = core.clone();
        folding.set(
            "buffer_row",
            lua.create_function(move |_, display: i64| {
                let mut c = c.borrow_mut();
                Ok(c.buffer_row_at(display.max(0) as usize).map(|r| r as i64))
            })?,
        )?;
    }
    {
        let c = core.clone();
        folding.set(
            "set_ranges",
            lua.create_function(move |_, ranges: Table| {
                let mut list = Vec::new();
                for pair in ranges.sequence_values::<Table>() {
                    let t = pair?;
                    let start: i64 = t.get("start_row").unwrap_or(0);
                    let end: i64 = t.get("end_row").unwrap_or(0);
                    if start >= 0 && end > start {
                        list.push(crate::folding::FoldRegion {
                            start: start as usize,
                            end: end as usize,
                        });
                    }
                }
                c.borrow_mut().set_fold_ranges(list);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        folding.set(
            "use_builtin",
            lua.create_function(move |_, ()| {
                c.borrow_mut().use_builtin_folds();
                Ok(())
            })?,
        )?;
    }
    dao.set("folding", folding)?;

    // --- dao.windows -----------------------------------------------------
    let windows = lua.create_table()?;
    {
        let c = core.clone();
        windows.set(
            "create",
            lua.create_function(move |lua, opts: Option<Table>| -> LuaResult<i64> {
                let mut title = "Window".to_string();
                let mut border = true;
                let mut x = None;
                let mut y = None;
                let mut width = None;
                let mut height = None;
                let mut on_render = None;
                let mut on_key = None;
                let mut on_mouse = None;
                let mut on_close = None;

                if let Some(opts) = opts {
                    if let Value::String(s) = opts.raw_get::<Value>("title")? {
                        title = s.to_string_lossy();
                    }
                    if let Value::Boolean(b) = opts.raw_get::<Value>("border")? {
                        border = b;
                    }
                    let number = |key: &str| -> Option<i64> {
                        match opts.raw_get::<Value>(key) {
                            Ok(Value::Integer(n)) => Some(n),
                            Ok(Value::Number(n)) => Some(n as i64),
                            _ => None,
                        }
                    };
                    let function = |key: &str| -> Option<Function> {
                        match opts.raw_get::<Value>(key) {
                            Ok(Value::Function(f)) => Some(f),
                            _ => None,
                        }
                    };
                    x = number("x");
                    y = number("y");
                    width = number("width");
                    height = number("height");
                    on_render = function("on_render");
                    on_key = function("on_key");
                    on_mouse = function("on_mouse");
                    on_close = function("on_close");
                }

                let rect = match (x, y, width, height) {
                    (Some(x), Some(y), Some(w), Some(h)) if w > 0 && h > 0 => {
                        Some(ratatui::layout::Rect::new(
                            x.max(0) as u16,
                            y.max(0) as u16,
                            w as u16,
                            h as u16,
                        ))
                    }
                    _ => None,
                };

                let id = c.borrow_mut().create_window(title, rect, border);

                let handlers = lua.create_table()?;
                if let Some(f) = on_render {
                    handlers.set("on_render", f)?;
                }
                if let Some(f) = on_key {
                    handlers.set("on_key", f)?;
                }
                if let Some(f) = on_mouse {
                    handlers.set("on_mouse", f)?;
                }
                if let Some(f) = on_close {
                    handlers.set("on_close", f)?;
                }
                let registry: Table = lua.globals().get("__dao_windows")?;
                registry.set(id as i64, handlers)?;
                Ok(id as i64)
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "close",
            lua.create_function(move |lua, id: Option<i64>| -> LuaResult<bool> {
                let target = match id {
                    Some(id) => Some(id.max(0) as u32),
                    None => c.borrow().focused_window_id(),
                };
                let Some(target) = target else {
                    return Ok(false);
                };
                let close: Function = lua.globals().get("__dao_window_close")?;
                close.call::<()>(target as i64)?;
                Ok(c.borrow_mut().close_window(target))
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "close_focused",
            lua.create_function(move |lua, ()| -> LuaResult<bool> {
                let target = c.borrow().focused_window_id();
                let Some(target) = target else {
                    return Ok(false);
                };
                let close: Function = lua.globals().get("__dao_window_close")?;
                close.call::<()>(target as i64)?;
                Ok(c.borrow_mut().close_window(target))
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "focus",
            lua.create_function(move |_, id: Option<i64>| {
                let mut core = c.borrow_mut();
                match id {
                    Some(id) => {
                        core.focus_window(id.max(0) as u32);
                    }
                    None => core.focus_editor(),
                }
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "focus_editor",
            lua.create_function(move |_, ()| {
                c.borrow_mut().focus_editor();
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "list",
            lua.create_function(move |lua, ()| {
                let core = c.borrow();
                let arr = lua.create_table()?;
                for (i, window) in core.windows().iter().enumerate() {
                    let t = lua.create_table()?;
                    t.set("id", window.id as i64)?;
                    t.set("title", window.title.clone())?;
                    t.set("x", window.rect.x as i64)?;
                    t.set("y", window.rect.y as i64)?;
                    t.set("width", window.rect.width as i64)?;
                    t.set("height", window.rect.height as i64)?;
                    t.set("border", window.border)?;
                    t.set("focused", core.focused_window_id() == Some(window.id))?;
                    arr.set(i + 1, t)?;
                }
                Ok(arr)
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "focused",
            lua.create_function(move |_, ()| {
                Ok(c.borrow().focused_window_id().map(|id| id as i64))
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "count",
            lua.create_function(move |_, ()| Ok(c.borrow().window_count() as i64))?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "cycle",
            lua.create_function(move |_, backwards: Option<bool>| {
                c.borrow_mut().cycle_windows(backwards.unwrap_or(false));
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "set_title",
            lua.create_function(move |_, (id, title): (i64, String)| {
                c.borrow_mut().set_window_title(id.max(0) as u32, title);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "set_rect",
            lua.create_function(move |_, (id, x, y, w, h): (i64, i64, i64, i64, i64)| {
                c.borrow_mut().set_window_rect(
                    id.max(0) as u32,
                    ratatui::layout::Rect::new(
                        x.max(0) as u16,
                        y.max(0) as u16,
                        w.max(1) as u16,
                        h.max(1) as u16,
                    ),
                );
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "move",
            lua.create_function(move |_, (id, x, y): (i64, i64, i64)| {
                c.borrow_mut().move_window(id.max(0) as u32, x, y);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "resize",
            lua.create_function(move |_, (id, w, h): (i64, i64, i64)| {
                c.borrow_mut().resize_window(id.max(0) as u32, w, h);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "bring_to_front",
            lua.create_function(move |_, id: i64| {
                c.borrow_mut().bring_to_front(id.max(0) as u32);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        windows.set(
            "screen",
            lua.create_function(move |_, ()| {
                let core = c.borrow();
                Ok((core.width as i64, core.text_height() as i64))
            })?,
        )?;
    }
    dao.set("windows", windows)?;

    // --- dao.view --------------------------------------------------------
    let view = lua.create_table()?;
    {
        let c = core.clone();
        view.set(
            "size",
            lua.create_function(move |_, ()| {
                let c = c.borrow();
                Ok((c.width as i64, c.height as i64))
            })?,
        )?;
    }
    {
        let c = core.clone();
        view.set(
            "text_size",
            lua.create_function(move |_, ()| {
                let c = c.borrow();
                Ok((c.width as i64, core::text_height(c.height) as i64))
            })?,
        )?;
    }
    {
        let c = core.clone();
        view.set(
            "gutter_width",
            lua.create_function(move |_, ()| {
                Ok(core::gutter_width(c.borrow().buffer.line_count()) as i64)
            })?,
        )?;
    }
    {
        let c = core.clone();
        view.set(
            "text_width",
            lua.create_function(move |_, ()| {
                let c = c.borrow();
                Ok(core::text_width(c.width, c.buffer.line_count()) as i64)
            })?,
        )?;
    }
    {
        let c = core.clone();
        view.set(
            "scroll",
            lua.create_function(move |_, ()| Ok(c.borrow().scroll as i64))?,
        )?;
    }
    {
        let c = core.clone();
        view.set(
            "set_scroll",
            lua.create_function(move |_, v: i64| {
                c.borrow_mut().set_scroll(v);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        view.set(
            "hscroll",
            lua.create_function(move |_, ()| Ok(c.borrow().hscroll as i64))?,
        )?;
    }
    {
        let c = core.clone();
        view.set(
            "set_hscroll",
            lua.create_function(move |_, v: i64| {
                c.borrow_mut().hscroll = v.max(0) as usize;
                Ok(())
            })?,
        )?;
    }
    dao.set("view", view)?;

    // --- dao.status ------------------------------------------------------
    let status = lua.create_table()?;
    {
        let c = core.clone();
        status.set(
            "set",
            lua.create_function(move |_, (text, is_error): (String, Option<bool>)| {
                c.borrow_mut().status = Some(core::Status {
                    text,
                    is_error: is_error.unwrap_or(false),
                });
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        status.set(
            "clear",
            lua.create_function(move |_, ()| {
                c.borrow_mut().status = None;
                Ok(())
            })?,
        )?;
    }
    dao.set("status", status)?;

    // --- dao.selection ---------------------------------------------------
    let selection = lua.create_table()?;
    {
        let c = core.clone();
        selection.set(
            "range",
            lua.create_function(move |lua, ()| -> LuaResult<Option<Table>> {
                let c = c.borrow();
                match c.selection_range() {
                    Some(((r1, c1), (r2, c2))) => {
                        let t = lua.create_table()?;
                        t.set("start_row", r1 as i64)?;
                        t.set("start_col", c1 as i64)?;
                        t.set("end_row", r2 as i64)?;
                        t.set("end_col", c2 as i64)?;
                        Ok(Some(t))
                    }
                    None => Ok(None),
                }
            })?,
        )?;
    }
    {
        let c = core.clone();
        selection.set(
            "anchor",
            lua.create_function(move |_, ()| {
                let c = c.borrow();
                match c.cursors.first().and_then(|cur| cur.anchor) {
                    Some((row, col)) => Ok((Some(row as i64), Some(col as i64))),
                    None => Ok((None, None)),
                }
            })?,
        )?;
    }
    {
        let c = core.clone();
        selection.set(
            "set_anchor",
            lua.create_function(move |_, (row, col): (i64, i64)| {
                c.borrow_mut().set_anchor(row, col);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        selection.set(
            "set",
            lua.create_function(move |_, (sr, sc, er, ec): (i64, i64, i64, i64)| {
                c.borrow_mut().set_selection(sr, sc, er, ec);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        selection.set(
            "clear",
            lua.create_function(move |_, ()| {
                c.borrow_mut().clear_selection();
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        selection.set(
            "has",
            lua.create_function(move |_, ()| Ok(c.borrow().has_selection()))?,
        )?;
    }
    {
        let c = core.clone();
        selection.set(
            "text",
            lua.create_function(move |_, ()| Ok(c.borrow().selected_text()))?,
        )?;
    }
    {
        let c = core.clone();
        selection.set(
            "select_word",
            lua.create_function(move |_, (row, col): (i64, i64)| {
                c.borrow_mut().select_word(row, col);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        selection.set(
            "select_line",
            lua.create_function(move |_, row: i64| {
                c.borrow_mut().select_line(row);
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        selection.set(
            "select_all",
            lua.create_function(move |_, ()| {
                c.borrow_mut().select_all();
                Ok(())
            })?,
        )?;
    }
    dao.set("selection", selection)?;

    // --- dao.clipboard ---------------------------------------------------
    let clipboard = lua.create_table()?;
    {
        let c = core.clone();
        clipboard.set(
            "get",
            lua.create_function(move |_, ()| Ok(c.borrow_mut().clipboard.get()))?,
        )?;
    }
    {
        let c = core.clone();
        clipboard.set(
            "set",
            lua.create_function(move |_, text: String| {
                c.borrow_mut().clipboard.set(&text);
                Ok(())
            })?,
        )?;
    }
    dao.set("clipboard", clipboard)?;

    // Convenience: copy/cut/paste operate on the current selection (or line).
    {
        let c = core.clone();
        dao.set(
            "copy",
            lua.create_function(move |_, ()| Ok(c.borrow_mut().copy()))?,
        )?;
    }
    {
        let c = core.clone();
        dao.set(
            "cut",
            lua.create_function(move |_, ()| Ok(c.borrow_mut().cut()))?,
        )?;
    }
    {
        let c = core.clone();
        dao.set(
            "paste",
            lua.create_function(move |_, ()| Ok(c.borrow_mut().paste()))?,
        )?;
    }

    // --- dao.history -----------------------------------------------------
    let history = lua.create_table()?;
    {
        let c = core.clone();
        history.set(
            "undo",
            lua.create_function(move |_, ()| Ok(c.borrow_mut().undo()))?,
        )?;
    }
    {
        let c = core.clone();
        history.set(
            "redo",
            lua.create_function(move |_, ()| Ok(c.borrow_mut().redo()))?,
        )?;
    }
    {
        let c = core.clone();
        history.set(
            "can_undo",
            lua.create_function(move |_, ()| Ok(c.borrow().can_undo()))?,
        )?;
    }
    {
        let c = core.clone();
        history.set(
            "can_redo",
            lua.create_function(move |_, ()| Ok(c.borrow().can_redo()))?,
        )?;
    }
    dao.set("history", history)?;

    // --- dao.search ------------------------------------------------------
    let search = lua.create_table()?;
    {
        let c = core.clone();
        search.set(
            "find",
            lua.create_function(move |_, query: String| {
                let mut core = c.borrow_mut();
                core.search_set_query(&query);
                Ok(core.search.matches.len() as i64)
            })?,
        )?;
    }
    {
        let c = core.clone();
        search.set(
            "clear",
            lua.create_function(move |_, ()| {
                c.borrow_mut().search_clear();
                Ok(())
            })?,
        )?;
    }
    {
        let c = core.clone();
        search.set(
            "next",
            lua.create_function(move |_, ()| Ok(c.borrow_mut().search_next(false)))?,
        )?;
    }
    {
        let c = core.clone();
        search.set(
            "prev",
            lua.create_function(move |_, ()| Ok(c.borrow_mut().search_next(true)))?,
        )?;
    }
    {
        let c = core.clone();
        search.set(
            "matches",
            lua.create_function(move |lua, ()| {
                let c = c.borrow();
                let arr = lua.create_table()?;
                for (i, m) in c.search.matches.iter().enumerate() {
                    let t = lua.create_table()?;
                    t.set("row", m.row as i64)?;
                    t.set("col", m.col as i64)?;
                    t.set("len", m.len as i64)?;
                    arr.set(i + 1, t)?;
                }
                Ok(arr)
            })?,
        )?;
    }
    {
        let c = core.clone();
        search.set(
            "current",
            lua.create_function(move |_, ()| Ok(c.borrow().search.current.map(|i| i as i64)))?,
        )?;
    }
    {
        let c = core.clone();
        search.set(
            "replace_all",
            lua.create_function(move |_, (find, replace): (String, String)| {
                Ok(c.borrow_mut().search_replace_all(&find, &replace) as i64)
            })?,
        )?;
    }
    {
        let c = core.clone();
        search.set(
            "replace_current",
            lua.create_function(move |_, ()| Ok(c.borrow_mut().search_replace_current()))?,
        )?;
    }
    dao.set("search", search)?;

    // --- dao.options -----------------------------------------------------
    let options = lua.create_table()?;
    {
        let c = core.clone();
        options.set(
            "get",
            lua.create_function(move |_, name: String| Ok(c.borrow().options.get(&name).cloned()))?,
        )?;
    }
    dao.set("options", options)?;

    // --- dao.ds ----------------------------------------------------------
    // Plugins can run DScript and receive any execution error.
    let ds = lua.create_table()?;
    {
        let c = core.clone();
        ds.set(
            "run",
            lua.create_function(
                move |_, source: String| -> LuaResult<(bool, Option<String>)> {
                    let mut core = c.borrow_mut();
                    match crate::script::run(&source, &mut core) {
                        Ok(()) => Ok((true, None)),
                        Err(e) => Ok((false, Some(e.to_string()))),
                    }
                },
            )?,
        )?;
    }
    {
        let c = core.clone();
        ds.set(
            "run_file",
            lua.create_function(
                move |_, path: String| -> LuaResult<(bool, Option<String>)> {
                    let path = crate::script::expand_path(&path);
                    let source = match std::fs::read_to_string(&path) {
                        Ok(s) => s,
                        Err(e) => return Ok((false, Some(format!("cannot read '{path}': {e}")))),
                    };
                    let mut core = c.borrow_mut();
                    match crate::script::run(&source, &mut core) {
                        Ok(()) => Ok((true, None)),
                        Err(e) => Ok((false, Some(e.to_string()))),
                    }
                },
            )?,
        )?;
    }
    dao.set("ds", ds)?;

    // --- dao.log ---------------------------------------------------------
    dao.set(
        "log",
        lua.create_function(move |_, args: mlua::Variadic<Value>| {
            let parts: Vec<String> = args.iter().map(value_to_log_string).collect();
            append_log(&parts.join("\t"));
            Ok(())
        })?,
    )?;

    lua.globals().set("dao", dao)?;
    Ok(())
}

/// The drawable surface handed to plugins in `on_render`.
///
/// A fresh canvas is created for every frame. Plugins push [`Op`]s onto it and
/// optionally position the terminal cursor; the UI replays the result.
pub struct Canvas {
    pub width: u16,
    pub height: u16,
    pub ops: Vec<Op>,
    pub cursor: Option<(u16, u16)>,
}

impl Canvas {
    pub fn new(width: u16, height: u16) -> Self {
        Canvas {
            width,
            height,
            ops: Vec::new(),
            cursor: None,
        }
    }
}

impl UserData for Canvas {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("size", |_, this, ()| {
            Ok((this.width as i64, this.height as i64))
        });

        methods.add_method_mut(
            "text",
            |_, this, (x, y, text, opts): (i64, i64, String, Option<Table>)| {
                let style = match opts {
                    Some(t) => parse_style(&t)?,
                    None => StyleSpec::default(),
                };
                if x >= 0 && y >= 0 && (x as u16) < this.width && (y as u16) < this.height {
                    this.ops.push(Op {
                        x: x as u16,
                        y: y as u16,
                        text,
                        style,
                    });
                }
                Ok(())
            },
        );

        methods.add_method_mut("set_cursor", |_, this, (x, y): (i64, i64)| {
            if x >= 0 && y >= 0 && (x as u16) < this.width && (y as u16) < this.height {
                this.cursor = Some((x as u16, y as u16));
            }
            Ok(())
        });
    }
}

fn parse_style(t: &Table) -> LuaResult<StyleSpec> {
    let mut style = StyleSpec::default();
    let fg: Value = t.raw_get("fg")?;
    style.fg = value_to_color(&fg);
    let bg: Value = t.raw_get("bg")?;
    style.bg = value_to_color(&bg);
    style.bold = matches!(t.raw_get::<Value>("bold")?, Value::Boolean(true));
    style.italic = matches!(t.raw_get::<Value>("italic")?, Value::Boolean(true));
    style.underline = matches!(t.raw_get::<Value>("underline")?, Value::Boolean(true));
    Ok(style)
}

fn value_to_color(v: &Value) -> Option<Color> {
    match v {
        Value::String(s) => parse_hex_color(&s.to_string_lossy()),
        Value::Integer(n) => Some(rgb_from_u32(*n as u32)),
        Value::Number(n) => Some(rgb_from_u32(*n as u32)),
        Value::Table(t) => {
            let r: u8 = t.raw_get("r").unwrap_or(0);
            let g: u8 = t.raw_get("g").unwrap_or(0);
            let b: u8 = t.raw_get("b").unwrap_or(0);
            Some(Color::Rgb(r, g, b))
        }
        _ => None,
    }
}

fn rgb_from_u32(n: u32) -> Color {
    Color::Rgb(
        ((n >> 16) & 0xff) as u8,
        ((n >> 8) & 0xff) as u8,
        (n & 0xff) as u8,
    )
}

fn parse_hex_color(s: &str) -> Option<Color> {
    let s = s.trim().trim_start_matches('#');
    match s.len() {
        6 => {
            let n = u32::from_str_radix(s, 16).ok()?;
            Some(rgb_from_u32(n))
        }
        3 => {
            let expand = |c: char| {
                let v = c.to_digit(16)? as u32;
                Some(v * 16 + v)
            };
            let mut chars = s.chars();
            let r = expand(chars.next()?)?;
            let g = expand(chars.next()?)?;
            let b = expand(chars.next()?)?;
            Some(Color::Rgb(r as u8, g as u8, b as u8))
        }
        _ => None,
    }
}

fn value_to_log_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.to_string_lossy(),
        Value::Integer(n) => n.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Nil => "nil".to_string(),
        other => format!("{other:?}"),
    }
}

/// Append a line to the plugin log (`$DAO_LOG` or the system temp dir).
fn append_log(message: &str) {
    use std::io::Write;
    let path = std::env::var_os("DAO_LOG")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("dao.log"));
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{message}");
    }
}
