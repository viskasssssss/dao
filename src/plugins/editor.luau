-- Built-in plugin: renders the code area (gutter + text + selection) and
-- handles the mouse (click, drag, double/triple click, wheel).
--
-- This is the proof that code rendering is "just a plugin": the core knows
-- nothing about gutters, text columns, selection colors, or scrolling.
--
-- API used (see README):
--   dao.view.text_size() / gutter_width() / text_width()
--   dao.view.scroll() / set_scroll() / hscroll()
--   dao.buffer.line_count() / subline() / line_len()
--   dao.cursor() / set_cursor()
--   dao.selection.range() / anchor() / set_anchor() / select_word() / select_line()
--   canvas:text(x, y, string, { fg, bg, bold })

local M = {}

local GUTTER_FG = "#5a5f6e"
local TEXT_FG = "#dcdfe4"
local SELECTION_BG = "#264f78"
local MATCH_BG = "#4a4218"
local CURRENT_MATCH_BG = "#8a6d00"

local function clamp(v, lo, hi)
  if v < lo then return lo end
  if v > hi then return hi end
  return v
end

local function gutter_of()
  return math.floor(dao.view.gutter_width())
end

-- Map a terminal cell to a buffer (row, col).
local function hit_test(x, y)
  local gutter = gutter_of()
  local row = clamp(dao.view.scroll() + y, 0, dao.buffer.line_count() - 1)
  local col = x - gutter - 1 + dao.view.hscroll()
  col = clamp(col, 0, dao.buffer.line_len(row))
  return row, col
end

function M.on_load()
  dao.log("editor.text: loaded")
end

function M.on_render(canvas)
  local w, h = dao.view.text_size()
  local count = dao.buffer.line_count()
  local gutter = gutter_of()
  local text_w = dao.view.text_width()
  local first = dao.view.scroll()
  local hs = dao.view.hscroll()
  local row, col = dao.cursor()
  local sel = dao.selection.range()
  local matches = dao.search.matches()
  local current_match = dao.search.current()

  local fmt = "%" .. gutter .. "d"
  local last = math.min(first + h, count)
  for i = first, last - 1 do
    local y = i - first
    canvas:text(0, y, string.format(fmt, i + 1), { fg = GUTTER_FG })

    local line = dao.buffer.subline(i, hs, text_w)
    if #line > 0 then
      canvas:text(gutter + 1, y, line, { fg = TEXT_FG })
    end

    -- Highlight the selected portion of this line.
    if sel and i >= sel.start_row and i <= sel.end_row then
      local ls, le
      if sel.start_row == sel.end_row then
        ls, le = sel.start_col, sel.end_col
      elseif i == sel.start_row then
        ls, le = sel.start_col, dao.buffer.line_len(i)
      elseif i == sel.end_row then
        ls, le = 0, sel.end_col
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

    -- Highlight search matches (the current one brighter).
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

  if row >= first and row < first + h then
    local sx = gutter + 1 + (col - hs)
    if sx >= gutter + 1 and sx < w then
      canvas:set_cursor(sx, row - first)
    end
  end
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

  if m.kind == "down" then
    local row, col = hit_test(m.x, m.y)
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
    local ar = dao.selection.anchor()
    if ar == nil then
      local r, c = dao.cursor()
      dao.selection.set_anchor(r, c)
    end
    local row, col = hit_test(m.x, m.y)
    dao.set_cursor(row, col)
    return true
  end

  return false
end

return M
