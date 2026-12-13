# Contributing to Dao

Thanks for your interest in Dao! This is a small, focused project, and
contributions of all sizes are welcome — bug reports, docs, plugins, and code.

By taking part you agree to be respectful and constructive in all interactions.

## Prerequisites

- A stable [Rust](https://rustup.rs) toolchain
- A C++ compiler (Luau is built from source via `mlua`)

## Getting started

```sh
git clone https://github.com/viskasssssss/dao.git
cd dao
cargo build
cargo test
cargo run -- main.py
```

Before opening a pull request, make sure these pass:

```sh
cargo fmt --check
cargo test
cargo build --release
```

## Project layout

| Path | What lives here |
| --- | --- |
| `src/buffer.rs` | Document model and edit operations |
| `src/core.rs` | Cursor, view, selection, prompt, options, documents, default editing |
| `src/history.rs` | Undo/redo with word/pause coalescing |
| `src/search.rs` | Find & replace state and matching |
| `src/folding.rs` | Optional indentation folding + plugin-provided ranges |
| `src/clipboard.rs` | System clipboard with an in-process fallback |
| `src/app.rs` | Event loop and input routing |
| `src/script/` | DScript lexer, parser, and interpreter |
| `src/plugin/` | Luau VM, dispatch, and the `dao` API |
| `src/render.rs` | Shared draw operations produced by plugins |
| `src/ui.rs` | Draws pane output, separators, status lines, and the command line |
| `src/windows.rs` | Vim-style tiled split tree, focus, and pane geometry |
| `src/plugins/` | Built-in Luau plugins (code rendering) |
| `examples/` | Example plugins and a sample `~/.daorc` |

## Adding a DScript command

1. Add a match arm in `src/script/interp.rs` (`dispatch`).
2. Add the name to the `COMMANDS` array (prompt completion) and update `HELP`.
3. Return a `ScriptError` with the statement's `line` on invalid input.
4. Add a unit test in `src/script/mod.rs` covering success and failure.
5. Update the command list in the README.

Keep commands small and predictable. Prefer clear errors over silent no-ops.

## Writing a plugin

See `examples/plugins/hello.luau` for a complete example. Plugins can:

- draw with `canvas:text(...)` and place the cursor with `canvas:set_cursor(...)`
- read the buffer through `dao.buffer.*`
- handle input with `on_key` / `on_mouse` (return `true` to consume)
- read or change the selection through `dao.selection.*`
- read/write the clipboard with `dao.clipboard.*` or `dao.copy/cut/paste`
- undo/redo with `dao.history.*`
- search and replace with `dao.search.*`
- manage cursors with `dao.cursors.*`
- create and manage tiled panes with `dao.windows.*` (`split`, focus, close,
  `on_render`/`on_key`/`on_mouse`/`on_close` callbacks)
- provide fold ranges with `dao.folding.set_ranges(...)` (e.g. brace- or LSP-based)
- run DScript with `dao.ds.run(source)` and inspect the returned error

Plugin errors are logged to `$DAO_LOG` (default: the system temp dir) rather
than printed to the terminal.

## Coding guidelines

- Run `cargo fmt` and keep the build free of warnings.
- Add tests for behaviour changes; the test suite is fast.
- Keep pull requests focused — one logical change per PR.
- Document public items and non-obvious logic with brief comments.
- Match the existing style: small modules, clear names, no unnecessary
  dependencies.

## Pull requests

1. Fork the repo and create a branch (`feat/...`, `fix/...`, `docs/...`).
2. Make your change, add tests, and run the checks above.
3. Describe the change and link any related issue.
4. Be responsive to review feedback.

## Reporting bugs

Open an issue with:

- Dao version (`dao --version`) and your OS/terminal
- Steps to reproduce
- Expected vs. actual behaviour
- Relevant log output (`DAO_LOG=/tmp/dao.log`)

## License

By contributing, you agree that your contributions are licensed under the
[MIT License](LICENSE).
