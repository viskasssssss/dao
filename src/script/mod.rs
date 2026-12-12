//! DScript — Dao's small, fast built-in scripting language.
//!
//! DScript is used for:
//!   * commands typed in the prompt (Ctrl+P or Alt+X),
//!   * `~/.daorc`, run automatically at startup,
//!   * plugins, via `dao.ds.run(source)`.
//!
//! It is intentionally minimal: one command per statement, `let` variables,
//! string/number literals, `$variable` references, `+` (add-or-concatenate),
//! comments with `#`, and `;` to separate statements on one line.
//!
//! Example:
//!
//! ```text
//! # ~/.daorc
//! set tab_width 2
//! let project = "~/src/app"
//! echo "ready: " + $project
//! ```
//!
//! Execution is a single lex → parse → walk pass with no regex or reflection,
//! so even large scripts run in microseconds.

mod interp;
mod lexer;
mod parser;

use std::fmt;

pub use interp::expand_path;

use crate::core::Core;

/// Maximum `source` nesting depth, to catch accidental loops.
const MAX_DEPTH: usize = 32;

/// An error produced while lexing, parsing, or running DScript.
#[derive(Debug, Clone)]
pub struct ScriptError {
    /// 1-based line number, or 0 when not tied to a line.
    pub line: usize,
    pub message: String,
}

impl ScriptError {
    pub fn new(line: usize, message: impl Into<String>) -> Self {
        ScriptError {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "line {}: {}", self.line, self.message)
        } else {
            write!(f, "{}", self.message)
        }
    }
}

impl std::error::Error for ScriptError {}

/// Execute DScript source against the editor core.
pub fn run(source: &str, core: &mut Core) -> Result<(), ScriptError> {
    run_depth(source, core, 0)
}

fn run_depth(source: &str, core: &mut Core, depth: usize) -> Result<(), ScriptError> {
    if depth > MAX_DEPTH {
        return Err(ScriptError::new(
            0,
            "source nesting is too deep (possible loop)",
        ));
    }
    let tokens = lexer::lex(source)?;
    let stmts = parser::parse(&tokens)?;
    interp::exec(&stmts, core, depth)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;

    fn core_with(text: &str) -> Core {
        let mut buffer = Buffer::empty();
        buffer.insert_str(text);
        Core::new(buffer)
    }

    fn run_ok(source: &str, core: &mut Core) {
        if let Err(e) = run(source, core) {
            panic!("script failed: {e}");
        }
    }

    #[test]
    fn echo_sets_status() {
        let mut core = core_with("");
        run_ok(r#"echo "hello world""#, &mut core);
        assert_eq!(core.status.as_ref().unwrap().text, "hello world");
        assert!(!core.status.as_ref().unwrap().is_error);
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let mut core = core_with("");
        run_ok("# a comment\n\n   \n# another\necho done", &mut core);
        assert_eq!(core.status.as_ref().unwrap().text, "done");
    }

    #[test]
    fn variables_and_concatenation() {
        let mut core = core_with("");
        run_ok(
            r#"
            let who = "world"
            let greeting = "hello " + $who
            echo $greeting
            "#,
            &mut core,
        );
        assert_eq!(core.status.as_ref().unwrap().text, "hello world");
    }

    #[test]
    fn numeric_addition() {
        let mut core = core_with("");
        run_ok("let n = 1 + 2 + 3\necho $n", &mut core);
        assert_eq!(core.status.as_ref().unwrap().text, "6");
    }

    #[test]
    fn semicolons_separate_statements() {
        let mut core = core_with("abc");
        run_ok("goto 1 1; insert XY", &mut core);
        assert_eq!(core.buffer.line(0), "XYabc");
    }

    #[test]
    fn goto_is_one_based() {
        let mut core = core_with("abc\ndef\nghi");
        run_ok("goto 2 3", &mut core);
        assert_eq!((core.buffer.row, core.buffer.col), (1, 2));
    }

    #[test]
    fn set_changes_options() {
        let mut core = core_with("");
        assert_eq!(core.tab_width(), 4);
        run_ok("set tab_width 2", &mut core);
        assert_eq!(core.tab_width(), 2);
    }

    #[test]
    fn invalid_tab_width_errors() {
        let mut core = core_with("");
        let err = run("set tab_width zero", &mut core).unwrap_err();
        assert!(err.message.contains("tab_width"), "{err}");
    }

    #[test]
    fn undefined_variable_errors() {
        let mut core = core_with("");
        let err = run("echo $nope", &mut core).unwrap_err();
        assert!(err.message.contains("undefined variable"), "{err}");
        assert_eq!(err.line, 1);
    }

    #[test]
    fn unknown_command_reports_line() {
        let mut core = core_with("");
        let err = run("\n\nbogus arg", &mut core).unwrap_err();
        assert!(err.message.contains("unknown command 'bogus'"), "{err}");
        assert_eq!(err.line, 3);
    }

    #[test]
    fn unterminated_string_is_a_lex_error() {
        let mut core = core_with("");
        let err = run(r#"echo "oops"#, &mut core).unwrap_err();
        assert!(err.message.contains("unterminated string"), "{err}");
    }

    #[test]
    fn escaped_characters() {
        let mut core = core_with("");
        run_ok(r#"echo "a\tb\nc""#, &mut core);
        assert_eq!(core.status.as_ref().unwrap().text, "a\tb\nc");
    }

    #[test]
    fn open_reads_a_file() {
        let dir = std::env::temp_dir().join("dao-ds-open");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("file.txt");
        std::fs::write(&path, "one\ntwo\n").unwrap();

        let mut core = core_with("old");
        let script = format!("open {}", path.display());
        run_ok(&script, &mut core);
        assert_eq!(core.buffer.line(0), "one");
        assert_eq!(core.buffer.line(1), "two");
        assert_eq!((core.buffer.row, core.buffer.col), (0, 0));
    }

    #[test]
    fn source_runs_another_file() {
        let dir = std::env::temp_dir().join("dao-ds-source");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("part.ds");
        std::fs::write(&path, "let x = \"from source\"\n").unwrap();

        let mut core = core_with("");
        let script = format!("source {}\necho $x", path.display());
        run_ok(&script, &mut core);
        assert_eq!(core.status.as_ref().unwrap().text, "from source");
    }
}
