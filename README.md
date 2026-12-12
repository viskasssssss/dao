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
commands and startup configuration.`

## Features

- **Modeless editing** — type to insert, arrows to move, no modes to learn.
- **Mouse support** — click to place the cursor, scroll wheel to move the view.
- **DScript** — command prompt (`Ctrl+P` / `Alt+X`) plus auto-run `~/.daorc`.
- **Luau plugins** — hook into rendering, input, and editor automation.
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
dao main.py     # open a file (created on save if missing)
dao             # start with an empty buffer
```

| Key | Action |
| --- | --- |
| Arrows / Home / End / PgUp / PgDn | Move the cursor |
| Enter / Tab | New line / indent |
| Backspace / Delete | Delete text |
| Ctrl+S / Ctrl+Q | Save / quit |
| Ctrl+P or Alt+X | Open the DScript prompt |

> [!TIP]
> Press `Ctrl+P` and run `goto 10 4` to jump to line 10, column 4. Type `help`
> for the full command list.

### DScript

A tiny, fast language for commands and `~/.daorc`:

```text
# ~/.daorc
set tab_width 2
let project = "~/src/app"
echo "ready: " + $project
```

## Plugins

Plugins are Luau files that return a table with `on_render`, `on_key`, and
`on_mouse` hooks. They can read the buffer, draw, move the cursor, set the
status line, and run DScript via `dao.ds.run`.

```lua
local M = {}

function M.on_render(canvas)
  canvas:text(2, 0, "hello from a plugin", { fg = "#78b4ff", bold = true })
end

return M
```

Drop plugins in `./plugins` or `~/.config/dao/plugins`. The code renderer itself
is `src/plugins/editor.luau` — run with `DAO_NO_BUILTIN=1` to see the bare core.

---

Contributions are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md). Released
under the [MIT License](LICENSE).
