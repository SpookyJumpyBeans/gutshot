//! The abstract syntax tree.
//!
//! Every node carries a [`Span`] so later passes (type checking, code
//! generation) can point errors at the exact source text.
//!
//! The `Display` impls print a compact S-expression form, e.g.
//! `(+ 1 (* 2 3))`. Parser tests compare against it, which keeps them short
//! and makes precedence mistakes obvious.

use crate::diag::Span;
use std::fmt::{self, Display, Formatter, Write};

#[derive(Clone, Debug, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub bot: Bot,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bot {
    pub name: Ident,
    pub vars: Vec<VarDecl>,
    pub fns: Vec<FnDecl>,
    pub span: Span,
}

/// `var name: Type = init` — state that persists across hands.
#[derive(Clone, Debug, PartialEq)]
pub struct VarDecl {
    pub name: Ident,
    pub ty: TypeName,
    pub init: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FnDecl {
    pub name: Ident,
    pub params: Vec<Param>,
    pub ret: Option<TypeName>,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: Ident,
    pub ty: TypeName,
}

/// A type as written in source. Resolved by the type checker.
#[derive(Clone, Debug, PartialEq)]
pub struct TypeName {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    /// The final expression, which gives the block its value.
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    Let {
        name: Ident,
        ty: Option<TypeName>,
        value: Expr,
    },
    Assign {
        name: Ident,
        value: Expr,
    },
    Return(Option<Expr>),
    For {
        var: Ident,
        start: Expr,
        end: Expr,
        body: Block,
    },
    Expr(Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Or => "or",
            BinOp::And => "and",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    BigBlinds(f64),
    Bool(bool),
    /// A name: a local, a bot var, or a constant such as `Fold` or `Q`.
    Name(String),
    Unary(UnaryOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Field(Box<Expr>, Ident),
    Call(Box<Expr>, Vec<Expr>),
    /// `if c { } elif c { } else { }`: one entry per `if`/`elif` branch.
    If(Vec<(Expr, Block)>, Option<Block>),
    Match(Box<Expr>, Vec<Arm>),
    Block(Block),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arm {
    pub pat: Pattern,
    pub body: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pattern {
    Wildcard(Span),
    Bool(bool, Span),
    /// A constant such as `Preflop`, `Fold` or `A`.
    Name(Ident),
    /// A variant with a payload, e.g. `Raise(amount)` or `Raise(_)`.
    Variant(Ident, Option<Ident>),
}

impl Pattern {
    pub fn span(&self) -> Span {
        match self {
            Pattern::Wildcard(s) | Pattern::Bool(_, s) => *s,
            Pattern::Name(n) => n.span,
            Pattern::Variant(n, b) => b.as_ref().map_or(n.span, |b| n.span.to(b.span)),
        }
    }
}

// ---------------------------------------------------------------------------
// S-expression printing.

impl Display for Expr {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ExprKind::Int(n) => write!(f, "{n}"),
            ExprKind::Float(x) => write!(f, "{x:?}"),
            ExprKind::BigBlinds(x) => write!(f, "{x}bb"),
            ExprKind::Bool(b) => write!(f, "{b}"),
            ExprKind::Name(n) => f.write_str(n),
            ExprKind::Unary(UnaryOp::Neg, e) => write!(f, "(- {e})"),
            ExprKind::Unary(UnaryOp::Not, e) => write!(f, "(not {e})"),
            ExprKind::Binary(op, l, r) => write!(f, "({} {l} {r})", op.symbol()),
            ExprKind::Field(e, name) => write!(f, "(. {e} {})", name.name),
            ExprKind::Call(callee, args) => {
                write!(f, "(call {callee}")?;
                for a in args {
                    write!(f, " {a}")?;
                }
                f.write_char(')')
            }
            ExprKind::If(branches, els) => {
                f.write_str("(if")?;
                for (cond, block) in branches {
                    write!(f, " {cond} {block}")?;
                }
                if let Some(b) = els {
                    write!(f, " else {b}")?;
                }
                f.write_char(')')
            }
            ExprKind::Match(scrutinee, arms) => {
                write!(f, "(match {scrutinee}")?;
                for arm in arms {
                    write!(f, " ({} {})", arm.pat, arm.body)?;
                }
                f.write_char(')')
            }
            ExprKind::Block(b) => write!(f, "{b}"),
        }
    }
}

impl Display for Pattern {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Pattern::Wildcard(_) => f.write_char('_'),
            Pattern::Bool(b, _) => write!(f, "{b}"),
            Pattern::Name(n) => f.write_str(&n.name),
            Pattern::Variant(n, Some(b)) => write!(f, "{}({})", n.name, b.name),
            Pattern::Variant(n, None) => write!(f, "{}(_)", n.name),
        }
    }
}

impl Display for Block {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_char('{')?;
        let mut first = true;
        for s in &self.stmts {
            if !first {
                f.write_char(' ')?;
            }
            first = false;
            write!(f, "{s}")?;
        }
        if let Some(t) = &self.tail {
            if !first {
                f.write_char(' ')?;
            }
            write!(f, "{t}")?;
        }
        f.write_char('}')
    }
}

impl Display for Stmt {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match &self.kind {
            StmtKind::Let {
                name,
                ty: Some(t),
                value,
            } => write!(f, "(let {}: {} {value})", name.name, t.name),
            StmtKind::Let {
                name,
                ty: None,
                value,
            } => write!(f, "(let {} {value})", name.name),
            StmtKind::Assign { name, value } => write!(f, "(= {} {value})", name.name),
            StmtKind::Return(Some(e)) => write!(f, "(return {e})"),
            StmtKind::Return(None) => f.write_str("(return)"),
            StmtKind::For {
                var,
                start,
                end,
                body,
            } => write!(f, "(for {} {start} {end} {body})", var.name),
            StmtKind::Expr(e) => write!(f, "{e};"),
        }
    }
}

impl Display for Program {
    /// One line per item, for `gutshot ast`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        writeln!(f, "(bot {}", self.bot.name.name)?;
        for v in &self.bot.vars {
            writeln!(f, "  (var {}: {} {})", v.name.name, v.ty.name, v.init)?;
        }
        for func in &self.bot.fns {
            write!(f, "  (fn {} (", func.name.name)?;
            for (i, p) in func.params.iter().enumerate() {
                if i > 0 {
                    f.write_char(' ')?;
                }
                write!(f, "{}: {}", p.name.name, p.ty.name)?;
            }
            f.write_char(')')?;
            if let Some(r) = &func.ret {
                write!(f, " -> {}", r.name)?;
            }
            writeln!(f, "\n    {})", func.body)?;
        }
        f.write_str(")")
    }
}
