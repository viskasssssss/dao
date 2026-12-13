//! DScript interpreter: evaluates the AST against the editor core.

use super::parser::{Expr, Stmt};
use super::{run_depth, ScriptError};
use crate::buffer::Buffer;
use crate::core::{Core, Status};
use crate::windows::{SplitDirection, WindowDirection};

const HELP: &str = "commands: echo set goto insert newline backspace delete open split vsplit new vnew save save_all quit close close! only wincmd windows window_next window_prev window focus_editor scroll clear source select select_all select_word select_line clear_selection copy cut paste undo redo find find_next find_prev replace clear_search cursor_add cursor_next cursor_clear duplicate_line move_line_up move_line_down fold_toggle help";

/// Every command name accepted by the interpreter, for prompt completion.
pub const COMMANDS: &[&str] = &[
    "echo",
    "set",
    "goto",
    "insert",
    "newline",
    "backspace",
    "delete",
    "open",
    "split",
    "vsplit",
    "new",
    "vnew",
    "save",
    "save_all",
    "quit",
    "close",
    "close!",
    "only",
    "wincmd",
    "windows",
    "window_next",
    "window_prev",
    "window",
    "focus_editor",
    "scroll",
    "clear",
    "source",
    "select",
    "select_all",
    "select_word",
    "select_line",
    "clear_selection",
    "copy",
    "cut",
    "paste",
    "undo",
    "redo",
    "find",
    "find_next",
    "find_prev",
    "replace",
    "clear_search",
    "cursor_add",
    "cursor_next",
    "cursor_clear",
    "duplicate_line",
    "move_line_up",
    "move_line_down",
    "fold_toggle",
    "help",
];

/// Execute a list of statements. `depth` guards against `source` loops.
pub fn exec(stmts: &[Stmt], core: &mut Core, depth: usize) -> Result<(), ScriptError> {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, value, line } => {
                let v = eval(value, core, *line)?;
                core.vars.insert(name.clone(), v);
            }
            Stmt::Command { name, args, line } => {
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    vals.push(eval(a, core, *line)?);
                }
                dispatch(name, &vals, *line, core, depth)?;
            }
        }
    }
    Ok(())
}

fn eval(expr: &Expr, core: &Core, line: usize) -> Result<String, ScriptError> {
    match expr {
        Expr::Lit(s) => Ok(s.clone()),
        Expr::Var(name) => core
            .vars
            .get(name)
            .cloned()
            .ok_or_else(|| ScriptError::new(line, format!("undefined variable '${name}'"))),
        Expr::Concat(a, b) => {
            let left = eval(a, core, line)?;
            let right = eval(b, core, line)?;
            Ok(add_or_concat(&left, &right))
        }
    }
}

/// `+` adds two numeric-looking values, otherwise concatenates them.
fn add_or_concat(left: &str, right: &str) -> String {
    if let (Ok(a), Ok(b)) = (left.trim().parse::<f64>(), right.trim().parse::<f64>()) {
        return format_number(a + b);
    }
    let mut out = String::with_capacity(left.len() + right.len());
    out.push_str(left);
    out.push_str(right);
    out
}

fn format_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn dispatch(
    name: &str,
    args: &[String],
    line: usize,
    core: &mut Core,
    depth: usize,
) -> Result<(), ScriptError> {
    match name {
        "echo" => {
            core.status = Some(Status {
                text: args.join(" "),
                is_error: false,
            });
            Ok(())
        }
        "clear" => {
            core.status = None;
            Ok(())
        }
        "set" => {
            if args.len() < 2 {
                return Err(ScriptError::new(line, "usage: set <option> <value>"));
            }
            let key = &args[0];
            let value = args[1..].join(" ");
            match key.as_str() {
                "tab_width" => match value.trim().parse::<usize>() {
                    Ok(n) if n >= 1 => {}
                    _ => {
                        return Err(ScriptError::new(
                            line,
                            "tab_width must be a positive integer",
                        ))
                    }
                },
                "auto_indent" | "auto_close" | "folding" | "list" => {
                    let normalized = value.trim().to_ascii_lowercase();
                    if !matches!(
                        normalized.as_str(),
                        "on" | "off" | "true" | "false" | "1" | "0" | "yes" | "no"
                    ) {
                        return Err(ScriptError::new(line, format!("{key} must be on or off")));
                    }
                }
                _ => {}
            }
            core.set_option(key, &value);
            Ok(())
        }
        "goto" => {
            if args.is_empty() {
                return Err(ScriptError::new(line, "usage: goto <line> [column]"));
            }
            let row = parse_usize(&args[0], line, "line")?;
            let col = if args.len() > 1 {
                parse_usize(&args[1], line, "column")?
            } else {
                1
            };
            core.set_cursor(row as i64 - 1, col as i64 - 1);
            core.clear_selection();
            Ok(())
        }
        "insert" => {
            core.insert_text(&args.join(" "));
            Ok(())
        }
        "newline" => {
            core.edit_newline();
            Ok(())
        }
        "backspace" => {
            core.edit_backspace();
            Ok(())
        }
        "delete" => {
            core.edit_delete();
            Ok(())
        }
        "open" | "split" => open_in_split(core, args, line, SplitDirection::Horizontal),
        "vsplit" => open_in_split(core, args, line, SplitDirection::Vertical),
        "new" => open_in_split(core, args, line, SplitDirection::Horizontal),
        "vnew" => open_in_split(core, args, line, SplitDirection::Vertical),
        "save" => match core.buffer.save() {
            Ok(()) => {
                core.mark_saved();
                core.status = Some(Status {
                    text: "Saved".to_string(),
                    is_error: false,
                });
                Ok(())
            }
            Err(e) => Err(ScriptError::new(line, format!("save failed: {e}"))),
        },
        "save_all" => {
            let (saved, errors) = core.save_all();
            let text = if !errors.is_empty() {
                if saved == 0 {
                    format!("Save failed: {}", errors.join("; "))
                } else {
                    format!("Saved {saved}; failed: {}", errors.join("; "))
                }
            } else if saved == 0 {
                "No changes to save".to_string()
            } else {
                format!("Saved {saved} document(s)")
            };
            core.status = Some(Status {
                text,
                is_error: !errors.is_empty(),
            });
            Ok(())
        }
        "quit" => {
            core.handle_quit();
            Ok(())
        }
        "close" | "close!" => {
            let force = name == "close!";
            let Some(id) = core.focused_window_id() else {
                core.status = Some(Status {
                    text: "No window to close".to_string(),
                    is_error: true,
                });
                return Ok(());
            };
            if !force && core.window_dirty(id) {
                core.status = Some(Status {
                    text: "Unsaved changes — save first, or use close!".to_string(),
                    is_error: true,
                });
                return Ok(());
            }
            if core.window_has_document(id) {
                core.close_window(id);
                core.sync_to_focus();
            } else {
                core.request_close_window(id);
            }
            core.status = Some(Status {
                text: "Closed window".to_string(),
                is_error: false,
            });
            Ok(())
        }
        "windows" => {
            if core.window_count() == 0 {
                core.status = Some(Status {
                    text: "No windows".to_string(),
                    is_error: false,
                });
                return Ok(());
            }
            let focused = core.focused_window_id();
            let list: Vec<String> = core
                .windows()
                .iter()
                .map(|window| {
                    let title = core
                        .window_display_title(window.id)
                        .unwrap_or_else(|| window.title.clone());
                    let marker = if focused == Some(window.id) { "*" } else { "" };
                    format!("{marker}#{} {title}", window.id)
                })
                .collect();
            core.status = Some(Status {
                text: list.join(" | "),
                is_error: false,
            });
            Ok(())
        }
        "window" => {
            if args.is_empty() {
                return Err(ScriptError::new(line, "usage: window <id>"));
            }
            let id = parse_usize(&args[0], line, "window id")? as u32;
            if !core.focus_window(id) {
                return Err(ScriptError::new(line, format!("no window with id {id}")));
            }
            core.sync_to_focus();
            Ok(())
        }
        "window_next" => {
            core.cycle_windows(false);
            core.sync_to_focus();
            Ok(())
        }
        "window_prev" => {
            core.cycle_windows(true);
            core.sync_to_focus();
            Ok(())
        }
        "focus_editor" => {
            core.focus_editor();
            core.sync_to_focus();
            Ok(())
        }
        "only" => {
            let keep = core.focused_window_id();
            core.only_window(keep);
            core.sync_to_focus();
            core.status = Some(Status {
                text: "Only window".to_string(),
                is_error: false,
            });
            Ok(())
        }
        "wincmd" => {
            if args.is_empty() {
                return Err(ScriptError::new(
                    line,
                    "usage: wincmd h|j|k|l|w|W|c|o|=|+| -|>|<|s|v",
                ));
            }
            match args[0].as_str() {
                "h" | "left" => {
                    if !core.focus_direction(WindowDirection::Left) {
                        core.status = Some(Status {
                            text: "No window to the left".to_string(),
                            is_error: true,
                        });
                    } else {
                        core.sync_to_focus();
                    }
                }
                "j" | "down" => {
                    if !core.focus_direction(WindowDirection::Down) {
                        core.status = Some(Status {
                            text: "No window below".to_string(),
                            is_error: true,
                        });
                    } else {
                        core.sync_to_focus();
                    }
                }
                "k" | "up" => {
                    if !core.focus_direction(WindowDirection::Up) {
                        core.status = Some(Status {
                            text: "No window above".to_string(),
                            is_error: true,
                        });
                    } else {
                        core.sync_to_focus();
                    }
                }
                "l" | "right" => {
                    if !core.focus_direction(WindowDirection::Right) {
                        core.status = Some(Status {
                            text: "No window to the right".to_string(),
                            is_error: true,
                        });
                    } else {
                        core.sync_to_focus();
                    }
                }
                "w" => {
                    core.cycle_windows(false);
                    core.sync_to_focus();
                }
                "W" => {
                    core.cycle_windows(true);
                    core.sync_to_focus();
                }
                "c" => dispatch("close", &[], line, core, depth)?,
                "o" => dispatch("only", &[], line, core, depth)?,
                "=" => {
                    core.equalize_windows();
                    core.status = Some(Status {
                        text: "Windows are equal".to_string(),
                        is_error: false,
                    });
                }
                "+" => {
                    if !core.resize_focused(SplitDirection::Horizontal, 1) {
                        core.status = Some(Status {
                            text: "No horizontal split to resize".to_string(),
                            is_error: true,
                        });
                    }
                }
                "-" => {
                    if !core.resize_focused(SplitDirection::Horizontal, -1) {
                        core.status = Some(Status {
                            text: "No horizontal split to resize".to_string(),
                            is_error: true,
                        });
                    }
                }
                ">" => {
                    if !core.resize_focused(SplitDirection::Vertical, 1) {
                        core.status = Some(Status {
                            text: "No vertical split to resize".to_string(),
                            is_error: true,
                        });
                    }
                }
                "<" => {
                    if !core.resize_focused(SplitDirection::Vertical, -1) {
                        core.status = Some(Status {
                            text: "No vertical split to resize".to_string(),
                            is_error: true,
                        });
                    }
                }
                "s" => open_in_split(core, &[], line, SplitDirection::Horizontal)?,
                "v" => open_in_split(core, &[], line, SplitDirection::Vertical)?,
                other => {
                    return Err(ScriptError::new(
                        line,
                        format!("unknown wincmd command '{other}'"),
                    ))
                }
            }
            Ok(())
        }
        "scroll" => {
            if args.is_empty() {
                return Err(ScriptError::new(line, "usage: scroll <line>"));
            }
            let row = parse_usize(&args[0], line, "line")?;
            core.scroll_to_buffer_row(row.saturating_sub(1));
            Ok(())
        }
        "source" => {
            if args.is_empty() {
                return Err(ScriptError::new(line, "usage: source <path>"));
            }
            let path = expand_path(&args.join(" "));
            let source = std::fs::read_to_string(&path)
                .map_err(|e| ScriptError::new(line, format!("cannot read '{path}': {e}")))?;
            run_depth(&source, core, depth + 1)
        }
        "select" => {
            if args.len() != 4 {
                return Err(ScriptError::new(
                    line,
                    "usage: select <line> <col> <line> <col>",
                ));
            }
            let r1 = parse_usize(&args[0], line, "line")?;
            let c1 = parse_usize(&args[1], line, "column")?;
            let r2 = parse_usize(&args[2], line, "line")?;
            let c2 = parse_usize(&args[3], line, "column")?;
            core.set_selection(r1 as i64 - 1, c1 as i64 - 1, r2 as i64 - 1, c2 as i64 - 1);
            Ok(())
        }
        "select_all" => {
            core.select_all();
            Ok(())
        }
        "select_word" => {
            if args.len() < 2 {
                return Err(ScriptError::new(line, "usage: select_word <line> <col>"));
            }
            let row = parse_usize(&args[0], line, "line")?;
            let col = parse_usize(&args[1], line, "column")?;
            core.select_word(row as i64 - 1, col as i64 - 1);
            Ok(())
        }
        "select_line" => {
            if args.is_empty() {
                return Err(ScriptError::new(line, "usage: select_line <line>"));
            }
            let row = parse_usize(&args[0], line, "line")?;
            core.select_line(row as i64 - 1);
            Ok(())
        }
        "clear_selection" => {
            core.clear_selection();
            Ok(())
        }
        "copy" => {
            core.copy();
            core.status = Some(Status {
                text: "Copied".to_string(),
                is_error: false,
            });
            Ok(())
        }
        "cut" => {
            core.cut();
            core.status = Some(Status {
                text: "Cut".to_string(),
                is_error: false,
            });
            Ok(())
        }
        "paste" => {
            if core.paste() {
                core.status = Some(Status {
                    text: "Pasted".to_string(),
                    is_error: false,
                });
                Ok(())
            } else {
                Err(ScriptError::new(line, "clipboard is empty"))
            }
        }
        "undo" => {
            let ok = core.undo();
            core.status = Some(Status {
                text: if ok { "Undo" } else { "Nothing to undo" }.to_string(),
                is_error: !ok,
            });
            Ok(())
        }
        "redo" => {
            let ok = core.redo();
            core.status = Some(Status {
                text: if ok { "Redo" } else { "Nothing to redo" }.to_string(),
                is_error: !ok,
            });
            Ok(())
        }
        "find" => {
            if args.is_empty() {
                return Err(ScriptError::new(line, "usage: find <query>"));
            }
            let query = args.join(" ");
            core.search_set_query(&query);
            let count = core.search.matches.len();
            if count > 0 {
                core.search_jump_first();
            }
            core.status = Some(Status {
                text: if count == 0 {
                    format!("No matches for '{query}'")
                } else {
                    format!("{count} match(es)")
                },
                is_error: count == 0,
            });
            Ok(())
        }
        "find_next" => {
            if !core.search_next(false) {
                core.status = Some(Status {
                    text: "No matches".to_string(),
                    is_error: true,
                });
            }
            Ok(())
        }
        "find_prev" => {
            if !core.search_next(true) {
                core.status = Some(Status {
                    text: "No matches".to_string(),
                    is_error: true,
                });
            }
            Ok(())
        }
        "replace" => {
            if args.len() < 2 {
                return Err(ScriptError::new(line, "usage: replace <find> <replace>"));
            }
            let find = args[0].clone();
            let replacement = args[1..].join(" ");
            let count = core.search_replace_all(&find, &replacement);
            core.status = Some(Status {
                text: format!("Replaced {count}"),
                is_error: false,
            });
            Ok(())
        }
        "clear_search" => {
            core.search_clear();
            Ok(())
        }
        "cursor_add" => {
            if args.len() < 2 {
                return Err(ScriptError::new(line, "usage: cursor_add <line> <col>"));
            }
            let row = parse_usize(&args[0], line, "line")?;
            let col = parse_usize(&args[1], line, "column")?;
            core.add_cursor(row as i64 - 1, col as i64 - 1);
            core.status = Some(Status {
                text: format!("{} cursors", core.cursor_count()),
                is_error: false,
            });
            Ok(())
        }
        "cursor_next" => {
            let ok = core.select_next_occurrence();
            core.status = Some(Status {
                text: if ok {
                    format!("{} cursors", core.cursor_count())
                } else {
                    "No more matches".to_string()
                },
                is_error: !ok,
            });
            Ok(())
        }
        "cursor_clear" => {
            core.collapse_cursors();
            Ok(())
        }
        "duplicate_line" => {
            core.duplicate_line();
            Ok(())
        }
        "move_line_up" => {
            if !core.move_lines_up() {
                core.status = Some(Status {
                    text: "Already at the top".to_string(),
                    is_error: true,
                });
            }
            Ok(())
        }
        "move_line_down" => {
            if !core.move_lines_down() {
                core.status = Some(Status {
                    text: "Already at the bottom".to_string(),
                    is_error: true,
                });
            }
            Ok(())
        }
        "fold_toggle" => {
            if args.is_empty() {
                return Err(ScriptError::new(line, "usage: fold_toggle <line>"));
            }
            let row = parse_usize(&args[0], line, "line")?;
            if !core.folding.enabled {
                core.set_folding_enabled(true);
            }
            if !core.toggle_fold_at(row.saturating_sub(1)) {
                core.status = Some(Status {
                    text: "No fold at that line".to_string(),
                    is_error: true,
                });
            }
            Ok(())
        }
        "help" => {
            core.status = Some(Status {
                text: HELP.to_string(),
                is_error: false,
            });
            Ok(())
        }
        other => Err(ScriptError::new(line, format!("unknown command '{other}'"))),
    }
}

fn open_in_split(
    core: &mut Core,
    args: &[String],
    line: usize,
    direction: SplitDirection,
) -> Result<(), ScriptError> {
    let path = if args.is_empty() {
        None
    } else {
        Some(expand_path(&args.join(" ")))
    };

    if let Some(path) = &path {
        if core.root_path() == Some(path.as_str()) {
            core.focus_editor();
            core.sync_to_focus();
            core.status = Some(Status {
                text: format!("Already open: {path}"),
                is_error: false,
            });
            return Ok(());
        }
        if let Some(id) = core.find_editor_window(path) {
            core.focus_window(id);
            core.sync_to_focus();
            core.status = Some(Status {
                text: format!("Already open: {path}"),
                is_error: false,
            });
            return Ok(());
        }
    }

    let buffer = match &path {
        Some(path) => match Buffer::from_file(path) {
            Ok(buffer) => buffer,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut buffer = Buffer::empty();
                buffer.path = Some(path.clone());
                buffer
            }
            Err(e) => return Err(ScriptError::new(line, format!("cannot open '{path}': {e}"))),
        },
        None => Buffer::empty(),
    };

    let title = crate::core::buffer_name(&buffer);
    let id = core.open_editor_window(buffer, direction, true);
    core.focus_window(id);
    core.sync_to_focus();
    core.status = Some(Status {
        text: match &path {
            Some(path) => format!("Opened {path}"),
            None => format!("New window: {title}"),
        },
        is_error: false,
    });
    Ok(())
}

fn parse_usize(value: &str, line: usize, what: &str) -> Result<usize, ScriptError> {
    value.trim().parse::<usize>().map_err(|_| {
        ScriptError::new(
            line,
            format!("{what} must be a non-negative integer, got '{value}'"),
        )
    })
}

/// Expand a leading `~` to the user's home directory.
pub fn expand_path(path: &str) -> String {
    let path = path.trim();
    if path == "~" {
        return home_dir().unwrap_or_else(|| "~".to_string());
    }
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = home_dir() {
            return format!("{home}/{rest}");
        }
    }
    path.to_string()
}

fn home_dir() -> Option<String> {
    std::env::var("HOME").ok()
}
