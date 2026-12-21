//! Reference interpreter.
//!
//! A direct tree-walking evaluator over the checked AST. It is deliberately
//! simple rather than fast: its job is to define what a Gutshot program
//! means, so the WebAssembly code generator can be tested against it.
//! Values use exactly the Wasm encodings of SPEC.md §7.1, so the two can be
//! compared bit for bit.

use crate::ast::*;
use crate::check::{Checked, Ty};
use crate::rt;
use std::collections::HashMap;

/// The two functions a bot can ask its host for.
pub trait Host {
    fn equity(&mut self, hand: i32, board: i64) -> f64;
    fn random(&mut self) -> f64;
}

/// A runtime value, in its Wasm representation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Val {
    I32(i32),
    I64(i64),
    F64(f64),
    Unit,
}

impl Val {
    fn i32(self) -> i32 {
        match self {
            Val::I32(v) => v,
            v => panic!("expected i32, found {v:?}"),
        }
    }

    fn i64(self) -> i64 {
        match self {
            Val::I64(v) => v,
            v => panic!("expected i64, found {v:?}"),
        }
    }

    fn f64(self) -> f64 {
        match self {
            Val::F64(v) => v,
            v => panic!("expected f64, found {v:?}"),
        }
    }

    fn bool(b: bool) -> Val {
        Val::I32(b as i32)
    }
}

/// The arguments of `act`, already encoded.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StateArgs {
    pub hand: i32,
    pub board: i64,
    pub street: i32,
    pub pot: i64,
    pub to_call: i64,
    pub stack: i64,
    pub opp_stack: i64,
    pub min_raise: i64,
    pub max_raise: i64,
    pub button: bool,
    pub big_blind: i64,
    pub opp_raises: i64,
}

/// The arguments of `on_hand_end`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ResultArgs {
    pub won: i64,
    pub showdown: bool,
    pub opp_raises: i64,
    pub opp_folded: bool,
}

/// Unwinds the evaluator to the enclosing function on `return`.
struct Return(Val);

type Eval = Result<Val, Return>;

pub struct Interp<'p> {
    checked: &'p Checked,
    fns: HashMap<&'p str, &'p FnDecl>,
    vars: HashMap<String, Val>,
    locals: Vec<(&'p str, Val)>,
    state: StateArgs,
    result: ResultArgs,
    big_blind: i64,
}

impl<'p> Interp<'p> {
    /// Prepares a checked program. Bot vars take their initial values.
    pub fn new(program: &'p Program, checked: &'p Checked) -> Interp<'p> {
        let mut it = Interp {
            checked,
            fns: program
                .bot
                .fns
                .iter()
                .map(|f| (f.name.name.as_str(), f))
                .collect(),
            vars: HashMap::new(),
            locals: Vec::new(),
            state: StateArgs::default(),
            result: ResultArgs::default(),
            big_blind: 0,
        };
        let mut no_host = NoHost;
        for v in &program.bot.vars {
            let val = match it.eval(&v.init, &mut no_host) {
                Ok(v) | Err(Return(v)) => v,
            };
            it.vars.insert(v.name.name.clone(), val);
        }
        it
    }

    pub fn init(&mut self, big_blind: i64) {
        self.big_blind = big_blind;
    }

    /// Runs `act` and returns the encoded action.
    pub fn act(&mut self, host: &mut dyn Host, state: StateArgs) -> i64 {
        self.state = state;
        self.call("act", vec![Val::I32(0)], host).i64()
    }

    /// Runs `on_hand_end`, if the bot defines it.
    pub fn on_hand_end(&mut self, host: &mut dyn Host, result: ResultArgs) {
        self.result = result;
        if self.fns.contains_key("on_hand_end") {
            self.call("on_hand_end", vec![Val::I32(0)], host);
        }
    }

    /// The current value of a bot var.
    pub fn var(&self, name: &str) -> Option<Val> {
        self.vars.get(name).copied()
    }

    fn call(&mut self, name: &str, args: Vec<Val>, host: &mut dyn Host) -> Val {
        let f = self.fns[name];
        let saved = std::mem::take(&mut self.locals);
        for (p, v) in f.params.iter().zip(args) {
            self.locals.push((p.name.name.as_str(), v));
        }
        let v = match self.block(&f.body, host) {
            Ok(v) | Err(Return(v)) => v,
        };
        self.locals = saved;
        // A function declared without `-> T` has no value, even if its body
        // ends in an expression (such as a call made for its effect).
        if f.ret.is_none() {
            Val::Unit
        } else {
            v
        }
    }

    fn ty(&self, e: &Expr) -> Ty {
        self.checked.types[&e.span]
    }

    fn block(&mut self, b: &'p Block, host: &mut dyn Host) -> Eval {
        let mark = self.locals.len();
        let result = (|| {
            for s in &b.stmts {
                self.stmt(s, host)?;
            }
            match &b.tail {
                Some(e) => self.eval(e, host),
                None => Ok(Val::Unit),
            }
        })();
        self.locals.truncate(mark);
        result
    }

    fn stmt(&mut self, s: &'p Stmt, host: &mut dyn Host) -> Result<(), Return> {
        match &s.kind {
            StmtKind::Let { name, value, .. } => {
                let v = self.eval(value, host)?;
                self.locals.push((name.name.as_str(), v));
            }
            StmtKind::Assign { name, value } => {
                let v = self.eval(value, host)?;
                self.vars.insert(name.name.clone(), v);
            }
            StmtKind::Return(value) => {
                let v = match value {
                    Some(e) => self.eval(e, host)?,
                    None => Val::Unit,
                };
                return Err(Return(v));
            }
            StmtKind::For {
                var,
                start,
                end,
                body,
            } => {
                let lo = self.eval(start, host)?.i64();
                let hi = self.eval(end, host)?.i64();
                for i in lo..hi {
                    self.locals.push((var.name.as_str(), Val::I64(i)));
                    let r = self.block(body, host);
                    self.locals.pop();
                    r?;
                }
            }
            StmtKind::Expr(e) => {
                self.eval(e, host)?;
            }
        }
        Ok(())
    }

    fn lookup(&self, name: &str) -> Val {
        if let Some((_, v)) = self.locals.iter().rev().find(|(n, _)| *n == name) {
            return *v;
        }
        if let Some(v) = self.vars.get(name) {
            return *v;
        }
        match rt::constant(name) {
            Some((v, true)) => Val::I64(v),
            Some((v, false)) => Val::I32(v as i32),
            None => panic!("unresolved name `{name}` in a checked program"),
        }
    }

    fn eval(&mut self, e: &'p Expr, host: &mut dyn Host) -> Eval {
        let v = match &e.kind {
            ExprKind::Int(n) => Val::I64(*n),
            ExprKind::Float(x) => Val::F64(*x),
            ExprKind::BigBlinds(x) => Val::I64(rt::bb_chips(*x, self.big_blind)),
            ExprKind::Bool(b) => Val::bool(*b),
            ExprKind::Name(n) => self.lookup(n),
            ExprKind::Unary(UnaryOp::Not, x) => Val::bool(self.eval(x, host)?.i32() == 0),
            ExprKind::Unary(UnaryOp::Neg, x) => match self.eval(x, host)? {
                Val::I64(v) => Val::I64(v.wrapping_neg()),
                Val::F64(v) => Val::F64(-v),
                v => panic!("cannot negate {v:?}"),
            },
            ExprKind::Binary(op, l, r) => self.binary(*op, l, r, host)?,
            ExprKind::Field(base, field) => {
                let bt = self.ty(base);
                let b = self.eval(base, host)?;
                self.field(bt, b, &field.name)
            }
            ExprKind::Call(callee, args) => self.call_expr(callee, args, host)?,
            ExprKind::If(branches, els) => {
                for (cond, block) in branches {
                    if self.eval(cond, host)?.i32() != 0 {
                        return self.block(block, host);
                    }
                }
                match els {
                    Some(b) => self.block(b, host)?,
                    None => Val::Unit,
                }
            }
            ExprKind::Match(scrutinee, arms) => {
                let v = self.eval(scrutinee, host)?;
                for arm in arms {
                    if let Some(binding) = pattern_matches(&arm.pat, v) {
                        let mark = self.locals.len();
                        if let Some((name, amount)) = binding {
                            self.locals.push((name, Val::I64(amount)));
                        }
                        let r = self.eval(&arm.body, host);
                        self.locals.truncate(mark);
                        return r;
                    }
                }
                unreachable!("non-exhaustive match in a checked program")
            }
            ExprKind::Block(b) => self.block(b, host)?,
        };
        Ok(v)
    }

    fn binary(&mut self, op: BinOp, l: &'p Expr, r: &'p Expr, host: &mut dyn Host) -> Eval {
        if op == BinOp::And {
            let lv = self.eval(l, host)?.i32() != 0;
            return Ok(Val::bool(lv && self.eval(r, host)?.i32() != 0));
        }
        if op == BinOp::Or {
            let lv = self.eval(l, host)?.i32() != 0;
            return Ok(Val::bool(lv || self.eval(r, host)?.i32() != 0));
        }
        let lv = self.eval(l, host)?;
        let rv = self.eval(r, host)?;
        Ok(match (lv, rv) {
            (Val::I64(a), Val::I64(b)) => match op {
                BinOp::Add => Val::I64(a.wrapping_add(b)),
                BinOp::Sub => Val::I64(a.wrapping_sub(b)),
                BinOp::Mul => Val::I64(a.wrapping_mul(b)),
                BinOp::Div => Val::I64(rt::int_div(a, b)),
                BinOp::Rem => Val::I64(rt::int_rem(a, b)),
                _ => Val::bool(compare(op, a, b)),
            },
            (Val::F64(a), Val::F64(b)) => match op {
                BinOp::Add => Val::F64(a + b),
                BinOp::Sub => Val::F64(a - b),
                BinOp::Mul => Val::F64(a * b),
                BinOp::Div => Val::F64(a / b),
                _ => Val::bool(compare(op, a, b)),
            },
            (Val::I32(a), Val::I32(b)) => Val::bool(compare(op, a, b)),
            (a, b) => panic!("bad operands {a:?} {op:?} {b:?}"),
        })
    }

    fn field(&self, base: Ty, v: Val, name: &str) -> Val {
        let st = &self.state;
        let rs = &self.result;
        match (base, name) {
            (Ty::State, "hand") => Val::I32(st.hand),
            (Ty::State, "board") => Val::I64(st.board),
            (Ty::State, "street") => Val::I32(st.street),
            (Ty::State, "pot") => Val::I64(st.pot),
            (Ty::State, "to_call") => Val::I64(st.to_call),
            (Ty::State, "stack") => Val::I64(st.stack),
            (Ty::State, "opp_stack") => Val::I64(st.opp_stack),
            (Ty::State, "min_raise") => Val::I64(st.min_raise),
            (Ty::State, "max_raise") => Val::I64(st.max_raise),
            (Ty::State, "button") => Val::bool(st.button),
            (Ty::State, "big_blind") => Val::I64(st.big_blind),
            (Ty::State, "opp_raises") => Val::I64(st.opp_raises),
            (Ty::Result, "won") => Val::I64(rs.won),
            (Ty::Result, "showdown") => Val::bool(rs.showdown),
            (Ty::Result, "opp_raises") => Val::I64(rs.opp_raises),
            (Ty::Result, "opp_folded") => Val::bool(rs.opp_folded),
            (Ty::Hand, "a") => Val::I32(rt::hand_a(v.i32())),
            (Ty::Hand, "b") => Val::I32(rt::hand_b(v.i32())),
            (Ty::Hand, "high") => Val::I32(rt::hand_high(v.i32())),
            (Ty::Hand, "low") => Val::I32(rt::hand_low(v.i32())),
            (Ty::Hand, "is_pair") => Val::bool(rt::hand_is_pair(v.i32())),
            (Ty::Hand, "suited") => Val::bool(rt::hand_suited(v.i32())),
            (Ty::Hand, "gap") => Val::I64(rt::hand_gap(v.i32())),
            (Ty::Board, "len") => Val::I64(rt::board_len(v.i64())),
            (Ty::Card, "rank") => Val::I32(rt::card_rank(v.i32())),
            (Ty::Card, "suit") => Val::I32(rt::card_suit(v.i32())),
            _ => panic!("no field `{name}` on {base} in a checked program"),
        }
    }

    fn call_expr(&mut self, callee: &'p Expr, args: &'p [Expr], host: &mut dyn Host) -> Eval {
        let mut vals = Vec::with_capacity(args.len());
        for a in args {
            vals.push(self.eval(a, host)?);
        }
        let name = match &callee.kind {
            ExprKind::Name(n) => n.as_str(),
            ExprKind::Field(base, method) if method.name == "get" => {
                let b = self.eval(base, host)?.i64();
                return Ok(Val::I32(rt::board_get(b, vals[0].i64())));
            }
            _ => panic!("bad callee in a checked program"),
        };
        if self.fns.contains_key(name) {
            return Ok(self.call(name, vals, host));
        }
        Ok(match (name, vals.as_slice()) {
            ("Raise", [a]) => Val::I64(rt::raise(a.i64())),
            ("equity", [h, b]) => Val::F64(host.equity(h.i32(), b.i64())),
            ("pot_odds", [_]) => Val::F64(rt::pot_odds(self.state.pot, self.state.to_call)),
            ("random", []) => Val::F64(host.random()),
            ("float", [x]) => Val::F64(x.i64() as f64),
            ("int", [x]) => Val::I64(rt::trunc_sat(x.f64())),
            ("abs", [Val::I64(x)]) => Val::I64(x.wrapping_abs()),
            ("abs", [Val::F64(x)]) => Val::F64(x.abs()),
            ("min", [Val::I64(a), Val::I64(b)]) => Val::I64(*a.min(b)),
            ("max", [Val::I64(a), Val::I64(b)]) => Val::I64(*a.max(b)),
            ("min", [Val::F64(a), Val::F64(b)]) => Val::F64(rt::fmin(*a, *b)),
            ("max", [Val::F64(a), Val::F64(b)]) => Val::F64(rt::fmax(*a, *b)),
            _ => panic!("bad call to `{name}` in a checked program"),
        })
    }
}

fn compare<T: PartialOrd>(op: BinOp, a: T, b: T) -> bool {
    match op {
        BinOp::Eq => a == b,
        BinOp::Ne => a != b,
        BinOp::Lt => a < b,
        BinOp::Le => a <= b,
        BinOp::Gt => a > b,
        BinOp::Ge => a >= b,
        _ => unreachable!("not a comparison: {op:?}"),
    }
}

/// `None` if the pattern does not match; otherwise the `Raise(x)` binding,
/// if there is one.
#[allow(clippy::option_option)]
fn pattern_matches(p: &Pattern, v: Val) -> Option<Option<(&str, i64)>> {
    let hit = match (p, v) {
        (Pattern::Wildcard(_), _) => true,
        (Pattern::Bool(b, _), Val::I32(x)) => (x != 0) == *b,
        (Pattern::Name(n), Val::I64(x)) => rt::constant(&n.name).is_some_and(|(c, _)| c == x),
        (Pattern::Name(n), Val::I32(x)) => {
            rt::constant(&n.name).is_some_and(|(c, _)| c == x as i64)
        }
        (Pattern::Variant(_, binding), Val::I64(x)) => {
            if !rt::is_raise(x) {
                return None;
            }
            return Some(
                binding
                    .as_ref()
                    .map(|b| (b.name.as_str(), rt::raise_amount(x))),
            );
        }
        _ => false,
    };
    hit.then_some(None)
}

/// Used while evaluating bot var initialisers, which are constants.
struct NoHost;

impl Host for NoHost {
    fn equity(&mut self, _: i32, _: i64) -> f64 {
        unreachable!("var initialisers are constants")
    }
    fn random(&mut self) -> f64 {
        unreachable!("var initialisers are constants")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check_source;

    struct FixedHost;
    impl Host for FixedHost {
        fn equity(&mut self, _: i32, b: i64) -> f64 {
            // Deterministic stand-in: more board cards, more equity.
            0.3 + 0.1 * rt::board_len(b) as f64
        }
        fn random(&mut self) -> f64 {
            0.25
        }
    }

    fn state(street: i32, board: &[u8], pot: i64, to_call: i64) -> StateArgs {
        StateArgs {
            hand: rt::pack_hand(48, 49), // Ac Ad
            board: rt::pack_board(board),
            street,
            pot,
            to_call,
            stack: 9_000,
            opp_stack: 9_000,
            min_raise: 200,
            max_raise: 9_000,
            button: true,
            big_blind: 100,
            opp_raises: 0,
        }
    }

    fn run(src: &str, st: StateArgs) -> rt::Decoded {
        let (p, c) = check_source(src).unwrap_or_else(|d| panic!("{d:#?}"));
        let mut it = Interp::new(&p, &c);
        it.init(100);
        rt::decode_action(it.act(&mut FixedHost, st))
    }

    #[test]
    fn spec_example_bot() {
        let src = include_str!("../../../examples/tight_aggro.gut");
        // Aces preflop: raise to 3bb.
        assert_eq!(run(src, state(0, &[], 150, 50)), rt::Decoded::Raise(300));
        // Flop, equity 0.6 vs price 0.2: raise half the pot.
        assert_eq!(
            run(src, state(1, &[0, 5, 9], 400, 100)),
            rt::Decoded::Raise(200)
        );
    }

    #[test]
    fn vars_persist_and_on_hand_end_runs() {
        let src = "bot B {
            var hands: Int = 0
            fn act(s: State) -> Action { if hands > 1 { Fold } else { Call } }
            fn on_hand_end(r: Result) { hands = hands + 1 }
        }";
        let (p, c) = check_source(src).unwrap();
        let mut it = Interp::new(&p, &c);
        let st = state(0, &[], 150, 50);
        assert_eq!(it.act(&mut FixedHost, st), rt::CALL);
        for _ in 0..2 {
            it.on_hand_end(&mut FixedHost, ResultArgs::default());
        }
        assert_eq!(it.var("hands"), Some(Val::I64(2)));
        assert_eq!(it.act(&mut FixedHost, st), rt::FOLD);
    }

    #[test]
    fn loops_matches_and_early_return() {
        let src = "bot B {
            fn total(s: State) -> Int {
                let n = 0
                for i in 0..5 {
                    if i >= s.board.len { return i * 10 }
                }
                n
            }
            fn act(s: State) -> Action {
                let t = total(s)
                match Raise(t) {
                    Raise(x) => if x == 30 { Raise(x + 1) } else { Fold }
                    _ => Call
                }
            }
        }";
        assert_eq!(run(src, state(1, &[1, 2, 3], 0, 0)), rt::Decoded::Raise(31));
        assert_eq!(run(src, state(2, &[1, 2, 3, 4], 0, 0)), rt::Decoded::Fold);
    }
}
