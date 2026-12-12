-- Example folding provider: fold `{ ... }` blocks instead of indentation.
--
-- Copy this file to `./plugins/` (or `~/.config/dao/plugins/`) to use it.
-- It calls `dao.folding.set_ranges(...)`, which enables folding and replaces
-- the built-in indentation provider. This is the same hook a future LSP plugin
-- would use to install server-provided folding ranges.
--
-- The scanner is intentionally tiny: it does not understand strings or
-- comments, so braces inside them are also counted.

local M = {}

function M.on_load()
  local ranges = {}
  local stack = {}
  local count = dao.buffer.line_count()

  for row = 0, count - 1 do
    local line = dao.buffer.line(row)
    for brace in line:gmatch("[{}]") do
      if brace == "{" then
        table.insert(stack, row)
      elseif #stack > 0 then
        local start = table.remove(stack)
        if row > start then
          table.insert(ranges, { start_row = start, end_row = row })
        end
      end
    end
  end

  dao.folding.set_ranges(ranges)
  dao.log("bracefold: installed " .. #ranges .. " fold range(s)")
end

return M
