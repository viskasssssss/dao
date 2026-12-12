//! DScript lexer.
//!
//! DScript is deliberately tiny: a script is a sequence of statements separated
//! by newlines or `;`. Each token is a word, a quoted string, a `$variable`,
//! `=`, `+`, `;`, or a newline. `#` starts a comment running to end of line.
//!
//! The lexer is a single linear pass over the source, so it is effectively
//! free even for large config files.

use super::ScriptError;

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Word(String),
    Str(String),
    Var(String),
    Eq,
    Plus,
    Semi,
    Newline,
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: Tok,
    pub line: usize,
}

/// Tokenize a DScript source string.
pub fn lex(source: &str) -> Result<Vec<Token>, ScriptError> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut line = 1;

    while i < chars.len() {
        let c = chars[i];
        match c {
            '\n' => {
                tokens.push(Token {
                    kind: Tok::Newline,
                    line,
                });
                line += 1;
                i += 1;
            }
            '\r' => i += 1,
            ' ' | '\t' => i += 1,
            '#' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '=' => {
                tokens.push(Token {
                    kind: Tok::Eq,
                    line,
                });
                i += 1;
            }
            '+' => {
                tokens.push(Token {
                    kind: Tok::Plus,
                    line,
                });
                i += 1;
            }
            ';' => {
                tokens.push(Token {
                    kind: Tok::Semi,
                    line,
                });
                i += 1;
            }
            '"' | '\'' => {
                let quote = c;
                let start_line = line;
                i += 1;
                let mut s = String::new();
                let mut closed = false;
                while i < chars.len() {
                    let ch = chars[i];
                    if ch == quote {
                        i += 1;
                        closed = true;
                        break;
                    }
                    if ch == '\\' {
                        i += 1;
                        if i >= chars.len() {
                            break;
                        }
                        let esc = chars[i];
                        match esc {
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            'r' => s.push('\r'),
                            '\\' => s.push('\\'),
                            '"' => s.push('"'),
                            '\'' => s.push('\''),
                            '$' => s.push('$'),
                            other => {
                                s.push('\\');
                                s.push(other);
                            }
                        }
                        i += 1;
                    } else {
                        if ch == '\n' {
                            line += 1;
                        }
                        s.push(ch);
                        i += 1;
                    }
                }
                if !closed {
                    return Err(ScriptError::new(start_line, "unterminated string"));
                }
                tokens.push(Token {
                    kind: Tok::Str(s),
                    line: start_line,
                });
            }
            '$' => {
                i += 1;
                let start = i;
                while i < chars.len() && is_ident_char(chars[i]) {
                    i += 1;
                }
                if i == start {
                    return Err(ScriptError::new(line, "expected a variable name after '$'"));
                }
                let name: String = chars[start..i].iter().collect();
                tokens.push(Token {
                    kind: Tok::Var(name),
                    line,
                });
            }
            _ => {
                let start = i;
                while i < chars.len() && !is_word_delim(chars[i]) {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                tokens.push(Token {
                    kind: Tok::Word(word),
                    line,
                });
            }
        }
    }

    tokens.push(Token {
        kind: Tok::Eof,
        line,
    });
    Ok(tokens)
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_word_delim(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\n' | '\r' | '=' | '+' | ';' | '#' | '"' | '\'' | '$'
    )
}
