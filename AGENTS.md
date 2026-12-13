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
- `src/core.rs` owns buffer interaction, cursors/selection, options, search, folding, and windows. It contains no rendering.
- Plugins draw into a `Canvas` (`src/render.rs` ops), and `src/ui.rs` replays those ops and plugin windows, then paints the core-owned status line/prompt on top. Plugins never touch ratatui directly.
- The code renderer is the built-in plugin `src/plugins/editor.luau`, embedded with `include_str!`. It—not the core—draws the gutter/text/cursors and handles mouse clicks. Rebuild after editing it. `DAO_NO_BUILTIN=1` runs the bare core.
- Plugin load order: built-in, then `$XDG_CONFIG_HOME/dao/plugins` (or `~/.config/dao/plugins`), then `./plugins`. Rendering runs in registration order; input runs in reverse, so local/user plugins get first chance to consume keys.
- Input order in `src/app.rs`: command/search prompt first, then a focused plugin window's `on_key`, then hard-coded core shortcuts (save/quit, clipboard, history, find/replace, multi-cursor, Alt+line moves), then global plugin `on_key`, then default editing in core. Plugins cannot override those core shortcuts unless a focused window consumes the key first.
- Mouse handling is plugin-driven. Events over a window go to that window (clicking focuses it and brings it to front); drags stay captured by the window where they started. The core supplies the click count, and the status line is core-owned and always drawn last.

## DScript vs Luau

- DScript is Dao's tiny command language (Ctrl+P prompt and `~/.daorc`), not Lua. It lives in `src/script/` (lexer → parser → interpreter).
- Adding a DScript command means: dispatch arm in `src/script/interp.rs`, errors carrying the statement line, tests in `src/script/mod.rs`, and updating both the `HELP` constant in `interp.rs` and the README command list.
- The Luau plugin API is the `dao` table built in `src/plugin/api.rs`. Plugin errors are not printed to the terminal; they go to `$DAO_LOG` (default: system temp `dao.log`). Use `dao.log(...)` for debugging.

## Gotchas

- DScript buffer commands use 1-based line/column coordinates (`goto 2 3`, `select 1 1 1 4`). The Luau API and mouse/canvas coordinates are 0-based.
- Window content canvases are content-relative; window `on_mouse` coordinates are also content-relative (and can go negative during a drag), with `screen_x`/`screen_y` for absolute cells. The core owns borders/titles/focus/z-order; plugins pass `on_render`/`on_key`/`on_mouse`/`on_close` to `dao.windows.create`.
- Tests are module-local `#[cfg(test)]` blocks; there is no `tests/` directory. TUI rendering is covered with ratatui's `TestBackend` in `ui.rs`; terminal behavior still needs manual verification with `cargo run -- <file>`.
- Useful env vars: `DAO_LOG` (log path), `DAO_NO_BUILTIN` (disable editor plugin), `DAO_NO_CLIPBOARD` (force in-process clipboard).
