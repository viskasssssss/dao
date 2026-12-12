//! DScript interpreter: evaluates the AST against the editor core.

use super::parser::{Expr, Stmt};
use super::{run_depth, ScriptError};
use crate::buffer::Buffer;
use crate::core::{Core, Status};

const HELP: &str = "commands: echo set goto insert newline backspace delete open save quit scroll clear source help";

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
            if key == "tab_width" {
                match value.trim().parse::<usize>() {
                    Ok(n) if n >= 1 => {}
                    _ => {
                        return Err(ScriptError::new(
                            line,
                            "tab_width must be a positive integer",
                        ))
                    }
                }
            }
            core.options.insert(key.clone(), value);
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
            Ok(())
        }
        "insert" => {
            core.buffer.insert_str(&args.join(" "));
            Ok(())
        }
        "newline" => {
            core.buffer.insert_newline();
            Ok(())
        }
        "backspace" => {
            core.buffer.backspace();
            Ok(())
        }
        "delete" => {
            core.buffer.delete();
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
                    core.buffer.row = 0;
                    core.buffer.col = 0;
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
            let max = core.buffer.line_count().saturating_sub(1);
            core.scroll = row.saturating_sub(1).min(max);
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
