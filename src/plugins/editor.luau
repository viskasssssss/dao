-- Built-in plugin: renders the code area (gutter, text, selections, cursors,
-- search matches, fold markers) and handles the mouse.
--
-- API used (see README):
--   dao.view.text_size() / gutter_width() / text_width() / scroll() / hscroll()
--   dao.buffer.line_count() / subline() / line_len()
--   dao.cursor() / set_cursor() / move_cursor()
--   dao.cursors.list()
--   dao.selection.range() / anchor() / set_anchor() / select_word() / select_line()
--   dao.search.matches() / current()
--   dao.folding.visible_rows() / display_row() / is_fold_start() / is_folded() / toggle()
--   canvas:text(x, y, string, { fg, bg, bold })

local M = {}

local GUTTER_FG = "#5a5f6e"
local TEXT_FG = "#dcdfe4"
local SELECTION_BG = "#264f78"
local MATCH_BG = "#4a4218"
local CURRENT_MATCH_BG = "#8a6d00"
local CURSOR_BG = "#78b4ff"
local CURSOR_FG = "#101014"
local FOLD_FG = "#78b4ff"

local function clamp(v, lo, hi)
  if v < lo then return lo end
  if v > hi then return hi end
  return v
end

local function gutter_of()
  return math.floor(dao.view.gutter_width())
end

function M.on_load()
  dao.log("editor.text: loaded")
end

function M.on_render(canvas)
  local w, h = dao.view.text_size()
  local gutter = gutter_of()
  local text_w = dao.view.text_width()
  local first = dao.view.scroll()
  local hs = dao.view.hscroll()
  local visible = dao.folding.visible_rows()
  local count = #visible
  local cursors = dao.cursors.list()
  local matches = dao.search.matches()
  local current_match = dao.search.current()

  local fmt = "%" .. gutter .. "d"
  local last = math.min(first + h, count)
  for d = first, last - 1 do
    local i = visible[d + 1]
    local y = d - first

    canvas:text(0, y, string.format(fmt, i + 1), { fg = GUTTER_FG })

    if dao.folding.is_fold_start(i) then
      local marker = dao.folding.is_folded(i) and "▸" or "▾"
      canvas:text(gutter, y, marker, { fg = FOLD_FG })
    end

    local line = dao.buffer.subline(i, hs, text_w)
    if #line > 0 then
      canvas:text(gutter + 1, y, line, { fg = TEXT_FG })
    end

    -- Selections for every cursor.
    for _, cur in ipairs(cursors) do
      if cur.anchor_row ~= nil then
        local sr, sc, er, ec = cur.anchor_row, cur.anchor_col, cur.row, cur.col
        if sr > er or (sr == er and sc > ec) then
          sr, sc, er, ec = er, ec, sr, sc
        end
        if i >= sr and i <= er then
          local ls, le
          if sr == er then
            ls, le = sc, ec
          elseif i == sr then
            ls, le = sc, dao.buffer.line_len(i)
          elseif i == er then
            ls, le = 0, ec
          else
            ls, le = 0, dao.buffer.line_len(i)
          end
          local vs = math.max(ls - hs, 0)
          local ve = math.min(le - hs, text_w)
          if ve > vs then
            local seg = dao.buffer.subline(i, hs + vs, ve - vs)
            canvas:text(gutter + 1 + vs, y, seg, { fg = TEXT_FG, bg = SELECTION_BG })
          end
        end
      end
    end

    -- Search matches (the current one brighter).
    for idx, m in ipairs(matches) do
      if m.row == i then
        local vs = math.max(m.col - hs, 0)
        local ve = math.min(m.col + m.len - hs, text_w)
        if ve > vs then
          local bg = MATCH_BG
          if current_match ~= nil and current_match == idx - 1 then
            bg = CURRENT_MATCH_BG
          end
          local seg = dao.buffer.subline(i, hs + vs, ve - vs)
          canvas:text(gutter + 1 + vs, y, seg, { fg = TEXT_FG, bg = bg })
        end
      end
    end
  end

  -- Extra cursors are drawn as block cursors; the primary one is the terminal
  -- cursor so it keeps the user's preferred shape.
  for ci, cur in ipairs(cursors) do
    if ci > 1 then
      local disp = dao.folding.display_row(cur.row)
      if disp ~= nil and disp >= first and disp < first + h then
        local x = cur.col - hs
        if x >= 0 and x < text_w then
          local ch = dao.buffer.subline(cur.row, cur.col, 1)
          if ch == "" then
            ch = " "
          end
          canvas:text(gutter + 1 + x, disp - first, ch, { fg = CURSOR_FG, bg = CURSOR_BG })
        end
      end
    end
  end

  local prow, pcol = dao.cursor()
  local pdisp = dao.folding.display_row(prow)
  if pdisp ~= nil and pdisp >= first and pdisp < first + h then
    local sx = gutter + 1 + (pcol - hs)
    if sx >= gutter + 1 and sx < w then
      canvas:set_cursor(sx, pdisp - first)
    end
  end
end

-- Map a terminal cell to a buffer (row, col), accounting for folds.
local function hit_test(x, y)
  local first = dao.view.scroll()
  local visible = dao.folding.visible_rows()
  local display = first + y
  if display < 0 or display >= #visible then
    return nil
  end
  local row = visible[display + 1]
  local gutter = gutter_of()
  local col = x - gutter - 1 + dao.view.hscroll()
  col = clamp(col, 0, dao.buffer.line_len(row))
  return row, col
end

function M.on_mouse(m)
  local w, h = dao.view.text_size()

  if m.kind == "scroll_up" then
    dao.view.set_scroll(dao.view.scroll() - 3)
    return true
  elseif m.kind == "scroll_down" then
    dao.view.set_scroll(dao.view.scroll() + 3)
    return true
  end

  if m.button ~= "left" then
    return false
  end
  if m.x < 0 or m.x >= w or m.y < 0 or m.y >= h then
    return false
  end

  local gutter = gutter_of()
  local row, col = hit_test(m.x, m.y)
  if row == nil then
    return false
  end

  if m.kind == "down" then
    -- Fold marker in the gutter.
    if m.x == gutter and dao.folding.is_fold_start(row) then
      dao.folding.toggle(row)
      return true
    end

    -- Alt+click adds a cursor.
    if m.alt then
      dao.cursors.add(row, col)
      return true
    end

    -- Clicking the line-number gutter puts the cursor at column 0.
    if m.x <= gutter then
      dao.set_cursor(row, 0)
      return true
    end

    if m.clicks == 2 then
      dao.selection.select_word(row, col)
    elseif m.clicks and m.clicks >= 3 then
      dao.selection.select_line(row)
    else
      dao.set_cursor(row, col)
      local r, c = dao.cursor()
      dao.selection.set_anchor(r, c)
    end
    return true
  elseif m.kind == "drag" then
    if m.x <= gutter then
      return false
    end
    local anchor = dao.selection.anchor()
    if anchor == nil then
      local r, c = dao.cursor()
      dao.selection.set_anchor(r, c)
    end
    dao.move_cursor(row, col)
    return true
  end

  return false
end

-- DScript opens file windows through the core; attach this same renderer and
-- mouse handling to each one. Input on a focused editor window falls through to
-- the core's default editing, so no on_key hook is needed.
function __dao_editor_attach(id)
  __dao_windows[id] = {
    on_render = M.on_render,
    on_mouse = M.on_mouse,
  }
end

return M
