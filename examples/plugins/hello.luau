-- Example Dao plugin.
--
-- Copy this file to `./plugins/hello.luau` (or
-- `~/.config/dao/plugins/hello.luau`) to load it.
--
-- It demonstrates the two main plugin capabilities:
--   * rendering  — draws a badge in the top-right corner
--   * input      — Ctrl+T toggles the badge and reports via the status line

local M = {}

local visible = true

function M.on_load()
  dao.status.set("hello.luau loaded — Ctrl+T toggles the badge", false)
end

function M.on_render(canvas)
  if not visible then
    return
  end
  local width = dao.view.size()
  local label = " PLUGIN "
  local x = width - #label
  if x > 0 then
    canvas:text(x, 0, label, { fg = "#101014", bg = "#78b4ff", bold = true })
  end
end

function M.on_key(key)
  if key.ctrl and key.code == "char" and key.char == "t" then
    visible = not visible
    dao.status.set(visible and "plugin badge on" or "plugin badge off", false)
    return true -- consume the key so it isn't inserted into the buffer
  end
  return false
end

return M
