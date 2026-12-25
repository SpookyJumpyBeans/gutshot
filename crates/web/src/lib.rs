//! The compiler and the poker engine, built for the browser playground.
//!
//! Build with `cargo build --release -p gutshot-web --target
//! wasm32-unknown-unknown`. The module has a plain C-style interface, so the
//! page needs no generated glue code:
//!
//! - Strings go in through [`alloc`]: the page writes UTF-8 into the
//!   returned buffer and passes pointer and length.
//! - Results come back in one output buffer, read with [`out_ptr`] and
//!   [`out_len`] after each call. It holds either a compiled bot module or
//!   JSON.
//!
//! Compiled bots are separate Wasm modules that the page instantiates. While
//! a match runs, the engine reaches them through two imports, `bot_act` and
//! `bot_hand_end`, which name the bot by slot (0 or 1). The bots' own
//! `equity` and `random` imports come back into this module through the
//! [`equity`] and [`random`] exports, so the engine's equity code and seeded
//! generators are used, exactly as in the `arena` command.

use lang::diag::{render_all, Diagnostic};
use lang::rt;
use poker::bots;
use poker::cards::Card;
use poker::equity::{equity as mc_equity, DEFAULT_SAMPLES};
use poker::game::{Action, Bot, Config, HandResult, Street, View};
use poker::matchup::play_match_observed;
use poker::rng::Rng;
use solver::bot::CfrBot;
use solver::exploit::{Budget, Lab};
use std::cell::RefCell;
use std::fmt::Write;

/// The example bots, compiled from source in the page.
pub const EXAMPLES: [(&str, &str); 8] = [
    (
        "tight_aggro",
        include_str!("../../../examples/tight_aggro.gut"),
    ),
    ("exploiter", include_str!("../../../examples/exploiter.gut")),
    ("push_fold", include_str!("../../../examples/push_fold.gut")),
    ("lag", include_str!("../../../examples/lag.gut")),
    ("balanced", include_str!("../../../examples/balanced.gut")),
    (
        "value_bettor",
        include_str!("../../../examples/value_bettor.gut"),
    ),
    ("profiler", include_str!("../../../examples/profiler.gut")),
    ("trapper", include_str!("../../../examples/trapper.gut")),
];

/// How many hands of each match are reported in full.
const SAMPLE_HANDS: usize = 12;

thread_local! {
    static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// The generators behind each slot's `equity` and `random` imports.
    static HOST: RefCell<[Rng; 2]> = RefCell::new([Rng::new(0), Rng::new(0)]);
}

fn set_out(bytes: Vec<u8>) {
    OUT.with(|o| *o.borrow_mut() = bytes);
}

/// Reserves `len` bytes for the page to write into.
#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// Frees a buffer from [`alloc`].
///
/// # Safety
/// `ptr` and `len` must come from one earlier call to [`alloc`].
#[no_mangle]
pub unsafe extern "C" fn dealloc(ptr: *mut u8, len: usize) {
    drop(Vec::from_raw_parts(ptr, 0, len));
}

#[no_mangle]
pub extern "C" fn out_ptr() -> *const u8 {
    OUT.with(|o| o.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn out_len() -> usize {
    OUT.with(|o| o.borrow().len())
}

/// # Safety
/// `ptr` and `len` must describe a live buffer of UTF-8 text.
unsafe fn input<'a>(ptr: *const u8, len: usize) -> &'a str {
    std::str::from_utf8(std::slice::from_raw_parts(ptr, len)).unwrap_or("")
}

/// Compiles Gutshot source. Returns 1 and leaves the module in the output
/// buffer on success; returns 0 and leaves the errors, as JSON, on failure.
///
/// # Safety
/// `ptr` and `len` must describe a live buffer of UTF-8 text.
#[no_mangle]
pub unsafe extern "C" fn compile(ptr: *const u8, len: usize) -> i32 {
    let src = input(ptr, len);
    match lang::compile_source(src) {
        Ok(bytes) => {
            set_out(bytes);
            1
        }
        Err(diags) => {
            set_out(diagnostics_json(&diags, src).into_bytes());
            0
        }
    }
}

/// The errors as JSON. Positions are UTF-16 offsets, the unit JavaScript
/// strings are indexed in.
pub fn diagnostics_json(diags: &[Diagnostic], src: &str) -> String {
    let utf16 = |byte: u32| {
        let byte = (byte as usize).min(src.len());
        src.get(..byte).map_or(0, |s| s.encode_utf16().count())
    };
    let items: Vec<String> = diags
        .iter()
        .map(|d| {
            let line = src[..(d.span.start as usize).min(src.len())]
                .matches('\n')
                .count()
                + 1;
            format!(
                r#"{{"start":{},"end":{},"line":{},"message":{},"label":{}}}"#,
                utf16(d.span.start),
                utf16(d.span.end),
                line,
                json_str(&d.message),
                json_str(&d.label),
            )
        })
        .collect();
    format!(
        r#"{{"errors":[{}],"report":{}}}"#,
        items.join(","),
        json_str(&render_all(diags, src, "bot.gut"))
    )
}

/// Lists the built-in bots and the examples, as JSON.
#[no_mangle]
pub extern "C" fn catalog() {
    let builtins: Vec<String> = bots::NAMES
        .iter()
        .chain(&["cfr"])
        .map(|n| json_str(n))
        .collect();
    let examples: Vec<String> = EXAMPLES
        .iter()
        .map(|(n, s)| format!(r#"{{"name":{},"source":{}}}"#, json_str(n), json_str(s)))
        .collect();
    set_out(
        format!(
            r#"{{"builtins":[{}],"examples":[{}],"big_blind":{}}}"#,
            builtins.join(","),
            examples.join(","),
            Config::default().big_blind
        )
        .into_bytes(),
    );
}

/// The `equity` import of the compiled bot in `slot`.
#[no_mangle]
pub extern "C" fn equity(slot: i32, hand: i32, board: i64) -> f64 {
    let hole = [Card(rt::hand_a(hand) as u8), Card(rt::hand_b(hand) as u8)];
    let cards: Vec<Card> = rt::unpack_board(board).into_iter().map(Card).collect();
    HOST.with(|h| {
        mc_equity(
            hole,
            &cards,
            DEFAULT_SAMPLES,
            &mut h.borrow_mut()[slot_index(slot)],
        )
    })
}

/// The `random` import of the compiled bot in `slot`.
#[no_mangle]
pub extern "C" fn random(slot: i32) -> f64 {
    HOST.with(|h| h.borrow_mut()[slot_index(slot)].float())
}

fn slot_index(slot: i32) -> usize {
    (slot & 1) as usize
}

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "env")]
extern "C" {
    #[allow(clippy::too_many_arguments)]
    fn bot_act(
        slot: i32,
        hand: i32,
        board: i64,
        street: i32,
        pot: i64,
        to_call: i64,
        stack: i64,
        opp_stack: i64,
        min_raise: i64,
        max_raise: i64,
        button: i32,
        big_blind: i64,
        opp_raises: i64,
    ) -> i64;
    fn bot_hand_end(slot: i32, won: i64, showdown: i32, opp_raises: i64, opp_folded: i32);
    /// Replaces the bot in `slot` with a fresh copy that remembers nothing.
    fn bot_reset(slot: i32);
    /// Reports the share of a [`score`] call that is done.
    fn score_progress(done: f64);
}

// Off the web there is no page to call into; these keep the crate building
// (and its other functions testable) on the host.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
unsafe fn bot_act(
    _: i32,
    _: i32,
    _: i64,
    _: i32,
    _: i64,
    _: i64,
    _: i64,
    _: i64,
    _: i64,
    _: i64,
    _: i32,
    _: i64,
    _: i64,
) -> i64 {
    rt::FOLD
}
#[cfg(not(target_arch = "wasm32"))]
unsafe fn bot_hand_end(_: i32, _: i64, _: i32, _: i64, _: i32) {}
#[cfg(not(target_arch = "wasm32"))]
unsafe fn bot_reset(_: i32) {}
#[cfg(not(target_arch = "wasm32"))]
unsafe fn score_progress(_: f64) {}

/// A compiled bot living in the page.
struct PageBot {
    slot: i32,
}

impl Bot for PageBot {
    fn name(&self) -> &str {
        "page"
    }

    fn act(&mut self, v: &View) -> Action {
        let board: Vec<u8> = v.board.iter().map(|c| c.0).collect();
        let street = match v.street {
            Street::Preflop => 0,
            Street::Flop => 1,
            Street::Turn => 2,
            Street::River => 3,
        };
        let action = unsafe {
            bot_act(
                self.slot,
                rt::pack_hand(v.hole[0].0, v.hole[1].0),
                rt::pack_board(&board),
                street,
                v.pot as i64,
                v.to_call as i64,
                v.stack as i64,
                v.opp_stack as i64,
                v.min_raise as i64,
                v.max_raise as i64,
                v.button as i32,
                v.big_blind as i64,
                v.opp_raises as i64,
            )
        };
        match rt::decode_action(action) {
            rt::Decoded::Fold => Action::Fold,
            rt::Decoded::Call => Action::Call,
            rt::Decoded::Raise(x) => Action::Raise(x.clamp(0, u32::MAX as i64) as u32),
        }
    }

    fn hand_end(&mut self, seat: usize, r: &HandResult) {
        let opp = 1 - seat;
        unsafe {
            bot_hand_end(
                self.slot,
                r.delta[seat],
                r.showdown as i32,
                r.raises[opp] as i64,
                (r.folded == Some(opp)) as i32,
            )
        }
    }
}

/// A bot named by the page: an index into the catalog's built-ins (0 and up)
/// or a compiled bot's slot (-1 for slot 0, -2 for slot 1).
fn make(id: i32, seed: u64) -> Option<Box<dyn Bot>> {
    if id < 0 {
        let slot = -id - 1;
        HOST.with(|h| h.borrow_mut()[slot_index(slot)] = Rng::new(seed));
        Some(Box::new(PageBot { slot }))
    } else if id as usize == bots::NAMES.len() {
        Some(Box::new(CfrBot::new(seed)))
    } else {
        bots::by_name(bots::NAMES.get(id as usize)?, seed)
    }
}

/// Plays a duplicate match between bots `a` and `b` (see [`make`]) and
/// leaves the result, from `a`'s point of view, as JSON. Seeds are derived
/// as in the `arena` command, so the same match there gives the same result.
/// Returns 0 if a bot id is unknown.
#[no_mangle]
pub extern "C" fn play(a: i32, b: i32, deals: u32, seed: u32) -> i32 {
    let seed = seed as u64;
    let (Some(mut ba), Some(mut bb)) = (make(a, seed ^ 0xA), make(b, seed ^ 0xB)) else {
        return 0;
    };
    let mut samples = Vec::new();
    let stats = play_match_observed(
        &Config::default(),
        ba.as_mut(),
        bb.as_mut(),
        deals as u64,
        seed,
        |a_seat, r| {
            if samples.len() < SAMPLE_HANDS {
                samples.push(hand_json(a_seat, r));
            }
        },
    );
    set_out(
        format!(
            r#"{{"net":{},"hands":{},"bb100":{},"ci95":{},"showdowns":{},"samples":[{}]}}"#,
            stats.net,
            stats.hands(),
            json_f64(stats.bb_per_100()),
            json_f64(stats.ci95()),
            stats.showdowns,
            samples.join(",")
        )
        .into_bytes(),
    );
    1
}

/// Scores how beatable bot `id` (see [`make`]) is and leaves the result as
/// JSON. The numbers match `arena exploit --quick` for the same seed.
/// Returns 0 if the bot id is unknown.
#[no_mangle]
pub extern "C" fn score(id: i32, seed: u32) -> i32 {
    let seed = seed as u64;
    if make(id, 0).is_none() {
        return 0;
    }
    unsafe { score_progress(0.0) };
    let lab = Lab::new(Budget::quick(), seed);
    let fresh = |seed| {
        if id < 0 {
            unsafe { bot_reset(-id - 1) };
        }
        make(id, seed).expect("checked above")
    };
    let s = lab.score(&fresh, seed, |done| unsafe { score_progress(done) });
    set_out(
        format!(
            r#"{{"bb100":{},"ci95":{},"hands":{}}}"#,
            json_f64(s.stats.bb_per_100()),
            json_f64(s.stats.ci95()),
            s.stats.hands()
        )
        .into_bytes(),
    );
    1
}

fn hand_json(a_seat: usize, r: &HandResult) -> String {
    let cards = |cs: &[Card]| {
        let v: Vec<String> = cs.iter().map(|c| format!("\"{c}\"")).collect();
        format!("[{}]", v.join(","))
    };
    let mut events = String::new();
    for (i, e) in r.history.iter().enumerate() {
        let (kind, amount) = match e.action {
            Action::Fold => ("fold", 0),
            Action::Check => ("check", 0),
            Action::Call => ("call", 0),
            Action::Raise(x) => ("raise", x),
        };
        let street = Street::ALL.iter().position(|s| *s == e.street).unwrap_or(0);
        if i > 0 {
            events.push(',');
        }
        let _ = write!(
            events,
            r#"{{"seat":{},"street":{street},"action":"{kind}","amount":{amount}}}"#,
            e.seat
        );
    }
    format!(
        r#"{{"a_seat":{a_seat},"hole":[{},{}],"board":{},"events":[{events}],"delta":{},"showdown":{},"folded":{}}}"#,
        cards(&r.hole[0]),
        cards(&r.hole[1]),
        cards(&r.board[..r.board_shown]),
        r.delta[a_seat],
        r.showdown,
        r.folded.map_or("null".to_string(), |s| s.to_string()),
    )
}

fn json_f64(x: f64) -> String {
    if x.is_finite() {
        format!("{x}")
    } else {
        "null".to_string()
    }
}

/// A JSON string literal.
pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out_string() -> String {
        OUT.with(|o| String::from_utf8(o.borrow().clone()).unwrap())
    }

    #[test]
    fn json_strings_are_escaped() {
        assert_eq!(json_str("a\"b\\c\nd\u{1}"), r#""a\"b\\c\nd\u0001""#);
    }

    #[test]
    fn examples_compile_to_wasm() {
        for (_, src) in EXAMPLES {
            assert_eq!(unsafe { compile(src.as_ptr(), src.len()) }, 1);
            assert!(OUT.with(|o| o.borrow().starts_with(b"\0asm")));
        }
    }

    #[test]
    fn errors_report_utf16_positions() {
        // "é" is two bytes in UTF-8 but one UTF-16 unit.
        let src = "// é\nbot B {\n  fn act(s: State) -> Action { 1 }\n}\n";
        assert_eq!(unsafe { compile(src.as_ptr(), src.len()) }, 0);
        let json = out_string();
        let offset = src.find('1').unwrap() - 1;
        assert!(json.contains(&format!(r#""start":{offset},"#)), "{json}");
        assert!(json.contains(r#""line":3"#), "{json}");
        assert!(json.contains(r#""report":"error"#), "{json}");
    }

    #[test]
    fn builtin_match_reports_stats_and_sample_hands() {
        assert_eq!(play(3, 0, 200, 1), 1);
        let json = out_string();
        assert!(
            json.starts_with(r#"{"net":"#) && json.contains(r#""hands":400"#),
            "{json}"
        );
        assert_eq!(json.matches(r#""a_seat""#).count(), SAMPLE_HANDS);
        assert_eq!(play(99, 0, 1, 1), 0);
    }
}
