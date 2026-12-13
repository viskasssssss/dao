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

pub use interp::{expand_path, COMMANDS};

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
        assert_eq!(core.window_count(), 1);
    }

    #[test]
    fn open_creates_windows_with_independent_history() {
        let dir = std::env::temp_dir().join("dao-ds-multiwindow");
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        std::fs::write(&a, "one\n").unwrap();
        std::fs::write(&b, "two\n").unwrap();

        let mut core = core_with("root");
        run_ok(&format!("open {}", a.display()), &mut core);
        assert_eq!(core.window_count(), 1);
        assert_eq!(core.buffer.line(0), "one");
        run_ok("insert A", &mut core);
        assert_eq!(core.buffer.line(0), "Aone");

        run_ok(&format!("open {}", b.display()), &mut core);
        assert_eq!(core.window_count(), 2);
        assert_eq!(core.buffer.line(0), "two");
        run_ok("insert B", &mut core);
        assert_eq!(core.buffer.line(0), "Btwo");
        run_ok("undo", &mut core);
        assert_eq!(core.buffer.line(0), "two");

        // Each window keeps its own document and undo history.
        run_ok("window 1", &mut core);
        assert_eq!(core.buffer.line(0), "Aone");
        run_ok("undo", &mut core);
        assert_eq!(core.buffer.line(0), "one");
        assert_eq!(core.window_count(), 2);

        run_ok("focus_editor", &mut core);
        assert_eq!(core.buffer.line(0), "root");
    }

    #[test]
    fn close_refuses_dirty_editor_window_without_force() {
        let dir = std::env::temp_dir().join("dao-ds-close");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("file.txt");
        std::fs::write(&path, "text\n").unwrap();

        let mut core = core_with("");
        run_ok(&format!("open {}", path.display()), &mut core);
        run_ok("insert X", &mut core);
        run_ok("close", &mut core);
        assert_eq!(core.window_count(), 1);
        assert!(core.status.as_ref().unwrap().is_error);

        run_ok("close!", &mut core);
        assert_eq!(core.window_count(), 0);
    }

    #[test]
    fn save_all_and_open_deduplicate_paths() {
        let dir = std::env::temp_dir().join("dao-ds-save-all");
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        std::fs::write(&a, "one\n").unwrap();
        std::fs::write(&b, "two\n").unwrap();

        let mut core = core_with("root");
        run_ok(&format!("open {}", a.display()), &mut core);
        run_ok("insert A", &mut core);
        run_ok(&format!("open {}", b.display()), &mut core);
        run_ok("insert B", &mut core);
        run_ok(&format!("open {}", a.display()), &mut core);
        assert_eq!(core.window_count(), 2);
        assert_eq!(core.buffer.line(0), "Aone");

        run_ok("save_all", &mut core);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "Aone\n");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "Btwo\n");
        assert!(!core.window_dirty(1));
        assert!(!core.window_dirty(2));
    }

    #[test]
    fn split_commands_tile_panes_and_wincmd_moves_focus() {
        let dir = std::env::temp_dir().join("dao-ds-splits");
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        std::fs::write(&a, "alpha\n").unwrap();
        std::fs::write(&b, "beta\n").unwrap();

        let mut core = core_with("root");
        run_ok(&format!("open {}", a.display()), &mut core);
        let a_id = core.focused_window_id().unwrap();
        run_ok(&format!("vsplit {}", b.display()), &mut core);
        let b_id = core.focused_window_id().unwrap();
        assert_eq!(core.window_count(), 2);
        assert_eq!(core.panes().panes.len(), 3);
        assert_eq!(core.focused_window_id(), Some(b_id));

        run_ok("wincmd l", &mut core);
        assert_eq!(core.focused_window_id(), Some(a_id));
        run_ok("wincmd j", &mut core);
        assert_eq!(core.focused_window_id(), None);
        run_ok("wincmd k", &mut core);
        assert_ne!(core.focused_window_id(), None);
        run_ok("wincmd +", &mut core);
        run_ok("wincmd -", &mut core);
        run_ok("wincmd <", &mut core);
        run_ok("wincmd >", &mut core);
        run_ok("wincmd =", &mut core);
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

    #[test]
    fn select_and_copy_commands() {
        let mut core = core_with("abcdef");
        run_ok("select 1 1 1 4\ncopy", &mut core);
        assert_eq!(core.selected_text().as_deref(), Some("abc"));
        assert_eq!(core.clipboard.get().as_deref(), Some("abc"));
    }

    #[test]
    fn select_word_and_line_commands() {
        let mut core = core_with("foo bar\nbaz");
        run_ok("select_word 1 5", &mut core);
        assert_eq!(core.selected_text().as_deref(), Some("bar"));
        run_ok("select_line 1", &mut core);
        assert_eq!(core.selected_text().as_deref(), Some("foo bar\n"));
    }

    #[test]
    fn select_all_command() {
        let mut core = core_with("ab\ncd");
        run_ok("select_all", &mut core);
        assert_eq!(core.selected_text().as_deref(), Some("ab\ncd"));
    }

    #[test]
    fn cut_and_paste_commands() {
        let mut core = core_with("one\ntwo");
        run_ok("select 1 1 1 4\ncut", &mut core);
        assert_eq!(core.buffer.line(0), "");
        assert_eq!(core.clipboard.get().as_deref(), Some("one"));
        run_ok("paste", &mut core);
        assert_eq!(core.buffer.line(0), "one");
    }

    #[test]
    fn insert_replaces_selection() {
        let mut core = core_with("abcdef");
        run_ok("select 1 2 1 4\ninsert X", &mut core);
        assert_eq!(core.buffer.line(0), "aXdef");
        assert!(!core.has_selection());
    }

    #[test]
    fn paste_with_empty_clipboard_errors() {
        let mut core = core_with("");
        let err = run("paste", &mut core).unwrap_err();
        assert!(err.message.contains("clipboard"), "{err}");
    }

    #[test]
    fn undo_and_redo_commands() {
        let mut core = core_with("");
        run_ok("insert hello", &mut core);
        assert_eq!(core.buffer.line(0), "hello");

        run_ok("undo", &mut core);
        assert_eq!(core.buffer.line(0), "");

        run_ok("redo", &mut core);
        assert_eq!(core.buffer.line(0), "hello");
    }

    #[test]
    fn find_and_replace_commands() {
        let mut core = core_with("foo bar foo");
        run_ok("find foo", &mut core);
        assert_eq!(core.search.matches.len(), 2);
        assert_eq!(core.selected_text().as_deref(), Some("foo"));

        run_ok("replace foo baz", &mut core);
        assert_eq!(core.buffer.line(0), "baz bar baz");

        run_ok("undo", &mut core);
        assert_eq!(core.buffer.line(0), "foo bar foo");
    }

    #[test]
    fn auto_options_are_validated() {
        let mut core = core_with("");
        run_ok("set auto_close off", &mut core);
        assert!(!core.option_bool("auto_close", true));
        run_ok("set auto_indent off", &mut core);
        assert!(!core.option_bool("auto_indent", true));
        run_ok("set list on", &mut core);
        assert!(core.option_bool("list", false));

        let err = run("set auto_close maybe", &mut core).unwrap_err();
        assert!(err.message.contains("auto_close"), "{err}");
    }

    #[test]
    fn cursor_commands() {
        let mut core = core_with("a\nb");
        run_ok("cursor_add 2 1", &mut core);
        run_ok("cursor_add 1 1", &mut core);
        assert_eq!(core.cursor_count(), 2);

        run_ok("insert X", &mut core);
        assert_eq!(core.buffer.line(0), "Xa");
        assert_eq!(core.buffer.line(1), "Xb");

        run_ok("cursor_clear", &mut core);
        assert_eq!(core.cursor_count(), 1);
    }

    #[test]
    fn cursor_next_command() {
        let mut core = core_with("foo foo foo");
        run_ok("goto 1 1\ncursor_next", &mut core);
        assert_eq!(core.cursor_count(), 1);
        run_ok("cursor_next", &mut core);
        assert_eq!(core.cursor_count(), 2);
        run_ok("cursor_next", &mut core);
        assert_eq!(core.cursor_count(), 3);
    }

    #[test]
    fn duplicate_and_move_line_commands() {
        let mut core = core_with("one\ntwo");
        run_ok("goto 1 1\nduplicate_line", &mut core);
        assert_eq!(core.buffer.lines(), &["one", "one", "two"]);

        let mut core = core_with("one\ntwo\nthree");
        run_ok("goto 2 1\nmove_line_up", &mut core);
        assert_eq!(core.buffer.lines(), &["two", "one", "three"]);
        run_ok("move_line_down", &mut core);
        assert_eq!(core.buffer.lines(), &["one", "two", "three"]);
    }

    #[test]
    fn folding_commands() {
        let mut core = core_with("a\n\tb\n\tc\nd");
        run_ok("set folding on", &mut core);
        assert!(core.folding.enabled);
        assert_eq!(core.visible_count(), 4);

        run_ok("fold_toggle 1", &mut core);
        assert_eq!(core.visible_count(), 2);

        run_ok("set folding off", &mut core);
        assert_eq!(core.visible_count(), 4);
    }
}
