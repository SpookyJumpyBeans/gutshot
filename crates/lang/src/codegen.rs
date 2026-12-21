//! WebAssembly code generator.
//!
//! Turns a type-checked program into a Wasm module with the interface of
//! SPEC.md §7.3. Every value is a single Wasm number (§7.1), so the module
//! needs no linear memory.
//!
//! The generator relies on the checker: it assumes names resolve, matches are
//! exhaustive and types line up, and panics otherwise. Two details keep the
//! output valid Wasm:
//!
//! - After any expression that always returns (type `Never`) it emits
//!   `unreachable`, which tells the validator the stack is "anything goes"
//!   from there, so the enclosing block's result type is satisfied.
//! - A value produced where none is wanted (a helper called for its effect
//!   on bot vars) is dropped.

use crate::ast::*;
use crate::check::{Checked, Ty};
use crate::rt;
use crate::wasm::{op, BlockType, Code, ConstVal, Module, ValType};
use std::collections::HashMap;

use ValType::{F64, I32, I64};

/// The Wasm type of a Gutshot type, or `None` for types with no value.
pub fn wasm_type(t: Ty) -> Option<ValType> {
    match t {
        Ty::Int | Ty::Board | Ty::Action => Some(I64),
        Ty::Float => Some(F64),
        Ty::Unit | Ty::Never | Ty::Error => None,
        Ty::Bool
        | Ty::Rank
        | Ty::Suit
        | Ty::Card
        | Ty::Street
        | Ty::Hand
        | Ty::State
        | Ty::Result => Some(I32),
    }
}

/// `act`'s parameters, in order. Each is also a global.
pub const STATE_FIELDS: [(&str, ValType); 12] = [
    ("hand", I32),
    ("board", I64),
    ("street", I32),
    ("pot", I64),
    ("to_call", I64),
    ("stack", I64),
    ("opp_stack", I64),
    ("min_raise", I64),
    ("max_raise", I64),
    ("button", I32),
    ("big_blind", I64),
    ("opp_raises", I64),
];

/// `on_hand_end`'s parameters, in order.
pub const RESULT_FIELDS: [(&str, ValType); 4] = [
    ("won", I64),
    ("showdown", I32),
    ("opp_raises", I64),
    ("opp_folded", I32),
];

const IMPORT_EQUITY: u32 = 0;
const IMPORT_RANDOM: u32 = 1;

/// Indices of the internal helper functions.
struct Helpers {
    hand_high: u32,
    hand_low: u32,
    hand_is_pair: u32,
    hand_suited: u32,
    hand_gap: u32,
    board_get: u32,
    int_div: u32,
    int_rem: u32,
    int_min: u32,
    int_max: u32,
    int_abs: u32,
    pot_odds: u32,
}

struct Ctx<'p> {
    checked: &'p Checked,
    fns: HashMap<&'p str, u32>,
    vars: HashMap<&'p str, u32>,
    big_blind: u32,
    state: HashMap<&'static str, u32>,
    result: HashMap<&'static str, u32>,
    h: Helpers,
}

/// Compiles a checked program to the bytes of a Wasm module.
pub fn compile(program: &Program, checked: &Checked) -> Vec<u8> {
    let mut m = Module::new();
    m.import_func("env", "equity", &[I32, I64], &[F64]);
    m.import_func("env", "random", &[], &[F64]);

    // Globals: the big blind, the state and result fields, then bot vars.
    let big_blind = m.add_global(ConstVal::I64(0), true);
    let zero = |t: ValType| match t {
        I32 => ConstVal::I32(0),
        I64 => ConstVal::I64(0),
        F64 => ConstVal::F64(0.0),
    };
    let state: HashMap<_, _> = STATE_FIELDS
        .iter()
        .map(|&(n, t)| (n, m.add_global(zero(t), true)))
        .collect();
    let result: HashMap<_, _> = RESULT_FIELDS
        .iter()
        .map(|&(n, t)| (n, m.add_global(zero(t), true)))
        .collect();
    let vars = program
        .bot
        .vars
        .iter()
        .map(|v| {
            (
                v.name.name.as_str(),
                m.add_global(const_eval(&v.init), true),
            )
        })
        .collect();

    // Declare every function first so calls can refer to any of them.
    let fns: HashMap<_, _> = program
        .bot
        .fns
        .iter()
        .zip(&checked.fns)
        .map(|(f, sig)| {
            let params: Vec<_> = sig.params.iter().filter_map(|t| wasm_type(*t)).collect();
            let results: Vec<_> = wasm_type(sig.ret).into_iter().collect();
            (f.name.name.as_str(), m.declare_func(&params, &results))
        })
        .collect();
    let h = Helpers {
        hand_high: m.declare_func(&[I32], &[I32]),
        hand_low: m.declare_func(&[I32], &[I32]),
        hand_is_pair: m.declare_func(&[I32], &[I32]),
        hand_suited: m.declare_func(&[I32], &[I32]),
        hand_gap: m.declare_func(&[I32], &[I64]),
        board_get: m.declare_func(&[I64, I64], &[I32]),
        int_div: m.declare_func(&[I64, I64], &[I64]),
        int_rem: m.declare_func(&[I64, I64], &[I64]),
        int_min: m.declare_func(&[I64, I64], &[I64]),
        int_max: m.declare_func(&[I64, I64], &[I64]),
        int_abs: m.declare_func(&[I64], &[I64]),
        pot_odds: m.declare_func(&[], &[F64]),
    };
    let ctx = Ctx {
        checked,
        fns,
        vars,
        big_blind,
        state,
        result,
        h,
    };

    for f in &program.bot.fns {
        let code = FnGen::new(&ctx, f).finish(f);
        m.set_body(ctx.fns[f.name.name.as_str()], code);
    }
    emit_helpers(&mut m, &ctx);
    emit_exports(&mut m, &ctx);
    m.finish()
}

/// Evaluates a bot var initialiser, which the checker guarantees is a
/// literal or a named constant, possibly negated.
fn const_eval(e: &Expr) -> ConstVal {
    match &e.kind {
        ExprKind::Int(n) => ConstVal::I64(*n),
        ExprKind::Float(x) => ConstVal::F64(*x),
        ExprKind::Bool(b) => ConstVal::I32(*b as i32),
        ExprKind::Name(n) => match rt::constant(n) {
            Some((v, true)) => ConstVal::I64(v),
            Some((v, false)) => ConstVal::I32(v as i32),
            None => panic!("`{n}` is not a constant"),
        },
        ExprKind::Unary(UnaryOp::Neg, x) => match const_eval(x) {
            ConstVal::I64(v) => ConstVal::I64(v.wrapping_neg()),
            ConstVal::F64(v) => ConstVal::F64(-v),
            c => panic!("cannot negate {c:?}"),
        },
        _ => panic!("var initialiser is not a constant"),
    }
}

fn emit_exports(m: &mut Module, ctx: &Ctx) {
    // init(big_blind)
    let init = m.declare_func(&[I64], &[]);
    let mut c = Code::new();
    c.local_get(0).global_set(ctx.big_blind);
    m.set_body(init, c);
    m.export_func("init", init);

    // act(state fields...) -> action
    let params: Vec<_> = STATE_FIELDS.iter().map(|(_, t)| *t).collect();
    let act = m.declare_func(&params, &[I64]);
    let mut c = Code::new();
    for (i, (name, _)) in STATE_FIELDS.iter().enumerate() {
        c.local_get(i as u32).global_set(ctx.state[name]);
    }
    c.i32_const(0).call(ctx.fns["act"]);
    m.set_body(act, c);
    m.export_func("act", act);

    if let Some(&user) = ctx.fns.get("on_hand_end") {
        let params: Vec<_> = RESULT_FIELDS.iter().map(|(_, t)| *t).collect();
        let f = m.declare_func(&params, &[]);
        let mut c = Code::new();
        for (i, (name, _)) in RESULT_FIELDS.iter().enumerate() {
            c.local_get(i as u32).global_set(ctx.result[name]);
        }
        c.i32_const(0).call(user);
        m.set_body(f, c);
        m.export_func("on_hand_end", f);
    }
}

/// Bodies of the internal helpers. Each mirrors a function in [`rt`].
fn emit_helpers(m: &mut Module, ctx: &Ctx) {
    let h = &ctx.h;

    // Leaves the ranks of a hand's two cards in locals 1 and 2.
    let ranks = |c: &mut Code| {
        let ra = c.add_local(1, I32);
        let rb = c.add_local(1, I32);
        c.local_get(0).i32_const(0xFF).op(op::I32_AND);
        c.i32_const(2).op(op::I32_SHR_U).local_set(ra);
        c.local_get(0).i32_const(8).op(op::I32_SHR_U);
        c.i32_const(0xFF).op(op::I32_AND);
        c.i32_const(2).op(op::I32_SHR_U).local_set(rb);
        (ra, rb)
    };

    for (f, cmp) in [(h.hand_high, op::I32_GT_S), (h.hand_low, op::I32_LT_S)] {
        let mut c = Code::new();
        let (ra, rb) = ranks(&mut c);
        c.local_get(ra)
            .local_get(rb)
            .local_get(ra)
            .local_get(rb)
            .op(cmp);
        c.op(op::SELECT);
        m.set_body(f, c);
    }

    let mut c = Code::new();
    let (ra, rb) = ranks(&mut c);
    c.local_get(ra).local_get(rb).op(op::I32_EQ);
    m.set_body(h.hand_is_pair, c);

    let mut c = Code::new();
    c.local_get(0).i32_const(3).op(op::I32_AND);
    c.local_get(0)
        .i32_const(8)
        .op(op::I32_SHR_U)
        .i32_const(3)
        .op(op::I32_AND);
    c.op(op::I32_EQ);
    m.set_body(h.hand_suited, c);

    let mut c = Code::new();
    c.local_get(0)
        .call(h.hand_high)
        .local_get(0)
        .call(h.hand_low);
    c.op(op::I32_SUB).op(op::I64_EXTEND_I32_S);
    m.set_body(h.hand_gap, c);

    // board_get(b, i) = (b >> (3 + 6i)) & 63
    let mut c = Code::new();
    c.local_get(0).local_get(1).i64_const(6).op(op::I64_MUL);
    c.i64_const(3).op(op::I64_ADD).op(op::I64_SHR_U);
    c.i64_const(63).op(op::I64_AND).op(op::I32_WRAP_I64);
    m.set_body(h.board_get, c);

    // Division and remainder: 0 for a zero divisor; -1 handled separately
    // because `i64.div_s` traps on MIN / -1.
    for (f, minus_one, instr) in [
        (h.int_div, true, op::I64_DIV_S),
        (h.int_rem, false, op::I64_REM_S),
    ] {
        let mut c = Code::new();
        c.local_get(1).op(op::I64_EQZ).if_(BlockType::Value(I64));
        c.i64_const(0);
        c.op(op::ELSE);
        c.local_get(1)
            .i64_const(-1)
            .op(op::I64_EQ)
            .if_(BlockType::Value(I64));
        if minus_one {
            c.i64_const(0).local_get(0).op(op::I64_SUB);
        } else {
            c.i64_const(0);
        }
        c.op(op::ELSE);
        c.local_get(0).local_get(1).op(instr);
        c.op(op::END).op(op::END);
        m.set_body(f, c);
    }

    for (f, cmp) in [(h.int_min, op::I64_LT_S), (h.int_max, op::I64_GT_S)] {
        let mut c = Code::new();
        c.local_get(0)
            .local_get(1)
            .local_get(0)
            .local_get(1)
            .op(cmp);
        c.op(op::SELECT);
        m.set_body(f, c);
    }

    // abs(x) = x < 0 ? 0 - x : x (wraps for MIN, like `wrapping_abs`).
    let mut c = Code::new();
    c.i64_const(0).local_get(0).op(op::I64_SUB);
    c.local_get(0);
    c.local_get(0).i64_const(0).op(op::I64_LT_S);
    c.op(op::SELECT);
    m.set_body(h.int_abs, c);

    // pot_odds() = to_call == 0 ? 0 : to_call / (pot + to_call)
    let (pot, to_call) = (ctx.state["pot"], ctx.state["to_call"]);
    let mut c = Code::new();
    c.global_get(to_call)
        .op(op::I64_EQZ)
        .if_(BlockType::Value(F64));
    c.f64_const(0.0);
    c.op(op::ELSE);
    c.global_get(to_call).op(op::F64_CONVERT_I64_S);
    c.global_get(pot).global_get(to_call).op(op::I64_ADD);
    c.op(op::F64_CONVERT_I64_S).op(op::F64_DIV);
    c.op(op::END);
    m.set_body(h.pot_odds, c);
}

/// Generates the body of one user function.
struct FnGen<'c, 'p> {
    ctx: &'c Ctx<'p>,
    code: Code,
    nparams: usize,
    /// In-scope names and their locals, innermost last.
    scope: Vec<(&'p str, u32)>,
}

impl<'c, 'p> FnGen<'c, 'p> {
    fn new(ctx: &'c Ctx<'p>, f: &'p FnDecl) -> Self {
        FnGen {
            ctx,
            code: Code::new(),
            nparams: f.params.len(),
            scope: f
                .params
                .iter()
                .enumerate()
                .map(|(i, p)| (p.name.name.as_str(), i as u32))
                .collect(),
        }
    }

    fn finish(mut self, f: &'p FnDecl) -> Code {
        let sig_ret = f
            .ret
            .as_ref()
            .and_then(|t| Ty::from_name(&t.name))
            .and_then(wasm_type);
        self.block(&f.body, sig_ret);
        self.code
    }

    fn ty(&self, e: &Expr) -> Ty {
        self.ctx.checked.types[&e.span]
    }

    fn local(&mut self, t: ValType) -> u32 {
        self.code.add_local(self.nparams, t)
    }

    fn lookup(&self, name: &str) -> Option<u32> {
        self.scope
            .iter()
            .rev()
            .find(|(n, _)| *n == name)
            .map(|(_, l)| *l)
    }

    /// Emits a block whose value, if `result` is `Some`, is left on the stack.
    ///
    /// Code after a statement that always returns is never emitted: it could
    /// not run, and the stack is already "anything goes" at that point.
    fn block(&mut self, b: &'p Block, result: Option<ValType>) {
        let mark = self.scope.len();
        let mut diverged = false;
        for s in &b.stmts {
            if self.stmt(s) {
                diverged = true;
                break;
            }
        }
        if let (false, Some(tail)) = (diverged, &b.tail) {
            self.expr(tail);
            if result.is_none() && wasm_type(self.ty(tail)).is_some() {
                self.code.op(op::DROP);
            }
        }
        self.scope.truncate(mark);
    }

    /// Emits a statement. Returns true if it always leaves the function.
    fn stmt(&mut self, s: &'p Stmt) -> bool {
        match &s.kind {
            StmtKind::Let { name, value, .. } => {
                self.expr(value);
                if self.ty(value) == Ty::Never {
                    return true;
                }
                if let Some(t) = wasm_type(self.ty(value)) {
                    let l = self.local(t);
                    self.code.local_set(l);
                    self.scope.push((name.name.as_str(), l));
                }
            }
            StmtKind::Assign { name, value } => {
                self.expr(value);
                if self.ty(value) == Ty::Never {
                    return true;
                }
                self.code.global_set(self.ctx.vars[name.name.as_str()]);
            }
            StmtKind::Return(value) => {
                if let Some(e) = value {
                    self.expr(e);
                }
                self.code.op(op::RETURN);
                return true;
            }
            StmtKind::For {
                var,
                start,
                end,
                body,
            } => {
                let i = self.local(I64);
                self.expr(start);
                self.code.local_set(i);
                self.code.block(BlockType::Empty).loop_(BlockType::Empty);
                self.code.local_get(i);
                self.expr(end);
                self.code.op(op::I64_GE_S).br_if(1);
                self.scope.push((var.name.as_str(), i));
                self.block(body, None);
                self.scope.pop();
                self.code
                    .local_get(i)
                    .i64_const(1)
                    .op(op::I64_ADD)
                    .local_set(i);
                self.code.br(0).op(op::END).op(op::END);
            }
            StmtKind::Expr(e) => {
                self.expr(e);
                match self.ty(e) {
                    Ty::Never => return true,
                    t if wasm_type(t).is_some() => {
                        self.code.op(op::DROP);
                    }
                    _ => {}
                }
            }
        }
        false
    }

    /// Emits `e`, leaving its value (if it has one) on the stack.
    fn expr(&mut self, e: &'p Expr) {
        let ty = self.ty(e);
        let c = &mut self.code;
        match &e.kind {
            ExprKind::Int(n) => {
                c.i64_const(*n);
            }
            ExprKind::Float(x) => {
                c.f64_const(*x);
            }
            ExprKind::BigBlinds(x) => {
                c.f64_const(*x).global_get(self.ctx.big_blind);
                c.op(op::F64_CONVERT_I64_S).op(op::F64_MUL);
                c.i64_trunc_sat_f64_s();
            }
            ExprKind::Bool(b) => {
                c.i32_const(*b as i32);
            }
            ExprKind::Name(n) => self.name(n),
            ExprKind::Unary(UnaryOp::Not, x) => {
                self.expr(x);
                self.code.op(op::I32_EQZ);
            }
            ExprKind::Unary(UnaryOp::Neg, x) => {
                if ty == Ty::Int {
                    self.code.i64_const(0);
                    self.expr(x);
                    self.code.op(op::I64_SUB);
                } else {
                    self.expr(x);
                    self.code.op(op::F64_NEG);
                }
            }
            ExprKind::Binary(bop, l, r) => self.binary(*bop, l, r),
            ExprKind::Field(base, field) => self.field(base, &field.name),
            ExprKind::Call(callee, args) => self.call(callee, args),
            ExprKind::If(branches, els) => self.if_(branches, els.as_ref(), ty),
            ExprKind::Match(scrutinee, arms) => self.match_(scrutinee, arms, ty),
            ExprKind::Block(b) => self.block(b, wasm_type(ty)),
        }
        if ty == Ty::Never {
            self.code.op(op::UNREACHABLE);
        }
    }

    fn name(&mut self, n: &str) {
        if let Some(l) = self.lookup(n) {
            self.code.local_get(l);
        } else if let Some(&g) = self.ctx.vars.get(n) {
            self.code.global_get(g);
        } else {
            match rt::constant(n) {
                Some((v, true)) => self.code.i64_const(v),
                Some((v, false)) => self.code.i32_const(v as i32),
                None => panic!("unresolved name `{n}`"),
            };
        }
    }

    fn binary(&mut self, bop: BinOp, l: &'p Expr, r: &'p Expr) {
        match bop {
            BinOp::And => {
                self.expr(l);
                self.code.if_(BlockType::Value(I32));
                self.expr(r);
                self.code.op(op::ELSE).i32_const(0).op(op::END);
                return;
            }
            BinOp::Or => {
                self.expr(l);
                self.code.if_(BlockType::Value(I32));
                self.code.i32_const(1).op(op::ELSE);
                self.expr(r);
                self.code.op(op::END);
                return;
            }
            _ => {}
        }
        let operand = wasm_type(self.ty(l));
        self.expr(l);
        self.expr(r);
        let h = &self.ctx.h;
        let instr = match (operand, bop) {
            (Some(I64), BinOp::Div) => return void(self.code.call(h.int_div)),
            (Some(I64), BinOp::Rem) => return void(self.code.call(h.int_rem)),
            (Some(I64), BinOp::Add) => op::I64_ADD,
            (Some(I64), BinOp::Sub) => op::I64_SUB,
            (Some(I64), BinOp::Mul) => op::I64_MUL,
            (Some(I64), BinOp::Eq) => op::I64_EQ,
            (Some(I64), BinOp::Ne) => op::I64_NE,
            (Some(I64), BinOp::Lt) => op::I64_LT_S,
            (Some(I64), BinOp::Le) => op::I64_LE_S,
            (Some(I64), BinOp::Gt) => op::I64_GT_S,
            (Some(I64), BinOp::Ge) => op::I64_GE_S,
            (Some(F64), BinOp::Add) => op::F64_ADD,
            (Some(F64), BinOp::Sub) => op::F64_SUB,
            (Some(F64), BinOp::Mul) => op::F64_MUL,
            (Some(F64), BinOp::Div) => op::F64_DIV,
            (Some(F64), BinOp::Eq) => op::F64_EQ,
            (Some(F64), BinOp::Ne) => op::F64_NE,
            (Some(F64), BinOp::Lt) => op::F64_LT,
            (Some(F64), BinOp::Le) => op::F64_LE,
            (Some(F64), BinOp::Gt) => op::F64_GT,
            (Some(F64), BinOp::Ge) => op::F64_GE,
            (Some(I32), BinOp::Eq) => op::I32_EQ,
            (Some(I32), BinOp::Ne) => op::I32_NE,
            (Some(I32), BinOp::Lt) => op::I32_LT_S,
            (Some(I32), BinOp::Le) => op::I32_LE_S,
            (Some(I32), BinOp::Gt) => op::I32_GT_S,
            (Some(I32), BinOp::Ge) => op::I32_GE_S,
            (t, o) => panic!("no instruction for {t:?} {o:?}"),
        };
        self.code.op(instr);
    }

    fn field(&mut self, base: &'p Expr, name: &str) {
        let bt = self.ty(base);
        self.expr(base);
        let h = &self.ctx.h;
        let c = &mut self.code;
        match (bt, name) {
            (Ty::State, _) => {
                c.op(op::DROP).global_get(self.ctx.state[name]);
            }
            (Ty::Result, _) => {
                c.op(op::DROP).global_get(self.ctx.result[name]);
            }
            (Ty::Hand, "a") => {
                c.i32_const(0xFF).op(op::I32_AND);
            }
            (Ty::Hand, "b") => {
                c.i32_const(8)
                    .op(op::I32_SHR_U)
                    .i32_const(0xFF)
                    .op(op::I32_AND);
            }
            (Ty::Hand, "high") => {
                c.call(h.hand_high);
            }
            (Ty::Hand, "low") => {
                c.call(h.hand_low);
            }
            (Ty::Hand, "is_pair") => {
                c.call(h.hand_is_pair);
            }
            (Ty::Hand, "suited") => {
                c.call(h.hand_suited);
            }
            (Ty::Hand, "gap") => {
                c.call(h.hand_gap);
            }
            (Ty::Board, "len") => {
                c.i64_const(7).op(op::I64_AND);
            }
            (Ty::Card, "rank") => {
                c.i32_const(2).op(op::I32_SHR_U);
            }
            (Ty::Card, "suit") => {
                c.i32_const(3).op(op::I32_AND);
            }
            _ => panic!("no field `{name}` on {bt}"),
        }
    }

    fn call(&mut self, callee: &'p Expr, args: &'p [Expr]) {
        if let ExprKind::Field(base, _) = &callee.kind {
            // `board.get(i)`, the only method.
            self.expr(base);
            self.expr(&args[0]);
            self.code.call(self.ctx.h.board_get);
            return;
        }
        let ExprKind::Name(name) = &callee.kind else {
            panic!("bad callee");
        };
        let arg_ty = args.first().map(|a| wasm_type(self.ty(a)));
        for a in args {
            self.expr(a);
        }
        if let Some(&f) = self.ctx.fns.get(name.as_str()) {
            self.code.call(f);
            return;
        }
        let h = &self.ctx.h;
        let c = &mut self.code;
        match (name.as_str(), arg_ty.flatten()) {
            ("Raise", _) => {
                c.i64_const(2).op(op::I64_SHL).i64_const(2).op(op::I64_OR);
            }
            ("equity", _) => {
                c.call(IMPORT_EQUITY);
            }
            ("random", _) => {
                c.call(IMPORT_RANDOM);
            }
            ("pot_odds", _) => {
                c.op(op::DROP).call(h.pot_odds);
            }
            ("float", _) => {
                c.op(op::F64_CONVERT_I64_S);
            }
            ("int", _) => {
                c.i64_trunc_sat_f64_s();
            }
            ("abs", Some(I64)) => {
                c.call(h.int_abs);
            }
            ("abs", Some(F64)) => {
                c.op(op::F64_ABS);
            }
            ("min", Some(I64)) => {
                c.call(h.int_min);
            }
            ("max", Some(I64)) => {
                c.call(h.int_max);
            }
            ("min", Some(F64)) => {
                c.op(op::F64_MIN);
            }
            ("max", Some(F64)) => {
                c.op(op::F64_MAX);
            }
            (n, t) => panic!("no built-in `{n}` for {t:?}"),
        }
    }

    fn block_type(ty: Ty) -> BlockType {
        match wasm_type(ty) {
            Some(t) => BlockType::Value(t),
            None => BlockType::Empty,
        }
    }

    fn if_(&mut self, branches: &'p [(Expr, Block)], els: Option<&'p Block>, ty: Ty) {
        let bt = Self::block_type(ty);
        let result = wasm_type(ty);
        for (i, (cond, block)) in branches.iter().enumerate() {
            if i > 0 {
                self.code.op(op::ELSE);
            }
            self.expr(cond);
            self.code.if_(bt);
            self.block(block, result);
        }
        if let Some(b) = els {
            self.code.op(op::ELSE);
            self.block(b, result);
        }
        for _ in branches {
            self.code.op(op::END);
        }
    }

    fn match_(&mut self, scrutinee: &'p Expr, arms: &'p [Arm], ty: Ty) {
        let st = wasm_type(self.ty(scrutinee)).expect("matchable types have values");
        self.expr(scrutinee);
        let v = self.local(st);
        self.code.local_set(v);

        let bt = Self::block_type(ty);
        let result = wasm_type(ty);
        let mut open = 0;
        for (i, arm) in arms.iter().enumerate() {
            let last = i == arms.len() - 1;
            if !last {
                self.pattern_test(&arm.pat, v, st);
                self.code.if_(bt);
                open += 1;
            }
            let mark = self.scope.len();
            if let Pattern::Variant(_, Some(b)) = &arm.pat {
                let l = self.local(I64);
                self.code
                    .local_get(v)
                    .i64_const(2)
                    .op(op::I64_SHR_S)
                    .local_set(l);
                self.scope.push((b.name.as_str(), l));
            }
            self.expr(&arm.body);
            if result.is_none() && wasm_type(self.ty(&arm.body)).is_some() {
                self.code.op(op::DROP);
            }
            self.scope.truncate(mark);
            if !last {
                self.code.op(op::ELSE);
            }
        }
        for _ in 0..open {
            self.code.op(op::END);
        }
    }

    /// Pushes 1 if the value in local `v` matches `pat`, else 0.
    fn pattern_test(&mut self, pat: &Pattern, v: u32, st: ValType) {
        let c = &mut self.code;
        match pat {
            Pattern::Wildcard(_) => {
                c.i32_const(1);
            }
            Pattern::Bool(true, _) => {
                c.local_get(v);
            }
            Pattern::Bool(false, _) => {
                c.local_get(v).op(op::I32_EQZ);
            }
            Pattern::Name(n) => {
                let (k, _) = rt::constant(&n.name).expect("pattern names are constants");
                c.local_get(v);
                if st == I64 {
                    c.i64_const(k).op(op::I64_EQ);
                } else {
                    c.i32_const(k as i32).op(op::I32_EQ);
                }
            }
            Pattern::Variant(..) => {
                c.local_get(v).i64_const(3).op(op::I64_AND);
                c.i64_const(2).op(op::I64_EQ);
            }
        }
    }
}

fn void<T>(_: T) {}
