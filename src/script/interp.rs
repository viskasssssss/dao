//! DScript interpreter: evaluates the AST against the editor core.

use super::parser::{Expr, Stmt};
use super::{run_depth, ScriptError};
use crate::buffer::Buffer;
use crate::core::{Core, Status};

const HELP: &str = "commands: echo set goto insert newline backspace delete open save quit scroll clear source select select_all select_word select_line clear_selection copy cut paste undo redo find find_next find_prev replace clear_search cursor_add cursor_next cursor_clear duplicate_line move_line_up move_line_down fold_toggle help";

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
                "auto_indent" | "auto_close" | "folding" => {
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
        "open" => {
            if args.is_empty() {
                return Err(ScriptError::new(line, "usage: open <path>"));
            }
            let path = expand_path(&args.join(" "));
            match Buffer::from_file(&path) {
                Ok(buffer) => {
                    core.buffer = buffer;
                    core.scroll = 0;
                    core.hscroll = 0;
                    core.set_cursor(0, 0);
                    core.invalidate_folds();
                    core.reset_history();
                    core.status = Some(Status {
                        text: format!("Opened {path}"),
                        is_error: false,
                    });
                    Ok(())
                }
                Err(e) => Err(ScriptError::new(line, format!("cannot open '{path}': {e}"))),
            }
        }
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
        "quit" => {
            core.handle_quit();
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
