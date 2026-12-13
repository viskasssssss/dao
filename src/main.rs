//! Dao — a modern, simple terminal text editor with a Luau plugin system.
//!
//! Usage: `dao [FILE...]`

mod app;
mod buffer;
mod clipboard;
mod core;
mod folding;
mod history;
mod plugin;
mod render;
mod script;
mod search;
mod ui;
mod windows;

use std::cell::RefCell;
use std::io;
use std::panic;
use std::path::PathBuf;
use std::rc::Rc;

use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use crate::buffer::Buffer;
use crate::core::{Core, Status};
use crate::plugin::Host;

/// The built-in code-rendering plugin. Compiled into the binary.
const BUILTIN_EDITOR: &str = include_str!("plugins/editor.luau");

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return Ok(());
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("dao {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let buffer = match args.first() {
        Some(path) => load_buffer(path)?,
        None => Buffer::empty(),
    };

    // Shared editor model. Plugins receive a handle to this through the `dao` API.
    let core = Rc::new(RefCell::new(Core::new(buffer)));

    // Extra command-line files open as tiled panes below the first file.
    for path in args.iter().skip(1) {
        let buffer = load_buffer(path)?;
        core.borrow_mut().open_editor_window(
            buffer,
            crate::windows::SplitDirection::Horizontal,
            false,
        );
    }
    if args.len() > 1 {
        core.borrow_mut().focus_editor();
    }

    // Build the plugin VM and load plugins: built-in first, then user plugins.
    let host = Host::new(core.clone()).map_err(lua_to_io)?;
    // `DAO_NO_BUILTIN=1` starts the editor with no code rendering at all,
    // which shows that the buffer/core/status line are independent of plugins.
    if std::env::var_os("DAO_NO_BUILTIN").is_none() {
        host.load_plugin("builtin/editor.luau", BUILTIN_EDITOR)
            .map_err(lua_to_io)?;
    }
    load_user_plugins(&host);

    // Run the user's startup script, if present.
    run_daorc(&core);

    let mut terminal = setup_terminal()?;
    let mut app = app::App::new(core, host);

    let result = app.run(&mut terminal);

    restore_terminal(&mut terminal)?;
    result
}

/// Open a file, or start a new buffer targeting that path if it doesn't exist.
fn load_buffer(path: &str) -> io::Result<Buffer> {
    match Buffer::from_file(path) {
        Ok(buffer) => Ok(buffer),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let mut buffer = Buffer::empty();
            buffer.path = Some(path.to_string());
            Ok(buffer)
        }
        Err(e) => Err(e),
    }
}

/// Load `*.luau` plugins from user config and a local `plugins/` directory.
fn load_user_plugins(host: &Host) {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        dirs.push(PathBuf::from(xdg).join("dao").join("plugins"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(
            PathBuf::from(home)
                .join(".config")
                .join("dao")
                .join("plugins"),
        );
    }
    dirs.push(PathBuf::from("plugins"));

    for dir in dirs {
        let mut files: Vec<PathBuf> = match std::fs::read_dir(&dir) {
            Ok(entries) => entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "luau"))
                .collect(),
            Err(_) => continue,
        };
        files.sort();

        for path in files {
            match std::fs::read_to_string(&path) {
                Ok(source) => {
                    let name = path.display().to_string();
                    if let Err(e) = host.load_plugin(&name, &source) {
                        log_line(&format!("failed to load plugin {name}: {e}"));
                    }
                }
                Err(e) => log_line(&format!("failed to read plugin {}: {e}", path.display())),
            }
        }
    }
}

/// Run `~/.daorc` at startup, if it exists. Errors are logged and surfaced in
/// the status line rather than aborting startup.
fn run_daorc(core: &Rc<RefCell<Core>>) {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let path = PathBuf::from(home).join(".daorc");
    if !path.exists() {
        return;
    }
    match std::fs::read_to_string(&path) {
        Ok(source) => {
            let mut c = core.borrow_mut();
            if let Err(e) = script::run(&source, &mut c) {
                let message = format!(".daorc: {e}");
                log_line(&message);
                c.status = Some(Status {
                    text: message,
                    is_error: true,
                });
            }
        }
        Err(e) => log_line(&format!("cannot read {}: {e}", path.display())),
    }
}

fn setup_terminal() -> io::Result<Terminal<CrosstermBackend<io::Stdout>>> {
    enable_raw_mode()?;

    // Restore the terminal on panic so a crash never leaves a broken shell.
    let default_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            PopKeyboardEnhancementFlags,
            LeaveAlternateScreen,
            DisableBracketedPaste,
            DisableMouseCapture
        );
        default_hook(info);
    }));

    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    )?;

    let backend = CrosstermBackend::new(stdout);
    Terminal::new(backend)
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        PopKeyboardEnhancementFlags,
        LeaveAlternateScreen,
        DisableBracketedPaste,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;
    Ok(())
}

fn lua_to_io(e: mlua::Error) -> io::Error {
    io::Error::other(e.to_string())
}

fn log_line(message: &str) {
    use std::io::Write;
    let path = std::env::var_os("DAO_LOG")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("dao.log"));
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{message}");
    }
}

fn print_usage() {
    println!(
        "dao {} — a simple terminal text editor\n\n\
         Usage: dao [FILE...]\n\n\
         Keys:\n  \
         Arrows / Home / End / PgUp / PgDn   Move the cursor\n  \
         Ctrl+Left / Ctrl+Right               Word boundary / matching bracket\n  \
         Enter                                New line\n  \
         Tab                                  Insert a tab\n  \
         Backspace / Delete                   Delete text\n  \
         Ctrl+Z / Ctrl+Y                      Undo / redo\n  \
         Ctrl+D                               Select next occurrence / add cursor\n  \
         Ctrl+Shift+D                         Duplicate line\n  \
         Ctrl+A                               Select all\n  \
         Ctrl+C / Ctrl+X / Ctrl+V             Copy / cut / paste\n  \
         Ctrl+F / Ctrl+H                      Find / replace\n  \
         Alt+Up / Alt+Down                    Move line up / down\n  \
         Ctrl+P / Alt+X                       DScript command prompt\n  \
         Ctrl+S                               Save\n  \
         Ctrl+Shift+S                         Save all windows\n  \
         Ctrl+N                               New split window\n  \
         Ctrl+W h/j/k/l                       Focus split left/down/up/right\n  \
         Ctrl+W w                             Next split\n  \
         Ctrl+W c                             Close focused split\n  \
         Ctrl+W o                             Close other splits\n  \
         Ctrl+W +/-                           Resize split height\n  \
         Ctrl+W </>                           Resize split width\n  \
         Ctrl+W =                             Equalize splits\n  \
         Ctrl+Tab / Ctrl+Shift+Tab            Next / previous split\n  \
         Ctrl+Q                               Quit\n  \
         Esc                                  Collapse extra cursors\n\n\
         Find / replace:\n  \
         Enter / Shift+Enter                  Next / previous match\n  \
         Tab                                  Switch to the replacement field\n  \
         Esc                                  Close\n\n\
         Mouse:\n  \
         Click                                Focus a split / place the cursor\n  \
         Drag                                 Select text\n  \
         Double / triple click                Select word / line\n  \
         Alt+click                            Add a cursor\n  \
         Click a gutter marker                Fold / unfold\n  \
         Scroll wheel                         Scroll the view\n\n\
         DScript:\n  \
         ~/.daorc runs automatically at startup; plugins can call dao.ds.run()\n  \
         prompt: Up/Down history, Tab completes commands and paths\n  \
         open/split FILE and vsplit FILE open tiled windows; wincmd h/j/k/l\n  \
         auto_indent and auto_close are on by default:\n  \
         set auto_indent off    set auto_close off    set list on\n  \
         folding is off by default; enable indentation folding with:\n  \
         set folding on\n\n\
         Plugins:\n  \
         Luau plugins load from ./plugins and $XDG_CONFIG_HOME/dao/plugins\n",
        env!("CARGO_PKG_VERSION")
    );
}
