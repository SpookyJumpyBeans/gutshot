//! Differential tests: every program is run both by the reference
//! interpreter and as compiled WebAssembly (on the `wasmi` engine), on the
//! same random game states, and the two must agree on every action.
//!
//! The host's `equity` and `random` draw from one seeded stream, so if the
//! compiled code called them in a different order or a different number of
//! times, the outputs would diverge too.

use lang::interp::{Host, Interp, ResultArgs, StateArgs};
use lang::{check_source, codegen, rt};
use wasmi::{Caller, Engine, Linker, Module, Store, TypedFunc};

/// SplitMix64, so the tests need no RNG dependency.
#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn float(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[self.below(xs.len() as u64) as usize]
    }
}

/// Deterministic host: answers depend on the arguments and on how many
/// calls came before.
#[derive(Clone)]
struct DetHost(Rng);

impl Host for DetHost {
    fn equity(&mut self, hand: i32, board: i64) -> f64 {
        let salt = (hand as u64).wrapping_mul(31) ^ board as u64;
        ((self.0.next() ^ salt) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn random(&mut self) -> f64 {
        self.0.float()
    }
}

type ActFn = TypedFunc<(i32, i64, i32, i64, i64, i64, i64, i64, i64, i32, i64, i64), i64>;

struct WasmBot {
    store: Store<DetHost>,
    act: ActFn,
    end: Option<TypedFunc<(i64, i32, i64, i32), ()>>,
}

impl WasmBot {
    fn new(bytes: &[u8], host: DetHost, big_blind: i64) -> WasmBot {
        let engine = Engine::default();
        let module = Module::new(&engine, bytes).expect("compiled module is invalid Wasm");
        let mut store = Store::new(&engine, host);
        let mut linker = Linker::new(&engine);
        linker
            .func_wrap(
                "env",
                "equity",
                |mut c: Caller<'_, DetHost>, h: i32, b: i64| c.data_mut().equity(h, b),
            )
            .unwrap();
        linker
            .func_wrap("env", "random", |mut c: Caller<'_, DetHost>| {
                c.data_mut().random()
            })
            .unwrap();
        let inst = linker.instantiate_and_start(&mut store, &module).unwrap();
        inst.get_typed_func::<i64, ()>(&store, "init")
            .unwrap()
            .call(&mut store, big_blind)
            .unwrap();
        let act = inst.get_typed_func(&store, "act").unwrap();
        let end = inst.get_typed_func(&store, "on_hand_end").ok();
        WasmBot { store, act, end }
    }

    fn act(&mut self, s: StateArgs) -> i64 {
        let args = (
            s.hand,
            s.board,
            s.street,
            s.pot,
            s.to_call,
            s.stack,
            s.opp_stack,
            s.min_raise,
            s.max_raise,
            s.button as i32,
            s.big_blind,
            s.opp_raises,
        );
        self.act.call(&mut self.store, args).expect("act trapped")
    }

    fn on_hand_end(&mut self, r: ResultArgs) {
        if let Some(f) = &self.end {
            let args = (r.won, r.showdown as i32, r.opp_raises, r.opp_folded as i32);
            f.call(&mut self.store, args).expect("on_hand_end trapped");
        }
    }
}

fn random_state(rng: &mut Rng, wild: bool) -> StateArgs {
    let mut deck: Vec<u8> = (0..52).collect();
    for i in (1..52).rev() {
        deck.swap(i, rng.below(i as u64 + 1) as usize);
    }
    let street = rng.below(4) as i32;
    let shown = [0, 3, 4, 5][street as usize];
    let chips = |rng: &mut Rng| -> i64 {
        if wild {
            rng.pick(&[0, 1, -1, 7, 150, 10_000, i64::MAX, i64::MIN, -9_999])
        } else {
            rng.below(20_000) as i64
        }
    };
    StateArgs {
        hand: rt::pack_hand(deck[0], deck[1]),
        board: rt::pack_board(&deck[2..2 + shown]),
        street,
        pot: chips(rng),
        to_call: if rng.below(3) == 0 { 0 } else { chips(rng) },
        stack: chips(rng),
        opp_stack: chips(rng),
        min_raise: chips(rng),
        max_raise: chips(rng),
        button: rng.below(2) == 0,
        big_blind: 100,
        opp_raises: rng.below(4) as i64,
    }
}

/// Runs `src` both ways for `steps` random calls; panics on disagreement.
fn differential(src: &str, seed: u64, steps: usize, wild: bool) {
    let (program, checked) = check_source(src).unwrap_or_else(|d| panic!("{src}\n{d:#?}"));
    let bytes = codegen::compile(&program, &checked);

    let host = DetHost(Rng(seed ^ 0xABCD));
    let mut interp_host = host.clone();
    let mut it = Interp::new(&program, &checked);
    it.init(100);
    let mut wasm = WasmBot::new(&bytes, host, 100);

    let mut rng = Rng(seed);
    for step in 0..steps {
        if rng.below(4) == 0 {
            let r = ResultArgs {
                won: rng.pick(&[-500, 0, 75, 10_000, i64::MIN]),
                showdown: rng.below(2) == 0,
                opp_raises: rng.below(5) as i64,
                opp_folded: rng.below(2) == 0,
            };
            it.on_hand_end(&mut interp_host, r);
            wasm.on_hand_end(r);
        } else {
            let s = random_state(&mut rng, wild);
            let want = it.act(&mut interp_host, s);
            let got = wasm.act(s);
            assert_eq!(
                rt::decode_action(got),
                rt::decode_action(want),
                "step {step}: wasm disagrees with the interpreter\nstate: {s:?}\nprogram:\n{src}"
            );
        }
    }
}

#[test]
fn examples_agree() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
    let mut n = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|x| x == "gut") {
            let src = std::fs::read_to_string(&path).unwrap();
            differential(&src, 1, 3_000, false);
            n += 1;
        }
    }
    assert!(n >= 3);
}

const CARDS: &str = r#"
bot Cards {
  var acc: Int = 0
  var seen_pairs: Int = 0
  var last_suit: Suit = Clubs
  var best: Rank = Two

  fn tally(s: State) {
    acc = 0
    for i in 0..5 {
      if i < s.board.len {
        let c = s.board.get(i)
        acc = acc + match c.suit { Clubs => 1, Diamonds => 2, Hearts => 3, Spades => 4 } * 10
          + match c.rank { A => 14, K => 13, _ => 0 }
      }
    }
  }

  fn hand_code(h: Hand) -> Int {
    let bonus = if h.is_pair { 100 } elif h.suited { 50 } else { 0 }
    bonus + h.gap * 7 + match h.high { A => 5, K => 4, Q => 3, _ => 1 }
  }

  fn act(s: State) -> Action {
    tally(s)
    if s.hand.is_pair { seen_pairs = seen_pairs + 1 }
    last_suit = s.hand.a.suit
    if s.hand.high > best { best = s.hand.high }
    let low_card = s.hand.b
    let code = hand_code(s.hand) + acc + seen_pairs
    match s.street {
      Preflop => if code % 3 == 0 { Raise(code + 2bb) } else { Call }
      Flop => if low_card.rank <= s.hand.low { Raise(code) } else { Fold }
      Turn => if last_suit == Spades or best == A { Fold } else { Raise(code * 2) }
      River => Raise(code - hand_code(s.hand))
    }
  }
}
"#;

const NUMBERS: &str = r#"
bot Numbers {
  var f: Float = 0.5
  var flag: Bool = false
  var last: Action = Fold
  var n: Int = -1

  fn bump() -> Int {
    n = n + 1
    n
  }

  fn mix(a: Int, b: Int) -> Int {
    if b == 0 { return a }
    (a / b) + (a % b) - abs(b) + min(a, b) * max(a, -b)
  }

  fn act(s: State) -> Action {
    bump()
    f = f * 1.5 + float(s.to_call) / float(max(s.pot, 1)) - random()
    flag = not flag and f > 0.75 or s.button
    let e = equity(s.hand, s.board)
    let p = pot_odds(s)
    let m = mix(s.pot, s.to_call - 50)
    let r = match last {
      Raise(x) => x / 2
      Call => 7
      Fold => -3
    }
    last = if flag { Raise(m + r) } elif e > p { Call } else { Fold }
    if n % 4 == 3 { return Raise(int(min(f, e) * 1000.0) + int(max(-f, abs(p - e)) * 100.0)) }
    let k = {
      if s.street == River { return last }
      2
    }
    match flag {
      true => Raise(k * s.big_blind + 1bb + int(-2.5 * f))
      false => last
    }
  }

  fn on_hand_end(r: Result) {
    if r.showdown and not r.opp_folded { n = n + r.won % 5 }
    if r.opp_raises > 2 { flag = true }
    bump()
  }
}
"#;

#[test]
fn feature_programs_agree() {
    for (i, src) in [CARDS, NUMBERS].iter().enumerate() {
        differential(src, 10 + i as u64, 5_000, false);
        differential(src, 20 + i as u64, 5_000, true);
    }
}

// -- Random expressions ------------------------------------------------------

fn int_expr(rng: &mut Rng, depth: u32) -> String {
    if depth == 0 || rng.below(4) == 0 {
        return rng
            .pick(&[
                "s.pot",
                "s.to_call",
                "s.stack",
                "0",
                "1",
                "-1",
                "7",
                "9223372036854775807",
                "s.board.len",
                "s.hand.gap",
            ])
            .to_string();
    }
    let d = depth - 1;
    match rng.below(12) {
        0 => format!("({} + {})", int_expr(rng, d), int_expr(rng, d)),
        1 => format!("({} - {})", int_expr(rng, d), int_expr(rng, d)),
        2 => format!("({} * {})", int_expr(rng, d), int_expr(rng, d)),
        3 => format!("({} / {})", int_expr(rng, d), int_expr(rng, d)),
        4 => format!("({} % {})", int_expr(rng, d), int_expr(rng, d)),
        5 => format!("abs({})", int_expr(rng, d)),
        6 => format!("min({}, {})", int_expr(rng, d), int_expr(rng, d)),
        7 => format!("max({}, {})", int_expr(rng, d), int_expr(rng, d)),
        8 => format!("(-{})", int_expr(rng, d)),
        9 => format!("int({})", float_expr(rng, d)),
        10 => "2bb".to_string(),
        _ => format!(
            "(if {} {{ {} }} else {{ {} }})",
            bool_expr(rng, d),
            int_expr(rng, d),
            int_expr(rng, d)
        ),
    }
}

fn float_expr(rng: &mut Rng, depth: u32) -> String {
    if depth == 0 || rng.below(4) == 0 {
        return rng
            .pick(&[
                "0.5",
                "0.0",
                "-0.0",
                "1e300",
                "random()",
                "pot_odds(s)",
                "equity(s.hand, s.board)",
            ])
            .replace("1e300", "100000000000000000000000.0");
    }
    let d = depth - 1;
    match rng.below(9) {
        0 => format!("float({})", int_expr(rng, d)),
        1 => format!("({} + {})", float_expr(rng, d), float_expr(rng, d)),
        2 => format!("({} - {})", float_expr(rng, d), float_expr(rng, d)),
        3 => format!("({} * {})", float_expr(rng, d), float_expr(rng, d)),
        4 => format!("({} / {})", float_expr(rng, d), float_expr(rng, d)),
        5 => format!("min({}, {})", float_expr(rng, d), float_expr(rng, d)),
        6 => format!("max({}, {})", float_expr(rng, d), float_expr(rng, d)),
        7 => format!("abs({})", float_expr(rng, d)),
        _ => format!("(-{})", float_expr(rng, d)),
    }
}

fn bool_expr(rng: &mut Rng, depth: u32) -> String {
    let d = depth.saturating_sub(1);
    match rng.below(6) {
        0 => format!("({} < {})", int_expr(rng, d), int_expr(rng, d)),
        1 => format!("({} == {})", float_expr(rng, d), float_expr(rng, d)),
        2 => format!("({} >= {})", float_expr(rng, d), float_expr(rng, d)),
        3 => format!("(not {})", bool_expr(rng, d)),
        4 => format!("({} and {})", bool_expr(rng, d), bool_expr(rng, d)),
        _ => format!("({} or {})", bool_expr(rng, d), bool_expr(rng, d)),
    }
}

#[test]
fn random_expressions_agree() {
    let mut rng = Rng(2026);
    for case in 0..400 {
        let e = int_expr(&mut rng, 5);
        let src = format!("bot F {{\n  fn act(s: State) -> Action {{\n    Raise({e})\n  }}\n}}\n");
        differential(&src, case, 25, true);
    }
}

#[test]
fn compiled_modules_are_small_and_memoryless() {
    let src = include_str!("../../../examples/tight_aggro.gut");
    let bytes = lang::compile_source(src).unwrap();
    assert!(bytes.len() < 2_048, "{} bytes", bytes.len());
    let engine = Engine::default();
    let module = Module::new(&engine, &bytes[..]).unwrap();
    assert_eq!(
        module
            .exports()
            .filter(|e| e.ty().memory().is_some())
            .count(),
        0
    );
}
