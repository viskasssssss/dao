# AGENTS.md

Dao is a single-crate Rust TUI text editor. The core owns the document and input; rendering is almost entirely done by Luau plugins. There is no library target and no CI.

## Commands

```sh
cargo build
cargo run -- path/to/file     # no arg = empty buffer
cargo test                    # unit tests only; fast
cargo test script::tests::find_and_replace_commands   # focused test
```

Before a PR (from `CONTRIBUTING.md`): `cargo fmt --check`, then `cargo test`, then `cargo build --release`. Use `cargo fmt` to fix formatting first.

Cold builds need a C++ compiler because `mlua` builds Luau from source.

## Wiring

- `src/main.rs` is the authoritative module list. Add new modules there; the README/CONTRIBUTING layout may lag behind.
- `src/core.rs` owns buffer interaction, cursors/selection, options, search, folding, windows, and per-window documents. It contains no rendering. The editable fields (`buffer`, `cursors`, `history`, `search`, `folding`) are the currently loaded document; `switch_document`/`sync_to_focus` swap documents in and out.
- `src/windows.rs` is a Vim-style tiling layout: a tree of row/column frames with leaves for the root editor (`None`) and window panes. Geometry is derived from the text area; there are no floating rects, titles, borders, or z-order. Editor windows own a `Document` in `Core::window_documents`; plugin panes without a document render against the focused document.
- Plugins draw into a `Canvas` (`src/render.rs` ops), and `src/ui.rs` replays those ops into tiled pane content, then draws vertical separators, per-pane status lines, and the command line. Plugins never touch ratatui directly.
- The code renderer is the built-in plugin `src/plugins/editor.luau`, embedded with `include_str!`. It—not the core—draws the gutter/text/cursors and handles mouse clicks. DScript-opened editor panes get its callbacks via `__dao_editor_attach`. Rebuild after editing it. `DAO_NO_BUILTIN=1` runs the bare core.
- Plugin load order: built-in, then `$XDG_CONFIG_HOME/dao/plugins` (or `~/.config/dao/plugins`), then `./plugins`. Rendering runs in registration order; input runs in reverse, so local/user plugins get first chance to consume keys.
- Input order in `src/app.rs`: command/search prompt first, then a focused pane's `on_key`, then hard-coded core shortcuts (save/quit, save all, new split, Ctrl+W prefix, clipboard, history, find/replace, multi-cursor, Alt+line moves), then global plugin `on_key`, then default editing in core. Plugins cannot override those core shortcuts unless a focused pane consumes the key first.
- Background plugins always render the root pane. Each window pane renders with its own document loaded, then the app restores the focused document before drawing status lines.
- Mouse handling is plugin-driven. Clicking a pane focuses it. Drags stay captured by the pane where they started. Global plugin mouse coordinates are translated to the root pane's content area; window callbacks get content-relative coordinates.

## DScript vs Luau

- DScript is Dao's tiny command language (Ctrl+P prompt and `~/.daorc`), not Lua. It lives in `src/script/` (lexer → parser → interpreter).
- Adding a DScript command means: dispatch arm in `src/script/interp.rs`, errors carrying the statement line, tests in `src/script/mod.rs`, and updating the `COMMANDS` array, `HELP` constant, and README command list.
- The prompt keeps session history in `Core::prompt_history`; `Tab` completes from `script::COMMANDS` or the filesystem. Keep `COMMANDS` in sync with dispatch.
- Split panes carry relative weights in `src/windows.rs`; `resize_between`/`resize_focused`/`equalize` back mouse separator drags and `Ctrl+W +/-/</>`.
- `set list on` is rendered by the built-in editor plugin (`src/plugins/editor.luau`), which draws `·` for spaces, `→` for tabs, and trailing-space highlighting.
- `Tab` inserts a literal `\t`. The editor plugin expands tabs to `tab_width` display columns; the free `core::display_col`/`char_index_at_col` helpers provide the same mapping for horizontal scroll and hit-testing.
- `Ctrl+Left`/`Ctrl+Right` use `Core` word motions (`is_word_boundary` handles snake_case/camelCase) and matching-bracket jumps.
- `open`/`split`/`vsplit`/`new`/`vnew` create tiled panes with per-pane documents and focus them; `close` refuses dirty panes (`close!` forces), and `only`/`wincmd`/`window*`/`save_all`/`focus_editor` manage the layout.
- The Luau plugin API is the `dao` table built in `src/plugin/api.rs`. Plugin errors are not printed to the terminal; they go to `$DAO_LOG` (default: system temp `dao.log`). Use `dao.log(...)` for debugging.

## Gotchas

- DScript buffer commands use 1-based line/column coordinates (`goto 2 3`, `select 1 1 1 4`). The Luau API and mouse/canvas coordinates are 0-based.
- Window panes are content-relative; window `on_mouse` coordinates are also content-relative (and can go negative during a drag), with `screen_x`/`screen_y` for absolute cells. `dao.windows.create` now takes `split = "horizontal"|"vertical"` and `before`; geometry/set_rect/move/resize no longer exist. The core owns the frame tree, separators, focus, and pane status lines.
- Tiled panes reserve one status row when more than one pane is visible; the bottom terminal row remains the command/message line. Root editor ops are offset into the root pane, so plugin draw ops are always pane-relative.
- Tests are module-local `#[cfg(test)]` blocks; there is no `tests/` directory. TUI rendering is covered with ratatui's `TestBackend` in `ui.rs`; terminal behavior still needs manual verification with `cargo run -- <file>`.
- Useful env vars: `DAO_LOG` (log path), `DAO_NO_BUILTIN` (disable editor plugin), `DAO_NO_CLIPBOARD` (force in-process clipboard).
