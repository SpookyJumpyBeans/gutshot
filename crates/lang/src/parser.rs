//! Recursive-descent parser.
//!
//! Expressions use one function per precedence level, lowest first:
//!
//! ```text
//! or  →  and  →  not  →  comparison  →  + -  →  * / %  →  unary -  →  call / field
//! ```
//!
//! Gutshot has no semicolons, so two rules keep newlines unambiguous: a `(`
//! that starts a new line never continues a call, and two statements on the
//! same line must be separated by `;`.

use crate::ast::*;
use crate::diag::{Diagnostic, Span};
use crate::lexer::{lex, Tok, Token};

type PResult<T> = Result<T, Diagnostic>;

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
}

/// Parses a whole program. On failure, returns every error found: the parser
/// resynchronises at the next `fn` or `var` after an error, so one typo does
/// not hide the problems after it.
pub fn parse(src: &str) -> Result<Program, Vec<Diagnostic>> {
    let (toks, mut diags) = lex(src);
    let program = Parser::new(toks).parse_program(&mut diags);
    diags.sort_by_key(|d| d.span.start);
    match program {
        Some(p) if diags.is_empty() => Ok(p),
        _ => Err(diags),
    }
}

/// Parses a single expression (used by tests and tools).
pub fn parse_expression(src: &str) -> Result<Expr, Vec<Diagnostic>> {
    let (toks, diags) = lex(src);
    if !diags.is_empty() {
        return Err(diags);
    }
    let mut p = Parser::new(toks);
    let e = p.parse_expr().map_err(|d| vec![d])?;
    if !matches!(p.peek(), Tok::Eof) {
        return Err(vec![p.unexpected("end of input")]);
    }
    Ok(e)
}

/// Parses a single block such as `{ let x = 1  x + 1 }`.
pub fn parse_block_src(src: &str) -> Result<Block, Vec<Diagnostic>> {
    let (toks, diags) = lex(src);
    if !diags.is_empty() {
        return Err(diags);
    }
    Parser::new(toks).parse_block().map_err(|d| vec![d])
}

impl Parser {
    pub fn new(toks: Vec<Token>) -> Parser {
        Parser { toks, pos: 0 }
    }

    // -- Token helpers -----------------------------------------------------

    fn tok(&self) -> &Token {
        &self.toks[self.pos]
    }

    fn peek(&self) -> &Tok {
        &self.tok().tok
    }

    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)].tok
    }

    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if !matches!(t.tok, Tok::Eof) {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == t {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, t: Tok) -> PResult<Span> {
        if *self.peek() == t {
            Ok(self.bump().span)
        } else {
            Err(self.unexpected(&t.to_string()))
        }
    }

    pub(crate) fn unexpected(&self, expected: &str) -> Diagnostic {
        let t = self.tok();
        let d = Diagnostic::error(format!("expected {expected}, found {}", t.tok), t.span);
        if matches!(t.tok, Tok::Eof) {
            d.with_label("the file ends here")
        } else {
            d.with_label(format!("expected {expected}"))
        }
    }

    fn ident(&mut self, what: &str) -> PResult<Ident> {
        match self.peek().clone() {
            Tok::Ident(name) => {
                let span = self.bump().span;
                Ok(Ident { name, span })
            }
            _ => Err(self.unexpected(what)),
        }
    }

    pub(crate) fn type_name(&mut self) -> PResult<TypeName> {
        let id = self.ident("a type")?;
        Ok(TypeName {
            name: id.name,
            span: id.span,
        })
    }

    // -- Blocks and statements ---------------------------------------------

    pub fn parse_block(&mut self) -> PResult<Block> {
        let open = self.expect(Tok::LBrace)?;
        let mut stmts = Vec::new();
        loop {
            match self.peek() {
                Tok::RBrace => break,
                Tok::Eof => {
                    return Err(Diagnostic::error("unclosed block", open)
                        .with_label("this `{` is never closed"))
                }
                _ => {}
            }
            stmts.push(self.parse_stmt()?);
            let had_semi = self.eat(&Tok::Semi);
            let next = self.tok();
            if !had_semi && !next.newline_before && !matches!(next.tok, Tok::RBrace | Tok::Eof) {
                return Err(Diagnostic::error(
                    format!("expected a new line or `;` before {}", next.tok),
                    next.span,
                )
                .with_label("two statements on one line need a `;` between them"));
            }
        }
        let close = self.bump().span;

        // A trailing expression statement is the block's value.
        let tail = match stmts.last() {
            Some(Stmt {
                kind: StmtKind::Expr(_),
                ..
            }) => match stmts.pop().map(|s| s.kind) {
                Some(StmtKind::Expr(e)) => Some(Box::new(e)),
                _ => None,
            },
            _ => None,
        };
        Ok(Block {
            stmts,
            tail,
            span: open.to(close),
        })
    }

    fn parse_stmt(&mut self) -> PResult<Stmt> {
        let start = self.tok().span;
        let kind = match self.peek() {
            Tok::Let => {
                self.bump();
                let name = self.ident("a variable name")?;
                let ty = if self.eat(&Tok::Colon) {
                    Some(self.type_name()?)
                } else {
                    None
                };
                self.expect(Tok::Assign)?;
                let value = self.parse_expr()?;
                StmtKind::Let { name, ty, value }
            }
            Tok::Return => {
                self.bump();
                let next = self.tok();
                if next.newline_before || matches!(next.tok, Tok::RBrace | Tok::Semi | Tok::Eof) {
                    StmtKind::Return(None)
                } else {
                    StmtKind::Return(Some(self.parse_expr()?))
                }
            }
            Tok::For => {
                self.bump();
                let var = self.ident("a loop variable")?;
                self.expect(Tok::In)?;
                let start = self.parse_expr()?;
                self.expect(Tok::DotDot)?;
                let end = self.parse_expr()?;
                let body = self.parse_block()?;
                StmtKind::For {
                    var,
                    start,
                    end,
                    body,
                }
            }
            Tok::Ident(_) if *self.peek_at(1) == Tok::Assign => {
                let name = self.ident("a name")?;
                self.bump();
                let value = self.parse_expr()?;
                StmtKind::Assign { name, value }
            }
            _ => {
                let e = self.parse_expr()?;
                if *self.peek() == Tok::Assign {
                    return Err(Diagnostic::error("invalid assignment target", e.span)
                        .with_label("only a bot `var` can be assigned, by its plain name"));
                }
                StmtKind::Expr(e)
            }
        };
        let end = self.toks[self.pos.saturating_sub(1)].span;
        Ok(Stmt {
            kind,
            span: start.to(end),
        })
    }

    // -- Expressions --------------------------------------------------------

    pub fn parse_expr(&mut self) -> PResult<Expr> {
        self.parse_or()
    }

    fn binary(op: BinOp, l: Expr, r: Expr) -> Expr {
        let span = l.span.to(r.span);
        Expr {
            kind: ExprKind::Binary(op, Box::new(l), Box::new(r)),
            span,
        }
    }

    fn parse_or(&mut self) -> PResult<Expr> {
        let mut l = self.parse_and()?;
        while self.eat(&Tok::Or) {
            let r = self.parse_and()?;
            l = Self::binary(BinOp::Or, l, r);
        }
        Ok(l)
    }

    fn parse_and(&mut self) -> PResult<Expr> {
        let mut l = self.parse_not()?;
        while self.eat(&Tok::And) {
            let r = self.parse_not()?;
            l = Self::binary(BinOp::And, l, r);
        }
        Ok(l)
    }

    fn parse_not(&mut self) -> PResult<Expr> {
        if *self.peek() == Tok::Not {
            let start = self.bump().span;
            let e = self.parse_not()?;
            let span = start.to(e.span);
            return Ok(Expr {
                kind: ExprKind::Unary(UnaryOp::Not, Box::new(e)),
                span,
            });
        }
        self.parse_cmp()
    }

    fn cmp_op(&self) -> Option<BinOp> {
        Some(match self.peek() {
            Tok::EqEq => BinOp::Eq,
            Tok::NotEq => BinOp::Ne,
            Tok::Lt => BinOp::Lt,
            Tok::Le => BinOp::Le,
            Tok::Gt => BinOp::Gt,
            Tok::Ge => BinOp::Ge,
            _ => return None,
        })
    }

    fn parse_cmp(&mut self) -> PResult<Expr> {
        let l = self.parse_add()?;
        let Some(op) = self.cmp_op() else {
            return Ok(l);
        };
        self.bump();
        let r = self.parse_add()?;
        if self.cmp_op().is_some() {
            return Err(Diagnostic::error(
                "comparison operators cannot be chained",
                self.tok().span,
            )
            .with_label("second comparison")
            .with_note("write `a < b and b < c` instead of `a < b < c`"));
        }
        Ok(Self::binary(op, l, r))
    }

    fn parse_add(&mut self) -> PResult<Expr> {
        let mut l = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => return Ok(l),
            };
            self.bump();
            let r = self.parse_mul()?;
            l = Self::binary(op, l, r);
        }
    }

    fn parse_mul(&mut self) -> PResult<Expr> {
        let mut l = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Rem,
                _ => return Ok(l),
            };
            self.bump();
            let r = self.parse_unary()?;
            l = Self::binary(op, l, r);
        }
    }

    fn parse_unary(&mut self) -> PResult<Expr> {
        if *self.peek() == Tok::Minus {
            let start = self.bump().span;
            let e = self.parse_unary()?;
            let span = start.to(e.span);
            return Ok(Expr {
                kind: ExprKind::Unary(UnaryOp::Neg, Box::new(e)),
                span,
            });
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> PResult<Expr> {
        let mut e = self.parse_primary()?;
        loop {
            match self.peek() {
                Tok::Dot => {
                    self.bump();
                    let field = self.ident("a field name")?;
                    let span = e.span.to(field.span);
                    e = Expr {
                        kind: ExprKind::Field(Box::new(e), field),
                        span,
                    };
                }
                Tok::LParen if !self.tok().newline_before => {
                    self.bump();
                    let mut args = Vec::new();
                    while *self.peek() != Tok::RParen {
                        args.push(self.parse_expr()?);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    let close = self.expect(Tok::RParen)?;
                    let span = e.span.to(close);
                    e = Expr {
                        kind: ExprKind::Call(Box::new(e), args),
                        span,
                    };
                }
                _ => return Ok(e),
            }
        }
    }

    fn parse_primary(&mut self) -> PResult<Expr> {
        let t = self.tok().clone();
        let kind = match t.tok {
            Tok::Int(n) => ExprKind::Int(n),
            Tok::Float(x) => ExprKind::Float(x),
            Tok::BigBlinds(x) => ExprKind::BigBlinds(x),
            Tok::True => ExprKind::Bool(true),
            Tok::False => ExprKind::Bool(false),
            Tok::Ident(name) => ExprKind::Name(name),
            Tok::LParen => {
                self.bump();
                let mut e = self.parse_expr()?;
                let close = self.expect(Tok::RParen)?;
                e.span = t.span.to(close);
                return Ok(e);
            }
            Tok::If => return self.parse_if(),
            Tok::Match => return self.parse_match(),
            Tok::LBrace => {
                let b = self.parse_block()?;
                let span = b.span;
                return Ok(Expr {
                    kind: ExprKind::Block(b),
                    span,
                });
            }
            _ => return Err(self.unexpected("an expression")),
        };
        self.bump();
        Ok(Expr { kind, span: t.span })
    }

    /// A condition, with a hint for the classic `=` vs `==` slip.
    fn parse_cond(&mut self) -> PResult<Expr> {
        let e = self.parse_expr()?;
        if *self.peek() == Tok::Assign {
            return Err(Diagnostic::error(
                "expected `{` after the condition, found `=`",
                self.tok().span,
            )
            .with_label("use `==` to compare"));
        }
        Ok(e)
    }

    fn parse_if(&mut self) -> PResult<Expr> {
        let start = self.bump().span;
        let mut branches = Vec::new();
        let cond = self.parse_cond()?;
        let block = self.parse_block()?;
        branches.push((cond, block));
        let mut els = None;
        loop {
            if self.eat(&Tok::Elif) {
                let cond = self.parse_cond()?;
                let block = self.parse_block()?;
                branches.push((cond, block));
            } else if *self.peek() == Tok::Else {
                let else_span = self.bump().span;
                if *self.peek() == Tok::If {
                    return Err(Diagnostic::error(
                        "`else if` is written `elif` in Gutshot",
                        else_span.to(self.tok().span),
                    )
                    .with_label("use `elif`"));
                }
                els = Some(self.parse_block()?);
                break;
            } else {
                break;
            }
        }
        let end = els
            .as_ref()
            .map(|b| b.span)
            .unwrap_or_else(|| branches.last().map(|(_, b)| b.span).unwrap_or(start));
        Ok(Expr {
            kind: ExprKind::If(branches, els),
            span: start.to(end),
        })
    }

    fn parse_match(&mut self) -> PResult<Expr> {
        let start = self.bump().span;
        let scrutinee = self.parse_expr()?;
        let open = self.expect(Tok::LBrace)?;
        let mut arms = Vec::new();
        loop {
            match self.peek() {
                Tok::RBrace => break,
                Tok::Eof => {
                    return Err(Diagnostic::error("unclosed `match`", open)
                        .with_label("this `{` is never closed"))
                }
                _ => {}
            }
            let pat = self.parse_pattern()?;
            let pat_span = pattern_span(&pat);
            self.expect(Tok::FatArrow)?;
            let body = self.parse_expr()?;
            let span = pat_span.to(body.span);
            arms.push(Arm { pat, body, span });
            self.eat(&Tok::Comma);
        }
        let close = self.bump().span;
        Ok(Expr {
            kind: ExprKind::Match(Box::new(scrutinee), arms),
            span: start.to(close),
        })
    }

    fn parse_pattern(&mut self) -> PResult<Pattern> {
        let t = self.tok().clone();
        match t.tok {
            Tok::Underscore => {
                self.bump();
                Ok(Pattern::Wildcard(t.span))
            }
            Tok::True | Tok::False => {
                self.bump();
                Ok(Pattern::Bool(t.tok == Tok::True, t.span))
            }
            Tok::Ident(_) => {
                let name = self.ident("a pattern")?;
                if *self.peek() != Tok::LParen || self.tok().newline_before {
                    return Ok(Pattern::Name(name));
                }
                self.bump();
                let binding = if self.eat(&Tok::Underscore) {
                    None
                } else {
                    Some(self.ident("a name to bind")?)
                };
                self.expect(Tok::RParen)?;
                Ok(Pattern::Variant(name, binding))
            }
            Tok::Int(_) | Tok::Float(_) => Err(Diagnostic::error(
                "number patterns are not supported",
                t.span,
            )
            .with_label("match on a name such as `Preflop` or `A`, or use `if`")),
            _ => Err(self.unexpected("a pattern")),
        }
    }
}

impl Parser {
    // -- Items ----------------------------------------------------------------

    fn parse_program(&mut self, diags: &mut Vec<Diagnostic>) -> Option<Program> {
        let start = self.tok().span;
        if *self.peek() != Tok::Bot {
            diags.push(
                self.unexpected("`bot`")
                    .with_note("a program is a single `bot Name { ... }` block"),
            );
            return None;
        }
        self.bump();
        let name = match self.ident("a bot name") {
            Ok(n) => n,
            Err(d) => {
                diags.push(d);
                return None;
            }
        };
        if let Err(d) = self.expect(Tok::LBrace) {
            diags.push(d);
            return None;
        }

        let mut vars = Vec::new();
        let mut fns = Vec::new();
        let mut recovered = false;
        let end = loop {
            let item = match self.peek() {
                Tok::RBrace => break self.bump().span,
                Tok::Eof => {
                    // After recovery the closing `}` may have been skipped, so
                    // only report an unclosed bot when parsing was clean.
                    if !recovered {
                        diags.push(
                            Diagnostic::error("unclosed bot", name.span)
                                .with_label("this bot's `{` is never closed"),
                        );
                    }
                    break self.tok().span;
                }
                Tok::Var => self.parse_var().map(|v| vars.push(v)),
                Tok::Fn => self.parse_fn().map(|f| fns.push(f)),
                _ => Err(self
                    .unexpected("`fn` or `var`")
                    .with_note("a bot contains only `var` declarations and `fn` definitions")),
            };
            if let Err(d) = item {
                diags.push(d);
                self.recover();
                recovered = true;
            }
        };

        if *self.peek() != Tok::Eof {
            diags.push(
                Diagnostic::error(
                    format!("unexpected {} after the bot", self.peek()),
                    self.tok().span,
                )
                .with_note("a file contains exactly one bot"),
            );
        }
        Some(Program {
            bot: Bot {
                name,
                vars,
                fns,
                span: start.to(end),
            },
        })
    }

    /// Skips ahead to the next item keyword. `fn` and `var` only ever start
    /// items, so they are safe places to resume.
    fn recover(&mut self) {
        self.bump();
        while !matches!(self.peek(), Tok::Fn | Tok::Var | Tok::Eof) {
            self.bump();
        }
    }

    fn parse_var(&mut self) -> PResult<VarDecl> {
        let start = self.bump().span;
        let name = self.ident("a variable name")?;
        if *self.peek() != Tok::Colon {
            return Err(self.unexpected("`:`").with_note(format!(
                "bot vars need a type, e.g. `var {}: Int = 0`",
                name.name
            )));
        }
        self.bump();
        let ty = self.type_name()?;
        self.expect(Tok::Assign)?;
        let init = self.parse_expr()?;
        let span = start.to(init.span);
        Ok(VarDecl {
            name,
            ty,
            init,
            span,
        })
    }

    fn parse_fn(&mut self) -> PResult<FnDecl> {
        let start = self.bump().span;
        let name = self.ident("a function name")?;
        self.expect(Tok::LParen)?;
        let mut params = Vec::new();
        while *self.peek() != Tok::RParen {
            let pname = self.ident("a parameter name")?;
            if *self.peek() != Tok::Colon {
                return Err(self.unexpected("`:`").with_note(format!(
                    "parameters need a type, e.g. `{}: State`",
                    pname.name
                )));
            }
            self.bump();
            let ty = self.type_name()?;
            params.push(Param { name: pname, ty });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::RParen)?;
        let ret = if self.eat(&Tok::Arrow) {
            Some(self.type_name()?)
        } else {
            None
        };
        let body = self.parse_block()?;
        let span = start.to(body.span);
        Ok(FnDecl {
            name,
            params,
            ret,
            body,
            span,
        })
    }
}

fn pattern_span(p: &Pattern) -> Span {
    match p {
        Pattern::Wildcard(s) | Pattern::Bool(_, s) => *s,
        Pattern::Name(n) => n.span,
        Pattern::Variant(n, b) => b.as_ref().map_or(n.span, |b| n.span.to(b.span)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expr(src: &str) -> String {
        match parse_expression(src) {
            Ok(e) => e.to_string(),
            Err(d) => panic!("{src}: {}", d[0].message),
        }
    }

    fn expr_err(src: &str) -> Diagnostic {
        parse_expression(src).expect_err(src).remove(0)
    }

    fn block(src: &str) -> String {
        parse_block_src(src).map(|b| b.to_string()).unwrap()
    }

    #[test]
    fn precedence() {
        assert_eq!(expr("1 + 2 * 3"), "(+ 1 (* 2 3))");
        assert_eq!(expr("(1 + 2) * 3"), "(* (+ 1 2) 3)");
        assert_eq!(expr("1 - 2 - 3"), "(- (- 1 2) 3)");
        assert_eq!(expr("-x * 2"), "(* (- x) 2)");
        assert_eq!(
            expr("a or b and not c == d"),
            "(or a (and b (not (== c d))))"
        );
        assert_eq!(expr("eq > odds + 0.1"), "(> eq (+ odds 0.1))");
    }

    #[test]
    fn literals() {
        assert_eq!(expr("3bb + 2.5bb"), "(+ 3bb 2.5bb)");
        assert_eq!(expr("true and false"), "(and true false)");
    }

    #[test]
    fn calls_and_fields() {
        assert_eq!(expr("s.hand.high >= Q"), "(>= (. (. s hand) high) Q)");
        assert_eq!(expr("Raise(s.pot / 2)"), "(call Raise (/ (. s pot) 2))");
        assert_eq!(
            expr("equity(s.hand, s.board)"),
            "(call equity (. s hand) (. s board))"
        );
        assert_eq!(expr("random()"), "(call random)");
        assert_eq!(
            expr("s.board.get(0).rank"),
            "(. (call (. (. s board) get) 0) rank)"
        );
    }

    #[test]
    fn if_and_match() {
        assert_eq!(
            expr("if a { 1 } elif b { 2 } else { 3 }"),
            "(if a {1} b {2} else {3})"
        );
        assert_eq!(
            expr("match s.street { Preflop => Fold, Raise(x) => x, Raise(_) => Call\n _ => Call }"),
            "(match (. s street) (Preflop Fold) (Raise(x) x) (Raise(_) Call) (_ Call))"
        );
        // `elif` may start a new line.
        assert_eq!(
            expr("if a { 1 }\nelif b { 2 }\nelse { 3 }"),
            "(if a {1} b {2} else {3})"
        );
    }

    #[test]
    fn blocks_and_statements() {
        assert_eq!(block("{ let x = 1\n x + 1 }"), "{(let x 1) (+ x 1)}");
        assert_eq!(block("{ let x: Int = 1; x }"), "{(let x: Int 1) x}");
        assert_eq!(block("{ n = n + 1 }"), "{(= n (+ n 1))}");
        assert_eq!(
            block("{ for i in 0..5 { f(i) } }"),
            "{(for i 0 5 {(call f i)})}"
        );
        assert_eq!(block("{ return Fold }"), "{(return Fold)}");
        assert_eq!(block("{}"), "{}");
    }

    #[test]
    fn paren_on_new_line_starts_a_new_statement() {
        assert_eq!(block("{ f\n(x) }"), "{f; x}");
        assert_eq!(block("{ f(x) }"), "{(call f x)}");
    }

    #[test]
    fn helpful_errors() {
        let d = expr_err("a < b < c");
        assert!(d.message.contains("cannot be chained"));
        assert!(d.notes[0].contains("a < b and b < c"));

        let d = expr_err("if x = 1 { 2 }");
        assert_eq!(d.label, "use `==` to compare");

        let d = expr_err("if a { 1 } else if b { 2 }");
        assert_eq!(d.label, "use `elif`");

        let d = expr_err("1 +");
        assert_eq!(d.message, "expected an expression, found end of file");

        let d = parse_block_src("{ let x = 1 let y = 2 }")
            .unwrap_err()
            .remove(0);
        assert!(d.message.contains("new line or `;`"));

        let d = parse_block_src("{ s.pot = 3 }").unwrap_err().remove(0);
        assert_eq!(d.message, "invalid assignment target");

        let d = expr_err("match x { 1 => a }");
        assert_eq!(d.message, "number patterns are not supported");
    }

    #[test]
    fn spans_cover_whole_expression() {
        let src = "  foo(1, 2) + bar";
        let e = parse_expression(src).unwrap();
        assert_eq!(
            &src[e.span.start as usize..e.span.end as usize],
            "foo(1, 2) + bar"
        );
    }
}

#[cfg(test)]
mod program_tests {
    use super::*;

    const TIGHT_AGGRO: &str = r#"
bot TightAggro {
  var opp_raises: Int = 0
  var hands: Int = 0

  fn act(s: State) -> Action {
    let eq = equity(s.hand, s.board)
    match s.street {
      Preflop => if s.hand.is_pair or s.hand.high >= Q { Raise(3bb) } else { Fold }
      _ => {
        if eq > pot_odds(s) + 0.1 { Raise(s.pot / 2) }
        elif eq > pot_odds(s) { Call }
        else { Fold }
      }
    }
  }

  fn on_hand_end(r: Result) {
    hands = hands + 1
    opp_raises = opp_raises + r.opp_raises
  }
}
"#;

    #[test]
    fn parses_the_spec_example() {
        let p = parse(TIGHT_AGGRO).unwrap();
        assert_eq!(p.bot.name.name, "TightAggro");
        assert_eq!(p.bot.vars.len(), 2);
        let names: Vec<_> = p.bot.fns.iter().map(|f| f.name.name.as_str()).collect();
        assert_eq!(names, ["act", "on_hand_end"]);
        assert_eq!(p.bot.fns[0].ret.as_ref().unwrap().name, "Action");
        assert!(p.bot.fns[1].ret.is_none());
        assert_eq!(p.bot.fns[1].body.stmts.len(), 2);
    }

    #[test]
    fn reports_errors_in_several_functions_at_once() {
        let src = "bot B {\n  fn a() -> Int { 1 + }\n  fn b() -> Int { let = 2 }\n  fn c() -> Int { 3 }\n}";
        let errs = parse(src).unwrap_err();
        assert_eq!(errs.len(), 2, "{errs:#?}");
        assert!(errs[0].message.starts_with("expected an expression"));
        assert!(errs[1].message.starts_with("expected a variable name"));
    }

    #[test]
    fn item_level_errors() {
        let first = |src: &str| parse(src).unwrap_err().remove(0);

        let d = first("fn act() {}");
        assert_eq!(d.message, "expected `bot`, found `fn`");

        let d = first("bot B {\n  let x = 1\n}");
        assert_eq!(d.message, "expected `fn` or `var`, found `let`");

        let d = first("bot B {\n  var n = 0\n}");
        assert!(d.notes[0].contains("var n: Int = 0"));

        let d = first("bot B {\n  fn act(s) {}\n}");
        assert!(d.notes[0].contains("s: State"));

        let d = first("bot B {\n  fn act() {}\n");
        assert_eq!(d.message, "unclosed bot");

        let d = first("bot A {}\nbot B {}");
        assert_eq!(d.message, "unexpected `bot` after the bot");
    }
}
