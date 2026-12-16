//! Turns source text into tokens.
//!
//! The lexer never stops at the first problem: it reports every bad
//! character or literal it finds and keeps going, so a user sees all lexical
//! errors at once. Common habits from other languages (`&&`, `||`, `!`) get
//! a targeted hint instead of a generic "unexpected character".

use crate::diag::{Diagnostic, Span};
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(i64),
    Float(f64),
    /// A big-blind literal such as `3bb` or `2.5bb`.
    BigBlinds(f64),

    // Keywords.
    Bot,
    Fn,
    Let,
    Var,
    If,
    Elif,
    Else,
    Match,
    For,
    In,
    And,
    Or,
    Not,
    True,
    False,
    Return,

    // Punctuation.
    LBrace,
    RBrace,
    LParen,
    RParen,
    Comma,
    Colon,
    Semi,
    Arrow,
    FatArrow,
    Assign,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Dot,
    DotDot,
    Underscore,

    Eof,
}

impl fmt::Display for Tok {
    /// How a token is named in error messages.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Tok::Ident(name) => return write!(f, "`{name}`"),
            Tok::Int(n) => return write!(f, "`{n}`"),
            Tok::Float(x) => return write!(f, "`{x}`"),
            Tok::BigBlinds(x) => return write!(f, "`{x}bb`"),
            Tok::Eof => "end of file",
            Tok::Bot => "`bot`",
            Tok::Fn => "`fn`",
            Tok::Let => "`let`",
            Tok::Var => "`var`",
            Tok::If => "`if`",
            Tok::Elif => "`elif`",
            Tok::Else => "`else`",
            Tok::Match => "`match`",
            Tok::For => "`for`",
            Tok::In => "`in`",
            Tok::And => "`and`",
            Tok::Or => "`or`",
            Tok::Not => "`not`",
            Tok::True => "`true`",
            Tok::False => "`false`",
            Tok::Return => "`return`",
            Tok::LBrace => "`{`",
            Tok::RBrace => "`}`",
            Tok::LParen => "`(`",
            Tok::RParen => "`)`",
            Tok::Comma => "`,`",
            Tok::Colon => "`:`",
            Tok::Semi => "`;`",
            Tok::Arrow => "`->`",
            Tok::FatArrow => "`=>`",
            Tok::Assign => "`=`",
            Tok::EqEq => "`==`",
            Tok::NotEq => "`!=`",
            Tok::Lt => "`<`",
            Tok::Le => "`<=`",
            Tok::Gt => "`>`",
            Tok::Ge => "`>=`",
            Tok::Plus => "`+`",
            Tok::Minus => "`-`",
            Tok::Star => "`*`",
            Tok::Slash => "`/`",
            Tok::Percent => "`%`",
            Tok::Dot => "`.`",
            Tok::DotDot => "`..`",
            Tok::Underscore => "`_`",
        };
        f.write_str(s)
    }
}

fn keyword(word: &str) -> Option<Tok> {
    Some(match word {
        "bot" => Tok::Bot,
        "fn" => Tok::Fn,
        "let" => Tok::Let,
        "var" => Tok::Var,
        "if" => Tok::If,
        "elif" => Tok::Elif,
        "else" => Tok::Else,
        "match" => Tok::Match,
        "for" => Tok::For,
        "in" => Tok::In,
        "and" => Tok::And,
        "or" => Tok::Or,
        "not" => Tok::Not,
        "true" => Tok::True,
        "false" => Tok::False,
        "return" => Tok::Return,
        "_" => Tok::Underscore,
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
    /// True if a line break separates this token from the previous one. The
    /// parser uses it so that `(` on a new line never continues a call.
    pub newline_before: bool,
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn is_ident_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Lexes the whole source. The token list always ends with [`Tok::Eof`].
pub fn lex(src: &str) -> (Vec<Token>, Vec<Diagnostic>) {
    let bytes = src.as_bytes();
    let mut toks = Vec::new();
    let mut diags = Vec::new();
    let mut i = 0;
    let mut newline_before = false;

    while i < bytes.len() {
        let c = bytes[i];
        let start = i;

        // Whitespace and comments.
        if c == b'\n' {
            newline_before = true;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        let tok = if c.is_ascii_digit() {
            match lex_number(src, &mut i) {
                Ok(t) => t,
                Err(d) => {
                    diags.push(d);
                    continue;
                }
            }
        } else if is_ident_start(c) {
            while i < bytes.len() && is_ident_char(bytes[i]) {
                i += 1;
            }
            let word = &src[start..i];
            keyword(word).unwrap_or_else(|| Tok::Ident(word.to_string()))
        } else {
            let two = bytes.get(i + 1).copied();
            let (tok, len) = match (c, two) {
                (b'-', Some(b'>')) => (Some(Tok::Arrow), 2),
                (b'=', Some(b'>')) => (Some(Tok::FatArrow), 2),
                (b'=', Some(b'=')) => (Some(Tok::EqEq), 2),
                (b'!', Some(b'=')) => (Some(Tok::NotEq), 2),
                (b'<', Some(b'=')) => (Some(Tok::Le), 2),
                (b'>', Some(b'=')) => (Some(Tok::Ge), 2),
                (b'.', Some(b'.')) => (Some(Tok::DotDot), 2),
                (b'&', Some(b'&')) | (b'|', Some(b'|')) => (None, 2),
                (b'{', _) => (Some(Tok::LBrace), 1),
                (b'}', _) => (Some(Tok::RBrace), 1),
                (b'(', _) => (Some(Tok::LParen), 1),
                (b')', _) => (Some(Tok::RParen), 1),
                (b',', _) => (Some(Tok::Comma), 1),
                (b':', _) => (Some(Tok::Colon), 1),
                (b';', _) => (Some(Tok::Semi), 1),
                (b'=', _) => (Some(Tok::Assign), 1),
                (b'<', _) => (Some(Tok::Lt), 1),
                (b'>', _) => (Some(Tok::Gt), 1),
                (b'+', _) => (Some(Tok::Plus), 1),
                (b'-', _) => (Some(Tok::Minus), 1),
                (b'*', _) => (Some(Tok::Star), 1),
                (b'/', _) => (Some(Tok::Slash), 1),
                (b'%', _) => (Some(Tok::Percent), 1),
                (b'.', _) => (Some(Tok::Dot), 1),
                _ => (None, 1),
            };
            match tok {
                Some(t) => {
                    i += len;
                    t
                }
                None => {
                    // Skip a whole UTF-8 character, not just one byte.
                    let ch = src[i..].chars().next().unwrap_or('?');
                    let len = if len == 2 { 2 } else { ch.len_utf8() };
                    i += len;
                    let text = &src[start..i];
                    diags.push(bad_char(text, Span::new(start, i)));
                    // Stand in the intended keyword so the parser does not
                    // report a second, confusing error for the same mistake.
                    match text {
                        "&&" => Tok::And,
                        "||" => Tok::Or,
                        "!" => Tok::Not,
                        _ => continue,
                    }
                }
            }
        };

        toks.push(Token {
            tok,
            span: Span::new(start, i),
            newline_before,
        });
        newline_before = false;
    }

    toks.push(Token {
        tok: Tok::Eof,
        span: Span::new(src.len(), src.len()),
        newline_before,
    });
    (toks, diags)
}

fn bad_char(text: &str, span: Span) -> Diagnostic {
    let d = Diagnostic::error(format!("unexpected `{text}`"), span);
    match text {
        "&&" => d.with_label("use `and`"),
        "||" => d.with_label("use `or`"),
        "!" => d.with_label("use `not`"),
        _ => d.with_label("not part of the language"),
    }
}

/// Lexes an integer, float or big-blind literal starting at `*i`.
fn lex_number(src: &str, i: &mut usize) -> Result<Tok, Diagnostic> {
    let bytes = src.as_bytes();
    let start = *i;
    while *i < bytes.len() && bytes[*i].is_ascii_digit() {
        *i += 1;
    }
    // A dot followed by a digit makes a float; `0..5` stays an integer.
    let mut is_float = false;
    if bytes.get(*i) == Some(&b'.') && bytes.get(*i + 1).is_some_and(u8::is_ascii_digit) {
        is_float = true;
        *i += 1;
        while *i < bytes.len() && bytes[*i].is_ascii_digit() {
            *i += 1;
        }
    }
    let digits = &src[start..*i];

    // Optional suffix: only `bb` is allowed.
    let suffix_start = *i;
    while *i < bytes.len() && is_ident_char(bytes[*i]) {
        *i += 1;
    }
    let suffix = &src[suffix_start..*i];
    let span = Span::new(start, *i);

    match suffix {
        "bb" => Ok(Tok::BigBlinds(digits.parse().unwrap_or(0.0))),
        "" if is_float => Ok(Tok::Float(digits.parse().unwrap_or(0.0))),
        "" => digits.parse().map(Tok::Int).map_err(|_| {
            Diagnostic::error("integer literal is too large", span)
                .with_label("does not fit in 64 bits")
        }),
        _ => Err(
            Diagnostic::error(format!("invalid suffix `{suffix}` on number"), span)
                .with_label("the only number suffix is `bb` (big blinds)"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> Vec<Tok> {
        let (t, d) = lex(src);
        assert!(d.is_empty(), "unexpected errors: {d:?}");
        t.into_iter().map(|t| t.tok).collect()
    }

    #[test]
    fn keywords_idents_and_punctuation() {
        use Tok::*;
        assert_eq!(
            toks("fn act(s: State) -> Action { _ }"),
            vec![
                Fn,
                Ident("act".into()),
                LParen,
                Ident("s".into()),
                Colon,
                Ident("State".into()),
                RParen,
                Arrow,
                Ident("Action".into()),
                LBrace,
                Underscore,
                RBrace,
                Eof
            ]
        );
    }

    #[test]
    fn numbers() {
        use Tok::*;
        assert_eq!(
            toks("42 0.25 3bb 2.5bb 0..5"),
            vec![
                Int(42),
                Float(0.25),
                BigBlinds(3.0),
                BigBlinds(2.5),
                Int(0),
                DotDot,
                Int(5),
                Eof
            ]
        );
    }

    #[test]
    fn two_char_operators() {
        use Tok::*;
        assert_eq!(
            toks("== != <= >= => -> < > ="),
            vec![EqEq, NotEq, Le, Ge, FatArrow, Arrow, Lt, Gt, Assign, Eof]
        );
    }

    #[test]
    fn comments_and_newlines() {
        let (t, _) = lex("a // comment\nb c");
        assert_eq!(t.len(), 4);
        assert!(!t[0].newline_before);
        assert!(t[1].newline_before);
        assert!(!t[2].newline_before);
    }

    #[test]
    fn spans_are_byte_ranges() {
        let (t, _) = lex("let  pot");
        assert_eq!(t[1].span, Span::new(5, 8));
    }

    #[test]
    fn errors_are_collected_and_lexing_continues() {
        let (t, d) = lex("a && b ! c 3x $ 99999999999999999999");
        let labels: Vec<_> = d.iter().map(|d| d.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "use `and`",
                "use `not`",
                "the only number suffix is `bb` (big blinds)",
                "not part of the language",
                "does not fit in 64 bits"
            ]
        );
        // `&&` and `!` are replaced by `and` and `not` to avoid cascading
        // parser errors; the identifiers around the errors survive.
        let kinds: Vec<_> = t.into_iter().map(|t| t.tok).collect();
        assert_eq!(
            kinds,
            vec![
                Tok::Ident("a".into()),
                Tok::And,
                Tok::Ident("b".into()),
                Tok::Not,
                Tok::Ident("c".into()),
                Tok::Eof
            ]
        );
    }
}
