-- Built-in plugin: renders the code area (line-number gutter + text) and
-- handles the mouse.
--
-- This is the proof that code rendering is "just a plugin": the core knows
-- nothing about gutters, text columns, or scrolling. Remove this plugin and the
-- editor still runs — it simply stops drawing the buffer.
--
-- API used (see README):
--   dao.view.text_size()   -> text width, text height (rows above status line)
--   dao.view.gutter_width() / text_width()
--   dao.view.scroll() / set_scroll()
--   dao.view.hscroll() / set_hscroll()
--   dao.buffer.line_count() / subline() / line_len()
--   dao.cursor() / set_cursor()
--   canvas:text(x, y, string, { fg = "#rrggbb" })
--   canvas:set_cursor(x, y)

local M = {}

local GUTTER_FG = "#5a5f6e"
local TEXT_FG = "#dcdfe4"

local function clamp(v, lo, hi)
  if v < lo then return lo end
  if v > hi then return hi end
  return v
end

function M.on_load()
  dao.log("editor.text: loaded")
end

-- Draw the visible lines and place the cursor.
function M.on_render(canvas)
  local w, h = dao.view.text_size()
  local count = dao.buffer.line_count()
  local gutter = math.floor(dao.view.gutter_width())
  local text_w = dao.view.text_width()
  local first = dao.view.scroll()
  local hs = dao.view.hscroll()
  local row, col = dao.cursor()

  local fmt = "%" .. gutter .. "d"
  local last = math.min(first + h, count)
  for i = first, last - 1 do
    local y = i - first
    canvas:text(0, y, string.format(fmt, i + 1), { fg = GUTTER_FG })
    local line = dao.buffer.subline(i, hs, text_w)
    if #line > 0 then
      canvas:text(gutter + 1, y, line, { fg = TEXT_FG })
    end
  end

  if row >= first and row < first + h then
    local sx = gutter + 1 + (col - hs)
    if sx >= gutter + 1 and sx < w then
      canvas:set_cursor(sx, row - first)
    end
  end
end

-- Click to place the cursor; wheel to scroll.
function M.on_mouse(m)
  local w, h = dao.view.text_size()

  if m.kind == "scroll_up" then
    dao.view.set_scroll(dao.view.scroll() - 3)
    return true
  elseif m.kind == "scroll_down" then
    dao.view.set_scroll(dao.view.scroll() + 3)
    return true
  end

  if m.kind == "down" and m.button == "left" then
    if m.x >= 0 and m.x < w and m.y >= 0 and m.y < h then
      local gutter = math.floor(dao.view.gutter_width())
      local row = clamp(dao.view.scroll() + m.y, 0, dao.buffer.line_count() - 1)
      local col = m.x - gutter - 1 + dao.view.hscroll()
      col = clamp(col, 0, dao.buffer.line_len(row))
      dao.set_cursor(row, col)
      return true
    end
  end

  return false
end

return M
