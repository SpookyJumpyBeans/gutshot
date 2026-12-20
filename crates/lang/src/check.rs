//! Type checker.
//!
//! Runs after parsing and before code generation. It resolves every name,
//! gives every expression a type, and enforces the rules that make a bot safe
//! to run in the arena:
//!
//! - no implicit conversions between `Int` and `Float`;
//! - every `match` covers every case, and every arm can be reached;
//! - no recursion, and every `for` loop has literal bounds, so each decision
//!   terminates;
//! - `board.get(i)` only takes an index known to be in range;
//! - a value is never silently thrown away, so `if c { Raise(10) }` on its own
//!   line is an error instead of a no-op.
//!
//! Like the parser, it reports every error at once. An expression whose type
//! cannot be worked out gets [`Ty::Error`], which every later check accepts
//! without comment, so one mistake produces one message.

use crate::ast::*;
use crate::diag::{Diagnostic, Span};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

/// The largest end bound a `for` loop may have.
pub const MAX_LOOP: i64 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Int,
    Float,
    Bool,
    Rank,
    Suit,
    Card,
    Street,
    Action,
    Hand,
    Board,
    State,
    Result,
    /// No value: statements, `if` without `else`, functions without `-> T`.
    Unit,
    /// A block that always returns early. It fits wherever a value is wanted.
    Never,
    /// Stands in for a type after an error has been reported.
    Error,
}

const TYPE_NAMES: &[&str] = &[
    "Int", "Float", "Bool", "Rank", "Suit", "Card", "Street", "Action", "Hand", "Board", "State",
    "Result",
];

impl Ty {
    pub fn from_name(name: &str) -> Option<Ty> {
        Some(match name {
            "Int" => Ty::Int,
            "Float" => Ty::Float,
            "Bool" => Ty::Bool,
            "Rank" => Ty::Rank,
            "Suit" => Ty::Suit,
            "Card" => Ty::Card,
            "Street" => Ty::Street,
            "Action" => Ty::Action,
            "Hand" => Ty::Hand,
            "Board" => Ty::Board,
            "State" => Ty::State,
            "Result" => Ty::Result,
            _ => return None,
        })
    }

    fn is_numeric(self) -> bool {
        matches!(self, Ty::Int | Ty::Float)
    }

    /// Types represented by a single number at runtime. Only these can be
    /// compared with `==`.
    fn is_scalar(self) -> bool {
        matches!(
            self,
            Ty::Int
                | Ty::Float
                | Ty::Bool
                | Ty::Rank
                | Ty::Suit
                | Ty::Card
                | Ty::Street
                | Ty::Action
        )
    }

    /// `Never` and `Error` fit any expected type.
    fn is_wild(self) -> bool {
        matches!(self, Ty::Never | Ty::Error)
    }

    /// How the type is named in error messages.
    fn describe(self) -> String {
        match self {
            Ty::Unit => "no value".to_string(),
            t => format!("`{t}`"),
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Ty::Int => "Int",
            Ty::Float => "Float",
            Ty::Bool => "Bool",
            Ty::Rank => "Rank",
            Ty::Suit => "Suit",
            Ty::Card => "Card",
            Ty::Street => "Street",
            Ty::Action => "Action",
            Ty::Hand => "Hand",
            Ty::Board => "Board",
            Ty::State => "State",
            Ty::Result => "Result",
            Ty::Unit => "()",
            Ty::Never => "!",
            Ty::Error => "{error}",
        })
    }
}

// ---------------------------------------------------------------------------
// The built-in vocabulary.

const STREETS: &[&str] = &["Preflop", "Flop", "Turn", "River"];
const SUITS: &[&str] = &["Clubs", "Diamonds", "Hearts", "Spades"];
const RANKS: &[&str] = &[
    "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten", "J", "Q", "K", "A",
];
const ACTIONS: &[&str] = &["Fold", "Call", "Raise"];
const BOOLS: &[&str] = &["true", "false"];

const BUILTINS: &[&str] = &[
    "equity", "pot_odds", "random", "float", "int", "min", "max", "abs",
];

/// The values a `match` on `ty` must cover.
fn variants(ty: Ty) -> &'static [&'static str] {
    match ty {
        Ty::Street => STREETS,
        Ty::Suit => SUITS,
        Ty::Rank => RANKS,
        Ty::Action => ACTIONS,
        Ty::Bool => BOOLS,
        _ => &[],
    }
}

/// The type of a named constant such as `Preflop`, `Q` or `Fold`. `Raise`
/// is not a constant on its own: it needs an amount.
fn constant(name: &str) -> Option<Ty> {
    match name {
        "Fold" | "Call" => Some(Ty::Action),
        _ => [Ty::Street, Ty::Suit, Ty::Rank]
            .into_iter()
            .find(|t| variants(*t).contains(&name)),
    }
}

fn fields(ty: Ty) -> &'static [(&'static str, Ty)] {
    match ty {
        Ty::State => &[
            ("hand", Ty::Hand),
            ("board", Ty::Board),
            ("street", Ty::Street),
            ("pot", Ty::Int),
            ("to_call", Ty::Int),
            ("stack", Ty::Int),
            ("opp_stack", Ty::Int),
            ("min_raise", Ty::Int),
            ("max_raise", Ty::Int),
            ("button", Ty::Bool),
            ("big_blind", Ty::Int),
            ("opp_raises", Ty::Int),
        ],
        Ty::Hand => &[
            ("a", Ty::Card),
            ("b", Ty::Card),
            ("high", Ty::Rank),
            ("low", Ty::Rank),
            ("is_pair", Ty::Bool),
            ("suited", Ty::Bool),
            ("gap", Ty::Int),
        ],
        Ty::Board => &[("len", Ty::Int)],
        Ty::Card => &[("rank", Ty::Rank), ("suit", Ty::Suit)],
        Ty::Result => &[
            ("won", Ty::Int),
            ("showdown", Ty::Bool),
            ("opp_raises", Ty::Int),
            ("opp_folded", Ty::Bool),
        ],
        _ => &[],
    }
}

// ---------------------------------------------------------------------------
// Output.

/// A function's signature after its type names are resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct FnSig {
    pub name: String,
    pub params: Vec<Ty>,
    /// [`Ty::Unit`] when the function has no `-> Type`.
    pub ret: Ty,
}

/// What the code generator needs from a program that passed checking.
#[derive(Clone, Debug, Default)]
pub struct Checked {
    /// The type of every expression, keyed by its span.
    pub types: HashMap<Span, Ty>,
    /// One entry per function, in source order.
    pub fns: Vec<FnSig>,
    /// Bot vars and their types, in source order.
    pub vars: Vec<(String, Ty)>,
}

/// Type-checks a parsed program. On failure, returns every error found,
/// sorted by position.
pub fn check(program: &Program) -> Result<Checked, Vec<Diagnostic>> {
    let bot = &program.bot;
    let mut c = Checker::default();
    c.declare_vars(&bot.vars);
    c.declare_fns(bot);
    for (i, f) in bot.fns.iter().enumerate() {
        c.check_fn(i, f);
    }
    c.check_recursion();

    let mut diags = c.diags;
    diags.sort_by_key(|d| d.span.start);
    if !diags.is_empty() {
        return Err(diags);
    }
    Ok(Checked {
        types: c.types,
        fns: c.sigs,
        vars: bot
            .vars
            .iter()
            .map(|v| (v.name.name.clone(), c.vars[v.name.name.as_str()]))
            .collect(),
    })
}

// ---------------------------------------------------------------------------
// The checker.

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Param,
    Let,
    /// A `for` loop variable, with its literal range when the bounds were
    /// valid.
    Loop(Option<(i64, i64)>),
    /// The amount bound by a `Raise(x)` pattern.
    Binding,
}

#[derive(Clone, Copy, Debug)]
struct Local<'a> {
    name: &'a str,
    ty: Ty,
    kind: Kind,
}

#[derive(Default)]
struct Checker<'a> {
    diags: Vec<Diagnostic>,
    vars: HashMap<&'a str, Ty>,
    /// Function name to its index in `sigs` (the first definition wins).
    fns: HashMap<&'a str, usize>,
    sigs: Vec<FnSig>,
    /// In-scope locals, innermost last. Blocks truncate it on exit.
    locals: Vec<Local<'a>>,
    /// The function being checked and its return type.
    current: Option<usize>,
    ret: Option<Ty>,
    /// Call edges `(caller, callee, call span)` between user functions.
    calls: Vec<(usize, usize, Span)>,
    types: HashMap<Span, Ty>,
    /// Unknown names already reported, so `wins = wins + 1` gets one error.
    unknown: HashSet<String>,
}

impl<'a> Checker<'a> {
    fn error(&mut self, d: Diagnostic) {
        self.diags.push(d);
    }

    fn lookup_local(&self, name: &str) -> Option<Local<'a>> {
        self.locals.iter().rev().find(|l| l.name == name).copied()
    }

    fn bind(&mut self, name: &'a Ident, ty: Ty, kind: Kind) {
        self.check_binding_name(name);
        self.locals.push(Local {
            name: &name.name,
            ty,
            kind,
        });
    }

    /// Names a program introduces must start lowercase: uppercase names are
    /// reserved for types and constants.
    fn check_binding_name(&mut self, id: &Ident) {
        if id.name.starts_with(|c: char| c.is_ascii_uppercase()) {
            self.error(
                Diagnostic::error(
                    format!("`{}` starts with an uppercase letter", id.name),
                    id.span,
                )
                .with_label("uppercase names are reserved for types and constants")
                .with_note(format!("rename it `{}`", lower_first(&id.name))),
            );
        }
    }

    fn resolve_type(&mut self, t: &TypeName) -> Ty {
        if let Some(ty) = Ty::from_name(&t.name) {
            return ty;
        }
        let mut d = Diagnostic::error(format!("unknown type `{}`", t.name), t.span)
            .with_label("not a type");
        if let Some(s) = suggest(&t.name, TYPE_NAMES.iter().copied()) {
            d = d.with_note(format!("did you mean `{s}`?"));
        }
        self.error(d);
        Ty::Error
    }

    // -- Declarations -----------------------------------------------------

    fn declare_vars(&mut self, vars: &'a [VarDecl]) {
        for v in vars {
            self.check_binding_name(&v.name);
            let mut ty = self.resolve_type(&v.ty);
            if (!ty.is_wild() && !ty.is_scalar()) || ty == Ty::Card {
                self.error(
                    Diagnostic::error(format!("a bot var cannot hold a `{ty}`"), v.ty.span)
                        .with_label("not storable between hands")
                        .with_note(
                            "bot vars hold `Int`, `Float`, `Bool`, `Rank`, `Suit`, `Street` \
                             or `Action`",
                        ),
                );
                ty = Ty::Error;
            }

            match non_constant(&v.init) {
                Some((span, label)) => self.error(
                    Diagnostic::error("a bot var must start as a constant", span)
                        .with_label(label)
                        .with_note(
                            "vars are set once, before the first hand: use a literal such \
                             as `0`, `0.5` or `true`, or a constant such as `Q`",
                        ),
                ),
                None => {
                    self.check_expr(&v.init, Some(ty));
                }
            }

            let name = v.name.name.as_str();
            if self.vars.contains_key(name) {
                self.error(
                    Diagnostic::error(format!("`{name}` is declared twice"), v.name.span)
                        .with_label("declared again here"),
                );
            } else {
                self.vars.insert(name, ty);
            }
        }
    }

    fn declare_fns(&mut self, bot: &'a Bot) {
        for (i, f) in bot.fns.iter().enumerate() {
            let name = f.name.name.as_str();
            self.check_binding_name(&f.name);
            let clash = if BUILTINS.contains(&name) {
                Some(format!("`{name}` is a built-in function"))
            } else if self.vars.contains_key(name) {
                Some(format!("`{name}` is already a bot var"))
            } else if self.fns.contains_key(name) {
                Some(format!("`{name}` is defined twice"))
            } else {
                self.fns.insert(name, i);
                None
            };
            if let Some(msg) = clash {
                self.error(Diagnostic::error(msg, f.name.span).with_label("choose another name"));
            }

            let mut params = Vec::new();
            for (j, p) in f.params.iter().enumerate() {
                self.check_binding_name(&p.name);
                if f.params[..j].iter().any(|q| q.name.name == p.name.name) {
                    self.error(
                        Diagnostic::error(
                            format!("duplicate parameter `{}`", p.name.name),
                            p.name.span,
                        )
                        .with_label("already used for an earlier parameter"),
                    );
                }
                params.push(self.resolve_type(&p.ty));
            }
            let ret = f.ret.as_ref().map_or(Ty::Unit, |t| self.resolve_type(t));
            self.sigs.push(FnSig {
                name: name.to_string(),
                params,
                ret,
            });

            match name {
                "act" => {
                    self.check_entry(f, Ty::State, Some(Ty::Action), "fn act(s: State) -> Action")
                }
                "on_hand_end" => self.check_entry(f, Ty::Result, None, "fn on_hand_end(r: Result)"),
                _ => {}
            }
        }

        if !self.fns.contains_key("act") {
            self.error(
                Diagnostic::error(
                    format!("bot `{}` has no `act` function", bot.name.name),
                    bot.name.span,
                )
                .with_label("the arena calls `act` for every decision")
                .with_note("add `fn act(s: State) -> Action { ... }`"),
            );
        }
    }

    /// Checks the signature of `act` or `on_hand_end`. Type names that do not
    /// resolve have already been reported, so they are not reported again.
    fn check_entry(&mut self, f: &FnDecl, param: Ty, ret: Option<Ty>, sig: &str) {
        let name = &f.name.name;
        let params_ok =
            f.params.len() == 1 && Ty::from_name(&f.params[0].ty.name).is_none_or(|t| t == param);
        if !params_ok {
            let span = match (f.params.first(), f.params.last()) {
                (Some(a), Some(b)) => a.name.span.to(b.ty.span),
                _ => f.name.span,
            };
            self.error(
                Diagnostic::error(format!("`{name}` must take one `{param}` parameter"), span)
                    .with_label("wrong parameters")
                    .with_note(format!("write `{sig}`")),
            );
        }
        match (ret, &f.ret) {
            (Some(want), Some(r)) if Ty::from_name(&r.name).is_none_or(|t| t == want) => {}
            (None, None) => {}
            (Some(want), r) => self.error(
                Diagnostic::error(
                    format!("`{name}` must return `{want}`"),
                    r.as_ref().map_or(f.name.span, |r| r.span),
                )
                .with_label("wrong return type")
                .with_note(format!("write `{sig}`")),
            ),
            (None, Some(r)) => self.error(
                Diagnostic::error(format!("`{name}` cannot return a value"), r.span)
                    .with_label("remove the return type")
                    .with_note(format!("write `{sig}`")),
            ),
        }
    }

    fn check_fn(&mut self, i: usize, f: &'a FnDecl) {
        let sig = self.sigs[i].clone();
        self.current = Some(i);
        self.ret = Some(sig.ret);
        self.locals.clear();
        self.unknown.clear();
        for (p, ty) in f.params.iter().zip(sig.params) {
            self.locals.push(Local {
                name: &p.name.name,
                ty,
                kind: Kind::Param,
            });
        }
        self.check_block(&f.body, Some(sig.ret));
        self.current = None;
        self.ret = None;
    }

    // -- Blocks and statements ----------------------------------------------

    fn check_block(&mut self, b: &'a Block, want: Option<Ty>) -> Ty {
        let mark = self.locals.len();
        let mut diverges = false;
        for s in &b.stmts {
            diverges |= self.check_stmt(s);
        }
        let ty = match &b.tail {
            Some(e) => self.check_expr(e, want),
            None if diverges => Ty::Never,
            None => match want {
                Some(w) if w != Ty::Unit && !w.is_wild() => {
                    let close = Span::new(b.span.end as usize - 1, b.span.end as usize);
                    let mut d = Diagnostic::error(format!("expected `{w}`, found no value"), close)
                        .with_label("this block ends without a value");
                    if matches!(
                        b.stmts.last(),
                        Some(Stmt {
                            kind: StmtKind::Let { .. },
                            ..
                        })
                    ) {
                        d = d.with_note(
                            "a block's value is its last expression; add one after the `let`",
                        );
                    }
                    self.error(d);
                    Ty::Error
                }
                _ => Ty::Unit,
            },
        };
        self.locals.truncate(mark);
        ty
    }

    /// Checks a statement. Returns true if it always leaves the function.
    fn check_stmt(&mut self, s: &'a Stmt) -> bool {
        match &s.kind {
            StmtKind::Let { name, ty, value } => {
                let ty = match ty {
                    Some(t) => {
                        let ty = self.resolve_type(t);
                        self.check_expr(value, Some(ty));
                        ty
                    }
                    None => match self.check_expr(value, None) {
                        Ty::Unit => {
                            self.error(
                                Diagnostic::error(
                                    format!("`{}` would hold no value", name.name),
                                    value.span,
                                )
                                .with_label("this has no value"),
                            );
                            Ty::Error
                        }
                        Ty::Never => Ty::Error,
                        t => t,
                    },
                };
                self.bind(name, ty, Kind::Let);
                false
            }
            StmtKind::Assign { name, value } => {
                self.check_assign(name, value);
                false
            }
            StmtKind::Return(value) => {
                let ret = self.ret.unwrap_or(Ty::Error);
                match value {
                    None if ret != Ty::Unit && !ret.is_wild() => self.error(
                        Diagnostic::error(
                            format!("`return` needs a value of type `{ret}`"),
                            s.span,
                        )
                        .with_label("missing value"),
                    ),
                    None => {}
                    Some(e) if ret == Ty::Unit => {
                        self.check_expr(e, None);
                        self.error(
                            Diagnostic::error("this function does not return a value", e.span)
                                .with_label("unexpected value"),
                        );
                    }
                    Some(e) => {
                        self.check_expr(e, Some(ret));
                    }
                }
                true
            }
            StmtKind::For {
                var,
                start,
                end,
                body,
            } => {
                let lo = self.loop_bound(start);
                let hi = self.loop_bound(end);
                if let Some(hi) = hi.filter(|&hi| hi > MAX_LOOP) {
                    self.error(
                        Diagnostic::error("loop bound is too large", end.span)
                            .with_label(format!("at most {MAX_LOOP}, found {hi}")),
                    );
                }
                let mark = self.locals.len();
                self.bind(var, Ty::Int, Kind::Loop(lo.zip(hi)));
                self.check_block(body, Some(Ty::Unit));
                self.locals.truncate(mark);
                false
            }
            StmtKind::Expr(e) => self.check_expr(e, Some(Ty::Unit)) == Ty::Never,
        }
    }

    /// A `for` bound must be an integer literal, so the loop runs a known
    /// number of times.
    fn loop_bound(&mut self, e: &'a Expr) -> Option<i64> {
        self.check_expr(e, Some(Ty::Int));
        match &e.kind {
            ExprKind::Int(n) => Some(*n),
            ExprKind::Unary(UnaryOp::Neg, inner) => match inner.kind {
                ExprKind::Int(n) => Some(-n),
                _ => self.bad_bound(e),
            },
            _ => self.bad_bound(e),
        }
    }

    fn bad_bound(&mut self, e: &Expr) -> Option<i64> {
        self.error(
            Diagnostic::error("loop bounds must be integer literals", e.span)
                .with_label("not a literal")
                .with_note("every decision must finish, so a loop runs a fixed number of times"),
        );
        None
    }

    fn check_assign(&mut self, name: &Ident, value: &'a Expr) {
        let n = name.name.as_str();
        if let Some(local) = self.lookup_local(n) {
            let d = match local.kind {
                Kind::Param => {
                    Diagnostic::error(format!("cannot assign to parameter `{n}`"), name.span)
                        .with_label("parameters are read-only")
                }
                Kind::Let => Diagnostic::error(format!("cannot assign to `{n}`"), name.span)
                    .with_label("`let` bindings cannot change")
                    .with_note(format!(
                        "write `let {n} = ...` for a new binding, or declare a bot `var` \
                         to keep a value between hands"
                    )),
                Kind::Loop(_) => {
                    Diagnostic::error(format!("cannot assign to loop variable `{n}`"), name.span)
                        .with_label("loop variables are read-only")
                }
                Kind::Binding => Diagnostic::error(format!("cannot assign to `{n}`"), name.span)
                    .with_label("`match` bindings are read-only"),
            };
            self.error(d);
            self.check_expr(value, None);
        } else if let Some(&ty) = self.vars.get(n) {
            self.check_expr(value, Some(ty));
        } else {
            self.unknown.insert(n.to_string());
            let mut d = Diagnostic::error(format!("cannot find bot var `{n}`"), name.span)
                .with_label("not declared");
            d = match suggest(n, self.vars.keys().copied()) {
                Some(s) => d.with_note(format!("did you mean `{s}`?")),
                None => d.with_note(format!("declare it in the bot: `var {n}: Int = 0`")),
            };
            self.error(d);
            self.check_expr(value, None);
        }
    }

    // -- Expressions ----------------------------------------------------------

    /// Gives `e` a type. With `want`, also reports a mismatch against the
    /// expected type; `Some(Ty::Unit)` means the value is discarded.
    ///
    /// After a mismatch the result is [`Ty::Error`], so callers never need to
    /// compare it against `want` again.
    fn check_expr(&mut self, e: &'a Expr, want: Option<Ty>) -> Ty {
        let ty = match &e.kind {
            ExprKind::If(branches, els) => self.check_if(e, branches, els.as_ref(), want),
            ExprKind::Match(scrutinee, arms) => self.check_match(e, scrutinee, arms, want),
            ExprKind::Block(b) => self.check_block(b, want),
            _ => {
                let found = self.infer(e);
                self.coerce(e, found, want)
            }
        };
        self.types.insert(e.span, ty);
        ty
    }

    fn coerce(&mut self, e: &Expr, found: Ty, want: Option<Ty>) -> Ty {
        let Some(want) = want else { return found };
        if found == want || found.is_wild() || want.is_wild() {
            return found;
        }
        let d = if want == Ty::Unit {
            // A helper may be called just for its effect on bot vars.
            if self.is_user_call(e) {
                return found;
            }
            let d = Diagnostic::error(format!("unused value of type `{found}`"), e.span)
                .with_label("this value is never used");
            if found == Ty::Action {
                d.with_note("to leave the function early, write `return` before it")
            } else {
                d
            }
        } else if found == Ty::Unit {
            Diagnostic::error(format!("expected `{want}`, found no value"), e.span)
                .with_label("this has no value")
        } else {
            let d = Diagnostic::error("mismatched types", e.span)
                .with_label(format!("expected `{want}`, found `{found}`"));
            match conversion_hint(e, found, want) {
                Some(n) => d.with_note(n),
                None => d,
            }
        };
        self.error(d);
        Ty::Error
    }

    fn is_user_call(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Call(callee, _) => {
                matches!(&callee.kind, ExprKind::Name(n) if self.fns.contains_key(n.as_str()))
            }
            _ => false,
        }
    }

    /// Types every expression kind except `if`, `match` and blocks, which
    /// [`Checker::check_expr`] handles because they pass `want` inwards.
    fn infer(&mut self, e: &'a Expr) -> Ty {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::BigBlinds(_) => Ty::Int,
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Name(n) => self.check_name(n, e.span),
            ExprKind::Unary(UnaryOp::Not, x) => {
                self.check_expr(x, Some(Ty::Bool));
                Ty::Bool
            }
            ExprKind::Unary(UnaryOp::Neg, x) => match self.check_expr(x, None) {
                t if t.is_wild() => Ty::Error,
                t if t.is_numeric() => t,
                t => {
                    self.error(
                        Diagnostic::error(format!("cannot negate {}", t.describe()), e.span)
                            .with_label("`-` needs an `Int` or a `Float`"),
                    );
                    Ty::Error
                }
            },
            ExprKind::Binary(op, l, r) => self.check_binary(e, *op, l, r),
            ExprKind::Field(base, field) => {
                let bt = self.check_expr(base, None);
                self.field_type(bt, field)
            }
            ExprKind::Call(callee, args) => self.check_call(e, callee, args),
            ExprKind::If(..) | ExprKind::Match(..) | ExprKind::Block(_) => {
                unreachable!("handled by check_expr")
            }
        }
    }

    fn check_name(&mut self, n: &str, span: Span) -> Ty {
        if let Some(l) = self.lookup_local(n) {
            return l.ty;
        }
        if let Some(&t) = self.vars.get(n) {
            return t;
        }
        if let Some(t) = constant(n) {
            return t;
        }
        let d = if n == "Raise" {
            self.error(
                Diagnostic::error("`Raise` needs an amount", span)
                    .with_label("write `Raise(amount)`"),
            );
            return Ty::Action;
        } else if self.fns.contains_key(n) || BUILTINS.contains(&n) {
            Diagnostic::error(format!("`{n}` is a function"), span)
                .with_label(format!("call it: `{n}(...)`"))
        } else if Ty::from_name(n).is_some() {
            let d = Diagnostic::error(format!("`{n}` is a type, not a value"), span)
                .with_label("not a value");
            if n == "State" {
                d.with_note("the decision state is `act`'s parameter, usually named `s`")
            } else {
                d
            }
        } else {
            if !self.unknown.insert(n.to_string()) {
                return Ty::Error;
            }
            let d =
                Diagnostic::error(format!("cannot find `{n}`"), span).with_label("unknown name");
            let names: Vec<&str> = self
                .locals
                .iter()
                .map(|l| l.name)
                .chain(self.vars.keys().copied())
                .chain(self.fns.keys().copied())
                .chain(BUILTINS.iter().copied())
                .chain(
                    STREETS
                        .iter()
                        .chain(SUITS)
                        .chain(RANKS)
                        .chain(ACTIONS)
                        .copied(),
                )
                .collect();
            match suggest(n, names) {
                Some(s) => d.with_note(format!("did you mean `{s}`?")),
                None => d,
            }
        };
        self.error(d);
        Ty::Error
    }

    fn check_binary(&mut self, e: &'a Expr, op: BinOp, l: &'a Expr, r: &'a Expr) -> Ty {
        if matches!(op, BinOp::And | BinOp::Or) {
            self.check_expr(l, Some(Ty::Bool));
            self.check_expr(r, Some(Ty::Bool));
            return Ty::Bool;
        }
        let lt = self.check_expr(l, None);
        let rt = self.check_expr(r, None);
        let sym = op.symbol();
        let comparison = matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        );
        if lt.is_wild() || rt.is_wild() {
            return if comparison { Ty::Bool } else { Ty::Error };
        }

        if comparison {
            let d = if lt != rt {
                let d = Diagnostic::error(format!("cannot compare `{lt}` with `{rt}`"), e.span)
                    .with_label(format!("`{lt}` {sym} `{rt}`"));
                match mixed_number_hint(l, lt, r, rt) {
                    Some(n) => d.with_note(n),
                    None => d,
                }
            } else if matches!(op, BinOp::Eq | BinOp::Ne) {
                if lt.is_scalar() {
                    return Ty::Bool;
                }
                Diagnostic::error(
                    format!("cannot compare {} with `{sym}`", lt.describe()),
                    e.span,
                )
                .with_label("only single values can be compared")
                .with_note("compare their fields instead")
            } else {
                if matches!(lt, Ty::Int | Ty::Float | Ty::Rank) {
                    return Ty::Bool;
                }
                Diagnostic::error(
                    format!("`{sym}` does not work on {}", lt.describe()),
                    e.span,
                )
                .with_label("these values have no order")
                .with_note("only `Int`, `Float` and `Rank` can be ordered")
            };
            self.error(d);
            return Ty::Bool;
        }

        // Arithmetic.
        let d = if lt == Ty::Rank || rt == Ty::Rank {
            Diagnostic::error("`Rank` supports comparison only", e.span)
                .with_label(format!("cannot use `{sym}` on a `Rank`"))
        } else if !lt.is_numeric() || !rt.is_numeric() {
            let (bad, bt) = if lt.is_numeric() { (r, rt) } else { (l, lt) };
            Diagnostic::error(
                format!("`{sym}` needs numbers, found {}", bt.describe()),
                bad.span,
            )
            .with_label("not an `Int` or a `Float`")
        } else if lt != rt {
            let d = Diagnostic::error(format!("cannot apply `{sym}` to `{lt}` and `{rt}`"), e.span)
                .with_label(format!("`{lt}` {sym} `{rt}`"));
            match mixed_number_hint(l, lt, r, rt) {
                Some(n) => d.with_note(n),
                None => d,
            }
        } else if op == BinOp::Rem && lt == Ty::Float {
            Diagnostic::error("`%` needs `Int` operands", e.span)
                .with_label("`Float` has no remainder")
        } else {
            return lt;
        };
        self.error(d);
        Ty::Error
    }

    fn field_type(&mut self, base: Ty, field: &Ident) -> Ty {
        if base.is_wild() {
            return Ty::Error;
        }
        if let Some(&(_, t)) = fields(base).iter().find(|(n, _)| *n == field.name) {
            return t;
        }
        let d = if base == Ty::Board && field.name == "get" {
            Diagnostic::error("`get` is a method", field.span).with_label("call it as `get(i)`")
        } else {
            self.unknown_field(base, field)
        };
        self.error(d);
        Ty::Error
    }

    fn unknown_field(&self, base: Ty, field: &Ident) -> Diagnostic {
        let all = fields(base);
        if all.is_empty() {
            return Diagnostic::error(format!("{} has no fields", base.describe()), field.span)
                .with_label(format!("unknown field `{}`", field.name));
        }
        let d = Diagnostic::error(
            format!("`{base}` has no field `{}`", field.name),
            field.span,
        )
        .with_label("unknown field");
        match suggest(&field.name, all.iter().map(|(n, _)| *n)) {
            Some(s) => d.with_note(format!("did you mean `{s}`?")),
            None => {
                let mut names: Vec<String> = all.iter().map(|(n, _)| format!("`{n}`")).collect();
                if base == Ty::Board {
                    names.push("`get(i)`".to_string());
                }
                d.with_note(format!("`{base}` has {}", names.join(", ")))
            }
        }
    }

    // -- Calls ----------------------------------------------------------------

    fn check_call(&mut self, e: &'a Expr, callee: &'a Expr, args: &'a [Expr]) -> Ty {
        match &callee.kind {
            ExprKind::Name(n) => self.call_named(e, callee, n, args),
            ExprKind::Field(base, method) => {
                let bt = self.check_expr(base, None);
                if bt == Ty::Board && method.name == "get" {
                    if self.check_args(e, "get", args, &[Ty::Int]) {
                        self.check_board_index(&args[0]);
                    }
                    return Ty::Card;
                }
                if !bt.is_wild() {
                    let d = if fields(bt).iter().any(|(n, _)| *n == method.name) {
                        Diagnostic::error(
                            format!("`{}` is a field, not a method", method.name),
                            method.span,
                        )
                        .with_label("remove the `(...)`")
                    } else {
                        self.unknown_field(bt, method)
                    };
                    self.error(d);
                }
                self.infer_args(args);
                Ty::Error
            }
            _ => {
                self.check_expr(callee, None);
                self.error(
                    Diagnostic::error("this is not a function", callee.span)
                        .with_label("only named functions can be called"),
                );
                self.infer_args(args);
                Ty::Error
            }
        }
    }

    fn call_named(&mut self, e: &'a Expr, callee: &Expr, n: &str, args: &'a [Expr]) -> Ty {
        if let Some(l) = self.lookup_local(n) {
            return self.not_callable(callee, n, l.ty, args);
        }
        if let Some(&t) = self.vars.get(n) {
            return self.not_callable(callee, n, t, args);
        }
        if let Some(&i) = self.fns.get(n) {
            let sig = self.sigs[i].clone();
            if n == "act" || n == "on_hand_end" {
                self.error(
                    Diagnostic::error(format!("`{n}` cannot be called"), callee.span)
                        .with_label("only the arena calls it"),
                );
                self.infer_args(args);
                return sig.ret;
            }
            self.check_args(e, n, args, &sig.params);
            if let Some(cur) = self.current {
                self.calls.push((cur, i, callee.span));
            }
            return sig.ret;
        }
        let fixed = |params: &'static [Ty], ret: Ty| Some((params, ret));
        let builtin = match n {
            "equity" => fixed(&[Ty::Hand, Ty::Board], Ty::Float),
            "pot_odds" => fixed(&[Ty::State], Ty::Float),
            "random" => fixed(&[], Ty::Float),
            "float" => fixed(&[Ty::Int], Ty::Float),
            "int" => fixed(&[Ty::Float], Ty::Int),
            "Raise" => fixed(&[Ty::Int], Ty::Action),
            "abs" => return self.numeric_call(e, n, args, 1),
            "min" | "max" => return self.numeric_call(e, n, args, 2),
            _ => None,
        };
        if let Some((params, ret)) = builtin {
            self.check_args(e, n, args, params);
            return ret;
        }

        let (d, ty) = if let Some(t) = constant(n) {
            let d = Diagnostic::error(format!("`{n}` takes no amount"), e.span)
                .with_label(format!("write `{n}`"));
            (d, t)
        } else if let Some(t) = Ty::from_name(n) {
            let d = Diagnostic::error(format!("`{n}` is a type, not a function"), callee.span)
                .with_label("not a function");
            let d = match t {
                Ty::Int => d.with_note("to convert a `Float`, use `int(...)`"),
                Ty::Float => d.with_note("to convert an `Int`, use `float(...)`"),
                _ => d,
            };
            (d, Ty::Error)
        } else {
            let d = Diagnostic::error(format!("cannot find function `{n}`"), callee.span)
                .with_label("unknown function");
            let names: Vec<&str> = self
                .fns
                .keys()
                .copied()
                .chain(BUILTINS.iter().copied())
                .chain(["Raise"])
                .collect();
            let d = match suggest(n, names) {
                Some(s) => d.with_note(format!("did you mean `{s}`?")),
                None => d,
            };
            (d, Ty::Error)
        };
        self.error(d);
        self.infer_args(args);
        ty
    }

    fn not_callable(&mut self, callee: &Expr, n: &str, ty: Ty, args: &'a [Expr]) -> Ty {
        if !ty.is_wild() {
            self.error(
                Diagnostic::error(format!("`{n}` is not a function"), callee.span)
                    .with_label(format!("`{n}` is {}", ty.describe())),
            );
        }
        self.infer_args(args);
        Ty::Error
    }

    fn infer_args(&mut self, args: &'a [Expr]) {
        for a in args {
            self.check_expr(a, None);
        }
    }

    /// Checks a call's arguments against `params`. Returns false if the
    /// argument count was wrong.
    fn check_args(&mut self, e: &Expr, name: &str, args: &'a [Expr], params: &[Ty]) -> bool {
        if args.len() != params.len() {
            self.arity_error(e, name, args.len(), params.len());
            self.infer_args(args);
            return false;
        }
        for (a, &p) in args.iter().zip(params) {
            self.check_expr(a, Some(p));
        }
        true
    }

    fn arity_error(&mut self, e: &Expr, name: &str, given: usize, want: usize) {
        self.error(
            Diagnostic::error(
                format!(
                    "`{name}` takes {} but {given} {} given",
                    count(want, "argument"),
                    if given == 1 { "was" } else { "were" }
                ),
                e.span,
            )
            .with_label(format!("expected {}", count(want, "argument"))),
        );
    }

    /// `abs`, `min` and `max` work on either numeric type, as long as all
    /// their arguments agree.
    fn numeric_call(&mut self, e: &'a Expr, name: &str, args: &'a [Expr], arity: usize) -> Ty {
        if args.len() != arity {
            self.arity_error(e, name, args.len(), arity);
            self.infer_args(args);
            return Ty::Error;
        }
        let mut tys = Vec::new();
        for a in args {
            tys.push(self.check_expr(a, None));
        }
        if tys.iter().any(|t| t.is_wild()) {
            return Ty::Error;
        }
        if let Some((a, t)) = args.iter().zip(&tys).find(|(_, t)| !t.is_numeric()) {
            self.error(
                Diagnostic::error(
                    format!(
                        "`{name}` needs an `Int` or a `Float`, found {}",
                        t.describe()
                    ),
                    a.span,
                )
                .with_label("not a number"),
            );
            return Ty::Error;
        }
        if arity == 2 && tys[0] != tys[1] {
            let d = Diagnostic::error(
                format!("`{name}` needs two values of the same type"),
                e.span,
            )
            .with_label(format!("`{}` and `{}`", tys[0], tys[1]));
            let d = match mixed_number_hint(&args[0], tys[0], &args[1], tys[1]) {
                Some(n) => d.with_note(n),
                None => d,
            };
            self.error(d);
            return Ty::Error;
        }
        tys[0]
    }

    /// The index of `board.get(i)` must be provably in `0..5`: a literal, or
    /// a loop variable whose range lies inside it.
    fn check_board_index(&mut self, a: &Expr) {
        if self.types.get(&a.span) != Some(&Ty::Int) {
            return; // A type error was already reported.
        }
        let out_of_range = |label: String| {
            Diagnostic::error("board index out of range", a.span)
                .with_label(label)
                .with_note("the board holds at most 5 cards, numbered 0 to 4")
        };
        let d = match &a.kind {
            ExprKind::Int(n) if (0..5).contains(n) => return,
            ExprKind::Int(_) => out_of_range("must be 0 to 4".to_string()),
            ExprKind::Name(n) => match self.lookup_local(n).map(|l| l.kind) {
                Some(Kind::Loop(None)) => return,
                Some(Kind::Loop(Some((lo, hi)))) if lo >= 0 && hi <= 5 => return,
                Some(Kind::Loop(Some((lo, hi)))) => {
                    out_of_range(format!("`{n}` runs from {lo} to {}", hi - 1))
                }
                _ => not_constant_index(a.span),
            },
            _ => not_constant_index(a.span),
        };
        self.error(d);
    }

    // -- if and match -------------------------------------------------------

    fn check_if(
        &mut self,
        e: &Expr,
        branches: &'a [(Expr, Block)],
        els: Option<&'a Block>,
        want: Option<Ty>,
    ) -> Ty {
        for (cond, _) in branches {
            self.check_expr(cond, Some(Ty::Bool));
        }

        let Some(els) = els else {
            // Without `else` the `if` has no value; branch values would be
            // discarded, so they are checked as statements.
            if want.is_some_and(|w| w == Ty::Unit || w.is_wild()) {
                for (_, b) in branches {
                    self.check_block(b, want);
                }
                return Ty::Unit;
            }
            self.error(
                Diagnostic::error(
                    "`if` without `else` has no value",
                    Span::new(e.span.start as usize, e.span.start as usize + 2),
                )
                .with_label("this `if` needs an `else` branch")
                .with_note("a value is expected here, so every case must produce one"),
            );
            for (_, b) in branches {
                self.check_block(b, want);
            }
            return Ty::Error;
        };

        let blocks: Vec<&'a Block> = branches.iter().map(|(_, b)| b).chain([els]).collect();
        match want {
            Some(w) => {
                let mut all_never = true;
                for b in blocks {
                    all_never &= self.check_block(b, Some(w)) == Ty::Never;
                }
                if all_never {
                    Ty::Never
                } else {
                    w
                }
            }
            None => {
                let results: Vec<(Ty, Span)> = blocks
                    .into_iter()
                    .map(|b| (self.check_block(b, None), block_value_span(b)))
                    .collect();
                self.join(results, "`if` branches have different types", "branch")
            }
        }
    }

    /// The common type of the branches of an `if` or the arms of a `match`
    /// when nothing outside says what it should be.
    fn join(&mut self, results: Vec<(Ty, Span)>, msg: &str, noun: &str) -> Ty {
        let mut first: Option<Ty> = None;
        let mut failed = false;
        for (t, span) in results {
            match (t, first) {
                (Ty::Error, _) => failed = true,
                (Ty::Never, _) => {}
                (t, None) => first = Some(t),
                (t, Some(f)) if t == f => {}
                (t, Some(f)) => {
                    self.error(
                        Diagnostic::error(msg, span)
                            .with_label(format!("this is {}", t.describe()))
                            .with_note(format!("the first {noun} is {}", f.describe())),
                    );
                    failed = true;
                }
            }
        }
        match first {
            _ if failed => Ty::Error,
            Some(t) => t,
            None => Ty::Never,
        }
    }

    fn check_match(
        &mut self,
        e: &Expr,
        scrutinee: &'a Expr,
        arms: &'a [Arm],
        want: Option<Ty>,
    ) -> Ty {
        let st = self.check_expr(scrutinee, None);
        let matchable = !variants(st).is_empty();
        if !matchable && !st.is_wild() {
            let d = Diagnostic::error(
                format!("cannot `match` on {}", st.describe()),
                scrutinee.span,
            )
            .with_label("not matchable")
            .with_note("`match` works on `Street`, `Suit`, `Rank`, `Bool` and `Action`");
            let d = if st.is_numeric() {
                d.with_note("use `if` to compare numbers")
            } else {
                d
            };
            self.error(d);
        }

        let mut cover = Coverage::default();
        let mut results = Vec::new();
        for arm in arms {
            let mark = self.locals.len();
            if matchable {
                self.check_pattern(&arm.pat, st, &mut cover);
            } else if let Pattern::Variant(_, Some(b)) = &arm.pat {
                self.bind(b, Ty::Error, Kind::Binding);
            }
            results.push((self.check_expr(&arm.body, want), arm.body.span));
            self.locals.truncate(mark);
        }

        if matchable && !cover.wildcard && !cover.broken {
            let missing: Vec<&str> = variants(st)
                .iter()
                .copied()
                .filter(|v| !cover.names.contains(v))
                .collect();
            if !missing.is_empty() {
                let head = Span {
                    start: e.span.start,
                    end: scrutinee.span.end,
                };
                self.error(
                    Diagnostic::error(
                        format!("`match` does not cover {}", list_or(&missing)),
                        head,
                    )
                    .with_label("not every case is handled")
                    .with_note("add an arm for each, or a `_ =>` arm"),
                );
            }
        }

        match want {
            Some(_) if !results.is_empty() && results.iter().all(|(t, _)| *t == Ty::Never) => {
                Ty::Never
            }
            Some(w) => w,
            None => self.join(results, "`match` arms have different types", "arm"),
        }
    }

    fn check_pattern(&mut self, pat: &'a Pattern, st: Ty, cover: &mut Coverage) {
        let span = pat.span();
        if cover.wildcard || cover.is_full(st) {
            self.error(unreachable_arm(span));
            if let Pattern::Variant(_, Some(b)) = pat {
                self.bind(b, Ty::Error, Kind::Binding);
            }
            return;
        }
        let pattern_type = |name: &str| {
            if name == "Raise" {
                Some(Ty::Action)
            } else {
                constant(name)
            }
        };

        match pat {
            Pattern::Wildcard(_) => cover.wildcard = true,
            Pattern::Bool(b, _) => {
                if st == Ty::Bool {
                    self.cover(cover, if *b { "true" } else { "false" }, span);
                } else {
                    self.bad_pattern(cover, wrong_pattern(span, &b.to_string(), Ty::Bool, st));
                }
            }
            Pattern::Name(id) => match pattern_type(&id.name) {
                Some(t) if t != st => self.bad_pattern(cover, wrong_pattern(span, &id.name, t, st)),
                Some(_) if id.name == "Raise" => {
                    self.error(
                        Diagnostic::error("`Raise` carries an amount", span)
                            .with_label("write `Raise(_)` or `Raise(amount)`"),
                    );
                    cover.names.push("Raise");
                }
                Some(_) => self.cover(cover, &id.name, span),
                None => self.bad_pattern(cover, unknown_pattern(id, st)),
            },
            Pattern::Variant(id, binding) => {
                let mut binding_ty = Ty::Error;
                match pattern_type(&id.name) {
                    Some(t) if t != st => {
                        self.bad_pattern(cover, wrong_pattern(span, &id.name, t, st))
                    }
                    Some(_) if id.name == "Raise" => {
                        self.cover(cover, "Raise", span);
                        binding_ty = Ty::Int;
                    }
                    Some(_) => {
                        self.error(
                            Diagnostic::error(format!("`{}` has no amount", id.name), span)
                                .with_label(format!("write `{}`", id.name)),
                        );
                        self.cover(cover, &id.name, span);
                    }
                    None => self.bad_pattern(cover, unknown_pattern(id, st)),
                }
                if let Some(b) = binding {
                    self.bind(b, binding_ty, Kind::Binding);
                }
            }
        }
    }

    fn bad_pattern(&mut self, cover: &mut Coverage, d: Diagnostic) {
        cover.broken = true;
        self.error(d);
    }

    fn cover(&mut self, cover: &mut Coverage, name: &str, span: Span) {
        let Some(&name) = ACTIONS
            .iter()
            .chain(STREETS)
            .chain(SUITS)
            .chain(RANKS)
            .chain(BOOLS)
            .find(|v| **v == name)
        else {
            return;
        };
        if cover.names.contains(&name) {
            self.error(unreachable_arm(span));
        } else {
            cover.names.push(name);
        }
    }

    // -- Recursion ------------------------------------------------------------

    /// Reports each cycle in the call graph once, at the first call on it.
    fn check_recursion(&mut self) {
        let n = self.sigs.len();
        let mut reported = vec![false; n];
        for f in 0..n {
            if reported[f] {
                continue;
            }
            // Breadth-first search for the shortest path from `f` back to `f`.
            let mut via: Vec<Option<usize>> = vec![None; n];
            let mut queue = VecDeque::from([f]);
            let mut closing = None;
            'search: while let Some(u) = queue.pop_front() {
                for (k, &(from, to, _)) in self.calls.iter().enumerate() {
                    if from != u {
                        continue;
                    }
                    if to == f {
                        closing = Some(k);
                        break 'search;
                    }
                    if via[to].is_none() && to != f {
                        via[to] = Some(k);
                        queue.push_back(to);
                    }
                }
            }
            let Some(k) = closing else { continue };

            let mut edges = vec![k];
            let mut node = self.calls[k].0;
            while node != f {
                let e = via[node].expect("every queued node has a parent edge");
                edges.push(e);
                node = self.calls[e].0;
            }
            edges.reverse();

            let mut chain = vec![format!("`{}`", self.sigs[f].name)];
            for &e in &edges {
                let (from, to, _) = self.calls[e];
                reported[from] = true;
                chain.push(format!("`{}`", self.sigs[to].name));
            }
            let span = self.calls[edges[0]].2;
            self.error(
                Diagnostic::error("recursion is not allowed", span)
                    .with_label(chain.join(" -> "))
                    .with_note(
                        "every decision must finish, so no function may call itself, \
                         directly or through others; use a `for` loop instead",
                    ),
            );
        }
    }
}

#[derive(Default)]
struct Coverage {
    names: Vec<&'static str>,
    wildcard: bool,
    /// A pattern was rejected, so a gap in coverage may be its fault and is
    /// not reported.
    broken: bool,
}

impl Coverage {
    fn is_full(&self, st: Ty) -> bool {
        variants(st).iter().all(|v| self.names.contains(v))
    }
}

// ---------------------------------------------------------------------------
// Helpers.

/// If `e` is not a constant, returns the span of the offending part and a
/// label explaining why.
fn non_constant(e: &Expr) -> Option<(Span, &'static str)> {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => None,
        ExprKind::Name(n) if constant(n).is_some() => None,
        ExprKind::Unary(UnaryOp::Neg, x)
            if matches!(x.kind, ExprKind::Int(_) | ExprKind::Float(_)) =>
        {
            None
        }
        ExprKind::BigBlinds(_) => Some((e.span, "the big blind is set by the match, not the bot")),
        _ => Some((e.span, "not a constant")),
    }
}

fn not_constant_index(span: Span) -> Diagnostic {
    Diagnostic::error("board index must be a constant or a loop variable", span)
        .with_label("not known to be in range")
        .with_note("use a literal such as `0`, or loop with `for i in 0..5 { ... }`")
}

fn unreachable_arm(span: Span) -> Diagnostic {
    Diagnostic::error("unreachable `match` arm", span)
        .with_label("already covered by an earlier arm")
}

fn wrong_pattern(span: Span, text: &str, is: Ty, st: Ty) -> Diagnostic {
    Diagnostic::error(
        format!("`{text}` is a `{is}`, but this `match` is on `{st}`"),
        span,
    )
    .with_label("wrong kind of pattern")
}

fn unknown_pattern(id: &Ident, st: Ty) -> Diagnostic {
    let d = Diagnostic::error(format!("unknown pattern `{}`", id.name), id.span)
        .with_label(format!("not a `{st}`"));
    match suggest(&id.name, variants(st).iter().copied()) {
        Some(s) => d.with_note(format!("did you mean `{s}`?")),
        None => d.with_note("to match anything else, use `_`"),
    }
}

/// The span to blame when a block's value has the wrong type.
fn block_value_span(b: &Block) -> Span {
    b.tail.as_ref().map_or(b.span, |t| t.span)
}

/// A note for an `Int` given where a `Float` is wanted, or the reverse.
fn conversion_hint(e: &Expr, found: Ty, want: Ty) -> Option<String> {
    match (found, want) {
        (Ty::Int, Ty::Float) => Some(match e.kind {
            ExprKind::Int(n) => format!("write `{n}.0` for a `Float`"),
            _ => "convert with `float(...)`".to_string(),
        }),
        (Ty::Float, Ty::Int) => {
            Some("convert with `int(...)`, which rounds toward zero".to_string())
        }
        _ => None,
    }
}

/// A note for an operation that mixes `Int` and `Float`, aimed at the `Int`
/// side.
fn mixed_number_hint(l: &Expr, lt: Ty, r: &Expr, rt: Ty) -> Option<String> {
    let int_side = match (lt, rt) {
        (Ty::Int, Ty::Float) => l,
        (Ty::Float, Ty::Int) => r,
        _ => return None,
    };
    Some(match int_side.kind {
        ExprKind::Int(n) => format!("write `{n}.0` for a `Float`"),
        _ => "there are no implicit conversions: convert the `Int` side with `float(...)`"
            .to_string(),
    })
}

fn count(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// `a`, `a or b`, `a, b or c`, and for long lists `a, b, c, d and 5 more`.
fn list_or(names: &[&str]) -> String {
    let q: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match q.len() {
        0 => String::new(),
        1 => q[0].clone(),
        2..=5 => format!("{} or {}", q[..q.len() - 1].join(", "), q[q.len() - 1]),
        n => format!("{} and {} more", q[..4].join(", "), n - 4),
    }
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_ascii_lowercase().to_string() + c.as_str(),
        None => String::new(),
    }
}

/// The closest candidate to `name`, ignoring case, if it is close enough to
/// be a likely typo: names differing only in case always qualify, otherwise
/// one edit per three characters is allowed. Failing that, an abbreviation
/// of exactly one candidate (`hi` for `high`) qualifies.
fn suggest<'b>(name: &str, candidates: impl IntoIterator<Item = &'b str>) -> Option<&'b str> {
    let lower = name.to_ascii_lowercase();
    let mut best: Option<(usize, &str)> = None;
    let mut prefixed = Vec::new();
    for c in candidates {
        if c == name {
            continue;
        }
        let c_lower = c.to_ascii_lowercase();
        let d = edit_distance(&lower, &c_lower);
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, c));
        }
        if name.len() >= 2 && c_lower.starts_with(&lower) && !prefixed.contains(&c) {
            prefixed.push(c);
        }
    }
    match best {
        Some((d, c)) if d <= name.len() / 3 => Some(c),
        _ if prefixed.len() == 1 => Some(prefixed[0]),
        _ => None,
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse;

    fn errors(src: &str) -> Vec<Diagnostic> {
        let p = parse(src).unwrap_or_else(|d| panic!("parse failed: {d:#?}"));
        check(&p).err().unwrap_or_default()
    }

    /// The single error in `src`.
    fn error(src: &str) -> Diagnostic {
        let mut d = errors(src);
        assert_eq!(d.len(), 1, "{src}\n{d:#?}");
        d.remove(0)
    }

    fn ok(src: &str) {
        let d = errors(src);
        assert!(
            d.is_empty(),
            "{}",
            crate::diag::render_all(&d, src, "t.gut")
        );
    }

    /// A bot whose `act` has the given body.
    fn act(body: &str) -> String {
        format!("bot T {{\n  fn act(s: State) -> Action {{\n{body}\n  }}\n}}")
    }

    /// A bot with an extra item next to a trivial `act`.
    fn with(item: &str) -> String {
        format!("bot T {{\n{item}\n  fn act(s: State) -> Action {{ Fold }}\n}}")
    }

    #[test]
    fn spec_example_checks() {
        ok(r#"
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
}"#);
    }

    #[test]
    fn records_expression_types() {
        let src =
            act("let eq = equity(s.hand, s.board)\nif eq > 0.5 { Raise(s.pot) } else { Call }");
        let p = parse(&src).unwrap();
        let c = check(&p).unwrap();
        let ty_of = |text: &str| {
            let start = src.find(text).unwrap();
            c.types[&Span::new(start, start + text.len())]
        };
        assert_eq!(ty_of("equity(s.hand, s.board)"), Ty::Float);
        assert_eq!(ty_of("s.board"), Ty::Board);
        assert_eq!(ty_of("eq > 0.5"), Ty::Bool);
        assert_eq!(ty_of("s.pot"), Ty::Int);
        assert_eq!(ty_of("Raise(s.pot)"), Ty::Action);
        assert_eq!(c.fns[0].ret, Ty::Action);
    }

    #[test]
    fn no_implicit_conversions() {
        let d = error(&act("let x = s.pot * 0.5\nFold"));
        assert_eq!(d.message, "cannot apply `*` to `Int` and `Float`");
        assert!(d.notes[0].contains("float(...)"));

        let d = error(&act("let x = pot_odds(s) + 1\nFold"));
        assert_eq!(d.notes[0], "write `1.0` for a `Float`");

        let d = error(&act("Raise(pot_odds(s))"));
        assert_eq!(d.label, "expected `Int`, found `Float`");
        assert!(d.notes[0].contains("int(...)"));

        let d = error(&act("let x = min(s.pot, 0.5)\nFold"));
        assert_eq!(d.message, "`min` needs two values of the same type");

        ok(&act(
            "let x = float(s.pot) * 0.5\nRaise(int(x) + s.min_raise)",
        ));
    }

    #[test]
    fn operator_rules() {
        let d = error(&act("let x = s.hand.high + 1\nFold"));
        assert_eq!(d.message, "`Rank` supports comparison only");

        let d = error(&act("let x = 1.5 % 2.0\nFold"));
        assert_eq!(d.message, "`%` needs `Int` operands");

        let d = error(&act("let x = s.hand.a.suit < Hearts\nFold"));
        assert!(d.message.contains("does not work on `Suit`"));

        let d = error(&act("let x = s.hand == s.hand\nFold"));
        assert!(d.message.starts_with("cannot compare `Hand`"));

        let d = error(&act("let x = s.pot and true\nFold"));
        assert_eq!(d.label, "expected `Bool`, found `Int`");

        ok(&act(
            "let x = s.hand.a.suit == Hearts and s.hand.low < Ten\nFold",
        ));
    }

    #[test]
    fn if_branches() {
        let d = error(&act("let x = if s.button { 1 } else { 2.0 }\nFold"));
        assert_eq!(d.message, "`if` branches have different types");
        assert_eq!(d.label, "this is `Float`");

        let d = error(&act("let x = if s.button { 1 }\nFold"));
        assert_eq!(d.message, "`if` without `else` has no value");

        let d = error(&act("if s.pot { Call } else { Fold }"));
        assert_eq!(d.label, "expected `Bool`, found `Int`");

        // Branches that return early fit any type.
        ok(&act(
            "let x = if s.button { 3 } else { return Fold }\nRaise(x)",
        ));
    }

    #[test]
    fn unused_values_are_errors() {
        let d = error(&act("if s.button { Raise(10) }\nFold"));
        assert_eq!(d.message, "unused value of type `Action`");
        assert!(d.notes[0].contains("`return`"));

        let d = error(&act("s.pot + 1\nFold"));
        assert_eq!(d.message, "unused value of type `Int`");

        // Calling a helper for its effect on vars is fine.
        ok(r#"
bot T {
  var n: Int = 0
  fn bump() -> Int { n = n + 1; n }
  fn act(s: State) -> Action {
    bump()
    if s.button { return Raise(10) }
    Fold
  }
}"#);
    }

    #[test]
    fn missing_values() {
        let d = error(&act("let x = 1"));
        assert_eq!(d.message, "expected `Action`, found no value");
        assert!(d.notes[0].contains("after the `let`"));

        let d = error(&with("  fn f() -> Int { return }"));
        assert_eq!(d.message, "`return` needs a value of type `Int`");

        let d = error("bot T {\n  fn act(s: State) -> Action { Fold }\n  fn on_hand_end(r: Result) { return 1 }\n}");
        assert_eq!(d.message, "this function does not return a value");
    }

    #[test]
    fn match_exhaustiveness() {
        let d = error(&act("match s.street { Preflop => Fold, Flop => Call }"));
        assert_eq!(d.message, "`match` does not cover `Turn` or `River`");

        let d = error(&act("match s.hand.high { A => Call, K => Call }"));
        assert_eq!(
            d.message,
            "`match` does not cover `Two`, `Three`, `Four`, `Five` and 7 more"
        );

        let d = error(&act("let b = match s.button { true => 1 }\nFold"));
        assert_eq!(d.message, "`match` does not cover `false`");

        ok(&act(
            "match s.street { Preflop => Fold, Flop => Call, Turn => Call, River => Call }",
        ));
        ok(&act(
            "let b = match s.button { true => 1, false => 2 }\nRaise(b)",
        ));
    }

    #[test]
    fn match_patterns() {
        let d = error(&act(
            "match s.street { Preflop => Fold, Preflop => Call, _ => Call }",
        ));
        assert_eq!(d.message, "unreachable `match` arm");

        let d = error(&act("match s.street { _ => Fold, Flop => Call }"));
        assert_eq!(d.message, "unreachable `match` arm");

        let d = error(&act("match s.street { Q => Fold, _ => Call }"));
        assert_eq!(
            d.message,
            "`Q` is a `Rank`, but this `match` is on `Street`"
        );

        let d = error(&act("match s.street { Flopp => Fold, _ => Call }"));
        assert_eq!(d.notes[0], "did you mean `Flop`?");

        let d = error(&act("match s.street { x => Fold }"));
        assert_eq!(d.message, "unknown pattern `x`");

        let d = error(&act("match s.pot { _ => Fold }"));
        assert_eq!(d.message, "cannot `match` on `Int`");

        let d = error(&act(
            "let a = Call\nmatch a { Fold => Fold, Call => Call, Raise => Call }",
        ));
        assert_eq!(d.message, "`Raise` carries an amount");

        let d = error(&act("let a = Call\nmatch a { Fold(x) => Fold, _ => Call }"));
        assert_eq!(d.message, "`Fold` has no amount");

        ok(&act(
            "let a = Raise(10)\nmatch a { Raise(x) => Raise(x * 2), Fold => Fold, Call => Call }",
        ));
    }

    #[test]
    fn match_arm_types() {
        let d = error(&act(
            "let x = match s.button { true => 1, false => 0.5 }\nFold",
        ));
        assert_eq!(d.message, "`match` arms have different types");
        let d = error(&act("match s.street { Preflop => 1, _ => Fold }"));
        assert_eq!(d.label, "expected `Action`, found `Int`");
    }

    #[test]
    fn recursion_is_rejected_once_per_cycle() {
        let d = error(&with("  fn f(n: Int) -> Int { f(n - 1) }"));
        assert_eq!(d.message, "recursion is not allowed");
        assert_eq!(d.label, "`f` -> `f`");

        let d = error(&with(
            "  fn a() -> Int { b() }\n  fn b() -> Int { c() }\n  fn c() -> Int { a() }",
        ));
        assert_eq!(d.label, "`a` -> `b` -> `c` -> `a`");

        // A diamond is not a cycle.
        ok(&with(
            "  fn a() -> Int { b() + c() }\n  fn b() -> Int { d() }\n  fn c() -> Int { d() }\n  fn d() -> Int { 1 }",
        ));
    }

    #[test]
    fn entry_points() {
        let d = error("bot T {\n  fn helper() -> Int { 1 }\n}");
        assert_eq!(d.message, "bot `T` has no `act` function");

        let d = error("bot T {\n  fn act(r: Result) -> Action { Fold }\n}");
        assert_eq!(d.message, "`act` must take one `State` parameter");

        let d = error("bot T {\n  fn act(s: State) { }\n}");
        assert_eq!(d.message, "`act` must return `Action`");

        let d = error(&with("  fn on_hand_end(r: Result) -> Int { 1 }"));
        assert_eq!(d.message, "`on_hand_end` cannot return a value");

        let d = error(&with("  fn f(s: State) -> Action { act(s) }"));
        assert_eq!(d.message, "`act` cannot be called");
    }

    #[test]
    fn assignment() {
        let d = error(&act("let x = 1\nx = 2\nFold"));
        assert_eq!(d.message, "cannot assign to `x`");

        let d = error(&act("s = s\nFold"));
        assert_eq!(d.message, "cannot assign to parameter `s`");

        let d = error(&act("for i in 0..3 { i = 1 }\nFold"));
        assert_eq!(d.message, "cannot assign to loop variable `i`");

        let d = error(&with("  var n: Int = 0\n  fn f() { n = 0.5 }"));
        assert_eq!(d.label, "expected `Int`, found `Float`");

        let d = error(&with("  var hands: Int = 0\n  fn f() { hand = hand + 1 }"));
        assert_eq!(d.message, "cannot find bot var `hand`");
        assert_eq!(d.notes[0], "did you mean `hands`?");
    }

    #[test]
    fn bot_vars() {
        let d = error(&with("  var n: Int = 3bb"));
        assert_eq!(d.message, "a bot var must start as a constant");
        assert!(d.label.contains("big blind"));

        let d = error(&with("  var a: Int = 0\n  var b: Int = a"));
        assert_eq!(d.label, "not a constant");

        let d = error(&with("  var h: Hand = 0"));
        assert_eq!(d.message, "a bot var cannot hold a `Hand`");

        let d = error(&with("  var n: Int = 0\n  var n: Int = 1"));
        assert_eq!(d.message, "`n` is declared twice");

        ok(&with("  var a: Int = -1\n  var b: Float = 0.5\n  var c: Rank = Q\n  var d: Action = Fold\n  var e: Bool = true"));
    }

    #[test]
    fn names_and_suggestions() {
        let d = error(&act("if pot_odd(s) > 0.5 { Call } else { Fold }"));
        assert_eq!(d.message, "cannot find function `pot_odd`");
        assert_eq!(d.notes[0], "did you mean `pot_odds`?");

        let d = error(&act("if s.pott > 0 { Call } else { Fold }"));
        assert_eq!(d.message, "`State` has no field `pott`");
        assert_eq!(d.notes[0], "did you mean `pot`?");

        let d = error(&act("if s.hand.high == q { Call } else { Fold }"));
        assert_eq!(d.notes[0], "did you mean `Q`?");

        let d = error(&act("let t = Int\nFold"));
        assert_eq!(d.message, "`Int` is a type, not a value");

        let d = error(&act("Raise"));
        assert_eq!(d.message, "`Raise` needs an amount");

        let d = error(&act("Fold(1)"));
        assert_eq!(d.message, "`Fold` takes no amount");

        let d = error(&act("let x: int = 1\nFold"));
        assert_eq!(d.notes[0], "did you mean `Int`?");

        let d = error(&with("  fn Helper() -> Int { 1 }"));
        assert_eq!(d.notes[0], "rename it `helper`");

        let d = error(&with("  fn min() -> Int { 1 }"));
        assert_eq!(d.message, "`min` is a built-in function");

        let d = error(&act("if equity(s.hand) > 0.5 { Call } else { Fold }"));
        assert_eq!(d.message, "`equity` takes 2 arguments but 1 was given");
    }

    #[test]
    fn one_mistake_one_error() {
        // `foo` is unknown; nothing that depends on it is reported again.
        let d = error(&act(
            "let x = foo\nlet y = x + 1.0\nlet z = foo * 2\nRaise(x)",
        ));
        assert_eq!(d.message, "cannot find `foo`");
    }

    #[test]
    fn loops_and_board_indexes() {
        ok(&act("for i in 0..5 { if i < s.board.len and s.board.get(i).rank == A { return Call } }\nFold"));
        ok(&act(
            "if s.board.get(0).suit == Spades { Call } else { Fold }",
        ));

        let d = error(&act("for i in 0..s.pot { }\nFold"));
        assert_eq!(d.message, "loop bounds must be integer literals");

        let d = error(&act("for i in 0..5000 { }\nFold"));
        assert_eq!(d.message, "loop bound is too large");

        let d = error(&act("let c = s.board.get(5)\nFold"));
        assert_eq!(d.message, "board index out of range");

        let d = error(&act("for i in 0..7 { let c = s.board.get(i) }\nFold"));
        assert_eq!(d.label, "`i` runs from 0 to 6");

        let d = error(&act("let c = s.board.get(s.board.len - 1)\nFold"));
        assert_eq!(
            d.message,
            "board index must be a constant or a loop variable"
        );

        let d = error(&act("let c = s.board.get\nFold"));
        assert_eq!(d.message, "`get` is a method");
    }

    #[test]
    fn suggestion_thresholds() {
        assert_eq!(suggest("pott", ["pot", "stack"]), Some("pot"));
        assert_eq!(suggest("x", ["A", "K"]), None);
        assert_eq!(suggest("hi", ["high", "low"]), Some("high"));
        assert_eq!(suggest("s", ["stack", "street"]), None);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }
}
