//! DScript parser.
//!
//! Grammar (informal):
//!
//! ```text
//! program  := (separator)* (statement (separator)+)*
//! statement:= 'let' WORD '=' expr
//!           | WORD expr*
//! expr     := term ('+' term)*
//! term     := WORD | STRING | '$' NAME
//! separator:= NEWLINE | ';'
//! ```
//!
//! Parsing builds a tiny AST that the interpreter walks once.

use super::lexer::{Tok, Token};
use super::ScriptError;

#[derive(Clone, Debug)]
pub enum Expr {
    Lit(String),
    Var(String),
    Concat(Box<Expr>, Box<Expr>),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Let {
        name: String,
        value: Expr,
        line: usize,
    },
    Command {
        name: String,
        args: Vec<Expr>,
        line: usize,
    },
}

/// Parse a token stream into statements.
pub fn parse(tokens: &[Token]) -> Result<Vec<Stmt>, ScriptError> {
    let mut p = Parser { tokens, pos: 0 };
    let mut stmts = Vec::new();

    p.skip_separators();
    while !p.at_eof() {
        stmts.push(p.statement()?);
        p.skip_separators();
    }
    Ok(stmts)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn kind(&self) -> &Tok {
        &self.tokens[self.pos].kind
    }

    fn line(&self) -> usize {
        self.tokens[self.pos].line
    }

    fn at_eof(&self) -> bool {
        matches!(self.kind(), Tok::Eof)
    }

    fn advance(&mut self) {
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
    }

    fn skip_separators(&mut self) {
        while matches!(self.kind(), Tok::Newline | Tok::Semi) {
            self.advance();
        }
    }

    fn statement(&mut self) -> Result<Stmt, ScriptError> {
        let line = self.line();
        let name = match self.kind() {
            Tok::Word(w) => w.clone(),
            other => {
                return Err(ScriptError::new(
                    line,
                    format!("expected a command, found {}", describe(other)),
                ))
            }
        };
        self.advance();

        if name == "let" {
            let var = match self.kind() {
                Tok::Word(w) => w.clone(),
                other => {
                    return Err(ScriptError::new(
                        line,
                        format!("expected a variable name, found {}", describe(other)),
                    ))
                }
            };
            self.advance();
            if !matches!(self.kind(), Tok::Eq) {
                return Err(ScriptError::new(
                    line,
                    "expected '=' after the variable name",
                ));
            }
            self.advance();
            let value = self.expr()?;
            self.expect_end(line)?;
            Ok(Stmt::Let {
                name: var,
                value,
                line,
            })
        } else {
            let mut args = Vec::new();
            loop {
                if matches!(self.kind(), Tok::Word(_) | Tok::Str(_) | Tok::Var(_)) {
                    args.push(self.expr()?);
                } else if args.is_empty() && matches!(self.kind(), Tok::Plus | Tok::Eq) {
                    // Leading `+`/`=` are literal arguments (e.g. `wincmd =`).
                    let literal = if matches!(self.kind(), Tok::Plus) {
                        "+"
                    } else {
                        "="
                    };
                    args.push(Expr::Lit(literal.to_string()));
                    self.advance();
                } else {
                    break;
                }
            }
            self.expect_end(line)?;
            Ok(Stmt::Command { name, args, line })
        }
    }

    fn expr(&mut self) -> Result<Expr, ScriptError> {
        let mut expr = self.term()?;
        while matches!(self.kind(), Tok::Plus) {
            self.advance();
            let right = self.term()?;
            expr = Expr::Concat(Box::new(expr), Box::new(right));
        }
        Ok(expr)
    }

    fn term(&mut self) -> Result<Expr, ScriptError> {
        let line = self.line();
        match self.kind() {
            Tok::Word(s) => {
                let s = s.clone();
                self.advance();
                Ok(Expr::Lit(s))
            }
            Tok::Str(s) => {
                let s = s.clone();
                self.advance();
                Ok(Expr::Lit(s))
            }
            Tok::Var(n) => {
                let n = n.clone();
                self.advance();
                Ok(Expr::Var(n))
            }
            other => Err(ScriptError::new(
                line,
                format!("expected a value, found {}", describe(other)),
            )),
        }
    }

    fn expect_end(&self, line: usize) -> Result<(), ScriptError> {
        match self.kind() {
            Tok::Newline | Tok::Semi | Tok::Eof => Ok(()),
            other => Err(ScriptError::new(
                line,
                format!("unexpected {} after the statement", describe(other)),
            )),
        }
    }
}

fn describe(tok: &Tok) -> String {
    match tok {
        Tok::Word(w) => format!("'{w}'"),
        Tok::Str(_) => "a string".to_string(),
        Tok::Var(n) => format!("'${n}'"),
        Tok::Eq => "'='".to_string(),
        Tok::Plus => "'+'".to_string(),
        Tok::Semi => "';'".to_string(),
        Tok::Newline => "end of line".to_string(),
        Tok::Eof => "end of input".to_string(),
    }
}
