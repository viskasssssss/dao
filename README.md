# Dao

**A modern, simple terminal text editor — modeless, mouse-friendly, and
extensible through Luau.**

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-stable-orange.svg?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Linux%20%7C%20macOS-lightgrey.svg)](https://github.com/viskasssssss/dao)
[![Plugins: Luau](https://img.shields.io/badge/Plugins-Luau-00A2FF.svg)](https://luau.org/)
[![PRs welcome](https://img.shields.io/badge/PRs-welcome-brightgreen.svg)](CONTRIBUTING.md)

Dao is a terminal editor for people who don't want to learn Vim. There are no
modes: move the cursor with the keyboard or mouse and start typing. Rendering is
driven by plugins, and a tiny built-in scripting language (**DScript**) handles
commands and startup configuration.

## Features

- **Modeless editing** — type to insert, arrows to move, no modes to learn.
- **Selection & clipboard** — drag to select, double-click words, triple-click
  lines, and copy/cut/paste with the system clipboard.
- **Undo / redo** — grouped by word and pause, so undo rewinds a burst of typing
  rather than a single letter.
- **Find & replace** — `Ctrl+F` / `Ctrl+H` with live match highlighting and
  `Enter` / `Shift+Enter` jumps.
- **Multi-cursor** — `Ctrl+D` adds the next occurrence, `Alt+click` adds a
  cursor, and edits apply everywhere at once.
- **Tiled splits** — edit several files at once in Vim-style horizontal and
  vertical splits, each with independent undo/redo, search, folding, and scroll
  state.
- **Line tools** — duplicate (`Ctrl+Shift+D`) and move lines (`Alt+Up` /
  `Alt+Down`).
- **Folding** — optional and off by default; indentation-based by default,
  plugin-overridable, with clickable gutter markers.
- **Smart editing** — keeps indentation on Enter and auto-closes `()`, `[]`,
  `{}`, and `""` (both optional).
- **List mode** — `set list on` shows faint dots for spaces, arrows for tabs,
  and highlights trailing whitespace.
- **Real tabs** — `Tab` inserts a literal tab; tabs render expanded to the next
  `tab_width` stop, with cursor, selection, search, and mouse hit-testing
  mapped through the same display columns.
- **Smart word motion** — `Ctrl+Left` / `Ctrl+Right` move across
  snake_case/camelCase identifiers and jump between matching brackets.
- **Mouse support** — click to place the cursor, scroll wheel to move the view.
- **DScript** — command prompt (`Ctrl+P` / `Alt+X`) plus auto-run `~/.daorc`.
- **Luau plugins** — hook into rendering, input, selection, and automation.
- **Plugin-driven rendering** — code display is a built-in plugin, not the core.
- **Polished TUI** — line-number gutter, status line, scrolling, UTF-8 aware.
- **Safe by default** — unsaved-changes guard and clean terminal restore.

## Install

Requires a stable [Rust](https://rustup.rs) toolchain and a C++ compiler (Luau
is compiled from source).

```sh
git clone https://github.com/viskasssssss/dao.git
cd dao
cargo install --path .
```

`cargo install` puts the binary in `~/.cargo/bin` — make sure that directory is
on your `PATH`.

Or build a local binary:

```sh
cargo build --release
./target/release/dao main.py
```

## Usage

```sh
dao main.py             # open a file (created on save if missing)
dao a.rs b.rs c.rs      # first file in the editor, the rest as tiled splits
dao                     # start with an empty buffer
```

| Key | Action |
| --- | --- |
| Arrows / Home / End / PgUp / PgDn | Move the cursor |
| Ctrl+Left / Ctrl+Right | Move by identifier boundary / matching bracket |
| Enter / Tab | New line / insert a tab |
| Backspace / Delete | Delete text |
| Ctrl+A | Select all |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy / cut / paste |
| Ctrl+Z / Ctrl+Y | Undo / redo |
| Ctrl+D | Select next occurrence / add cursor |
| Ctrl+Shift+D | Duplicate line |
| Alt+Up / Alt+Down | Move line up / down |
| Ctrl+F / Ctrl+H | Find / replace |
| Ctrl+S / Ctrl+Q | Save / quit |
| Ctrl+Shift+S | Save all documents |
| Ctrl+N | New split window |
| Ctrl+W h/j/k/l | Focus split left/down/up/right |
| Ctrl+W w | Next split |
| Ctrl+W c | Close focused split |
| Ctrl+W o | Close other splits |
| Ctrl+W +/- | Resize split height |
| Ctrl+W </> | Resize split width |
| Ctrl+W = | Equalize splits |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous split |
| Ctrl+P or Alt+X | Open the DScript prompt |
| Esc | Collapse extra cursors |
| Mouse drag | Select text |
| Alt+click | Add a cursor |
| Double / triple click | Select word / line |
| Click gutter marker | Fold / unfold |
| Mouse wheel | Scroll the view |

In find/replace, `Enter` jumps to the next match, `Shift+Enter` to the previous,
`Tab` switches to the replacement field, and `Esc` closes. Matches are
highlighted as you type. `Ctrl+N` / `Ctrl+P` also move between matches, and
`Alt+H` opens replace on terminals that don't disambiguate `Ctrl+H`.

Clipboard operations use the OS clipboard via `arboard`, falling back to an
in-process clipboard when none is available. Set `DAO_NO_CLIPBOARD=1` to force
the fallback.

> [!TIP]
> Press `Ctrl+P` and run `goto 10 4` to jump to line 10, column 4. Type `help`
> for the full command list. In the prompt, `Up` / `Down` browse previous
> commands and `Tab` completes command names or file paths.

### DScript

A tiny, fast language for commands and `~/.daorc`:

```text
# ~/.daorc
set tab_width 2      # display tabs every 2 columns (Tab inserts a real tab)
let project = "~/src/app"
echo "ready: " + $project
```

Selection and clipboard commands:

```text
select 2 1 2 5      # select a range (1-based, end exclusive)
select_all
select_word 1 3     # select the word at line 1, column 3
select_line 1
copy                # copy the selection, or the current line
cut
paste
```

Files and splits:

```text
open notes.txt      # open (or create) a file in a horizontal split
split notes.txt     # same, with an explicit path
vsplit notes.txt    # open in a vertical split
new                 # new untitled horizontal split
vnew                # new untitled vertical split
windows             # show window ids and titles in the command line
window 2            # focus window id 2
window_next         # next split / editor
window_prev         # previous split / editor
wincmd h/j/k/l      # focus left/down/up/right
wincmd w            # next split
wincmd c            # close focused split
wincmd o            # close other splits
only                # keep only the focused split
wincmd =            # equalize splits
focus_editor        # return to the root editor pane
close               # close the focused split (refuses if dirty)
close!              # close even with unsaved changes
save_all            # save every dirty document
```

Splits are tiled, not floating: they share the screen like Vim windows, have no
title bar, reserve a status line when more than one pane is visible, and use a
single separator column between vertical splits. Drag a vertical separator with
the mouse, or use `Ctrl+W +/-/</>`, to resize panes. Every editor split carries
its own document, cursor/selection state, undo history, search, and folding
state. `open` focuses an existing split instead of opening the same path twice.

History and search:

```text
undo
redo
find foo            # highlight matches and jump to the first
find_next
find_prev
replace foo bar     # replace every occurrence
clear_search
set auto_indent off
set auto_close off
set list on           # show dots for spaces, arrows for tabs, highlight trailing
```

Multi-cursor, lines, and folding:

```text
cursor_add 3 1      # add a cursor (1-based line, column)
cursor_next         # same as Ctrl+D
cursor_clear
duplicate_line
move_line_up
move_line_down
fold_toggle 2       # toggle the fold at line 2
set folding on
```

### Folding

Folding is off by default. `set folding on` enables the built-in
indentation-based provider (tabs or spaces). Folded regions show a `▾`/`▸`
marker in the gutter — click it to fold or unfold.

The provider is pluggable: a plugin can install its own ranges (for example,
based on `{}` or LSP folding ranges) with `dao.folding.set_ranges(...)`, and
return to the built-in provider with `dao.folding.use_builtin()`. See
`examples/plugins/bracefold.luau` for a working brace-based provider.

## Plugins

Plugins are Luau files that return a table with `on_render`, `on_key`, and
`on_mouse` hooks. They can read the buffer, draw, move the cursor, set the
status line, and run DScript via `dao.ds.run`.

Plugins can also drive selection and the clipboard: `dao.selection.range()`,
`set_anchor()`, `set()`, `text()`, `select_word()`, `select_line()`,
`select_all()`, and `dao.clipboard.get()/set()` (plus `dao.copy/cut/paste`).
History is available as `dao.history.undo()/redo()/can_undo()/can_redo()`, and
search as `dao.search.find()/next()/prev()/matches()/replace_all()`.
Multi-cursor uses `dao.cursors.list()/count()/add()/clear()/select_next()`, and
folding uses `dao.folding.*` (`toggle`, `set_ranges`, `visible_rows`, …).
Mouse events carry a `clicks` field (1/2/3) for double/triple click.

Plugins can create tiled panes with
`dao.windows.create{ title, split, before, on_render, on_key, on_mouse,
on_close }`. `split` is `"horizontal"` (default) or `"vertical"`; `before`
controls whether the pane is inserted above/left of the focused pane. The core
owns the split layout, focus, separator, and status line; the plugin draws
inside the content canvas passed to `on_render`. Manage panes with
`dao.windows.list()/count()/focused()`, `focus()`, `focus_editor()`,
`cycle()`, `set_title()`, and `close()`. A focused pane gets keys before the
editor. Mouse coordinates in a window callback are content-relative, with
`screen_x` / `screen_y` for the absolute cell. `dao.windows.screen()` returns
the available text-area size. DScript's `open`/`split` commands are built on
these tiled panes, so each file split gets its own document and the built-in
editor plugin's rendering and mouse handling.

```lua
local M = {}

function M.on_render(canvas)
  canvas:text(2, 0, "hello from a plugin", { fg = "#78b4ff", bold = true })
end

return M
```

Drop plugins in `./plugins` or `~/.config/dao/plugins`. The code renderer itself
is `src/plugins/editor.luau` — run with `DAO_NO_BUILTIN=1` to see the bare core.

## Architecture

```text
src/
  buffer.rs     document model + edit operations
  core.rs       documents, cursors, view, selection, prompt, options (no rendering)
  history.rs    undo/redo with word/pause coalescing
  search.rs     find & replace state and matching
  folding.rs    optional indentation folding + plugin-provided ranges
  clipboard.rs  system clipboard with in-process fallback
  app.rs        event loop; prompts → focused pane → core shortcuts → plugins
  script/       DScript: lexer, parser, interpreter
  plugin/       Luau VM, dispatch, `dao` API
  render.rs     shared draw ops produced by plugins
  ui.rs         replays pane draw ops, separators, and status lines
  windows.rs    Vim-style split tree, focus, and per-pane geometry
  plugins/      built-in editor plugin (code rendering + mouse)
```

Run the test suite with `cargo test`.

---

Contributions are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md). Released
under the [MIT License](LICENSE).
