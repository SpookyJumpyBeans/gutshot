//! Runtime semantics shared by every way of running a bot.
//!
//! These functions define the value encodings of SPEC.md §7.1 and the
//! arithmetic rules of §7.2. The reference interpreter calls them directly,
//! the code generator emits the same operations as Wasm instructions, and the
//! arena uses them to pack game state into arguments. Keeping them in one
//! place is what lets the differential tests demand bit-for-bit agreement.

/// Street names in encoding order.
pub const STREETS: [&str; 4] = ["Preflop", "Flop", "Turn", "River"];
/// Suit names in encoding order (matches the engine's `c d h s`).
pub const SUITS: [&str; 4] = ["Clubs", "Diamonds", "Hearts", "Spades"];
/// Rank names in encoding order: `Two` is 0, `A` is 12.
pub const RANKS: [&str; 13] = [
    "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten", "J", "Q", "K", "A",
];

pub const FOLD: i64 = 0;
pub const CALL: i64 = 1;
const RAISE_TAG: i64 = 2;

/// The encoded value of a named constant, and whether it is an `Action`
/// (`i64`) rather than an `i32` enum.
pub fn constant(name: &str) -> Option<(i64, bool)> {
    match name {
        "Fold" => return Some((FOLD, true)),
        "Call" => return Some((CALL, true)),
        _ => {}
    }
    [&STREETS[..], &SUITS[..], &RANKS[..]]
        .iter()
        .find_map(|names| names.iter().position(|n| *n == name))
        .map(|i| (i as i64, false))
}

// -- Actions -----------------------------------------------------------------

pub fn raise(amount: i64) -> i64 {
    amount.wrapping_shl(2) | RAISE_TAG
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decoded {
    Fold,
    Call,
    Raise(i64),
}

pub fn decode_action(v: i64) -> Decoded {
    match v & 3 {
        0 => Decoded::Fold,
        2 => Decoded::Raise(v >> 2),
        _ => Decoded::Call,
    }
}

pub fn is_raise(v: i64) -> bool {
    v & 3 == RAISE_TAG
}

pub fn raise_amount(v: i64) -> i64 {
    v >> 2
}

// -- Cards, hands and boards -------------------------------------------------

pub fn card_rank(c: i32) -> i32 {
    c >> 2
}

pub fn card_suit(c: i32) -> i32 {
    c & 3
}

pub fn pack_hand(a: u8, b: u8) -> i32 {
    a as i32 | (b as i32) << 8
}

pub fn hand_a(h: i32) -> i32 {
    h & 0xFF
}

pub fn hand_b(h: i32) -> i32 {
    (h >> 8) & 0xFF
}

pub fn hand_high(h: i32) -> i32 {
    card_rank(hand_a(h)).max(card_rank(hand_b(h)))
}

pub fn hand_low(h: i32) -> i32 {
    card_rank(hand_a(h)).min(card_rank(hand_b(h)))
}

pub fn hand_is_pair(h: i32) -> bool {
    card_rank(hand_a(h)) == card_rank(hand_b(h))
}

pub fn hand_suited(h: i32) -> bool {
    card_suit(hand_a(h)) == card_suit(hand_b(h))
}

pub fn hand_gap(h: i32) -> i64 {
    (hand_high(h) - hand_low(h)) as i64
}

pub fn pack_board(cards: &[u8]) -> i64 {
    assert!(cards.len() <= 5);
    cards
        .iter()
        .enumerate()
        .fold(cards.len() as i64, |acc, (i, &c)| {
            acc | (c as i64) << (3 + 6 * i)
        })
}

pub fn board_len(b: i64) -> i64 {
    b & 7
}

/// Card `i` of the board. The type checker guarantees `0 <= i < 5`.
pub fn board_get(b: i64, i: i64) -> i32 {
    ((b >> (3 + 6 * i)) & 63) as i32
}

pub fn unpack_board(b: i64) -> Vec<u8> {
    (0..board_len(b)).map(|i| board_get(b, i) as u8).collect()
}

// -- Arithmetic ----------------------------------------------------------------

/// Integer division that never traps: `x / 0` is 0 and `MIN / -1` wraps.
pub fn int_div(a: i64, b: i64) -> i64 {
    if b == 0 {
        0
    } else {
        a.wrapping_div(b)
    }
}

/// Integer remainder that never traps: `x % 0` and `x % -1` are 0.
pub fn int_rem(a: i64, b: i64) -> i64 {
    if b == 0 {
        0
    } else {
        a.wrapping_rem(b)
    }
}

/// `f64.min` as WebAssembly defines it: NaN if either side is NaN, and
/// `-0.0` is smaller than `+0.0`. (Rust's `f64::min` differs on both.)
pub fn fmin(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == b {
        if a.is_sign_negative() {
            a
        } else {
            b
        }
    } else {
        a.min(b)
    }
}

/// `f64.max` as WebAssembly defines it.
pub fn fmax(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == b {
        if a.is_sign_negative() {
            b
        } else {
            a
        }
    } else {
        a.max(b)
    }
}

/// `int(x)`: truncate toward zero, saturating, with NaN as 0. This is
/// exactly Rust's `as` cast and Wasm's `i64.trunc_sat_f64_s`.
pub fn trunc_sat(x: f64) -> i64 {
    x as i64
}

/// The chip value of a big-blind literal such as `2.5bb`.
pub fn bb_chips(x: f64, big_blind: i64) -> i64 {
    trunc_sat(x * big_blind as f64)
}

/// `to_call / (pot + to_call)`, or 0 when checking is free.
pub fn pot_odds(pot: i64, to_call: i64) -> f64 {
    if to_call == 0 {
        0.0
    } else {
        to_call as f64 / pot.wrapping_add(to_call) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_the_spec() {
        assert_eq!(constant("Preflop"), Some((0, false)));
        assert_eq!(constant("Spades"), Some((3, false)));
        assert_eq!(constant("A"), Some((12, false)));
        assert_eq!(constant("Q"), Some((10, false)));
        assert_eq!(constant("Call"), Some((CALL, true)));
        assert_eq!(constant("Raise"), None);
    }

    #[test]
    fn actions_round_trip() {
        for amt in [0, 1, 300, 10_000, -5] {
            assert_eq!(decode_action(raise(amt)), Decoded::Raise(amt));
        }
        assert_eq!(decode_action(FOLD), Decoded::Fold);
        assert_eq!(decode_action(CALL), Decoded::Call);
    }

    #[test]
    fn hands_and_boards() {
        // Ac = 12*4+0 = 48, Kc = 44.
        let h = pack_hand(48, 44);
        assert_eq!((hand_a(h), hand_b(h)), (48, 44));
        assert_eq!((hand_high(h), hand_low(h), hand_gap(h)), (12, 11, 1));
        assert!(hand_suited(h) && !hand_is_pair(h));

        let b = pack_board(&[0, 51, 17]);
        assert_eq!(board_len(b), 3);
        assert_eq!(unpack_board(b), [0, 51, 17]);
        assert_eq!(pack_board(&[]), 0);
        assert_eq!(
            unpack_board(pack_board(&[1, 2, 3, 4, 50])),
            [1, 2, 3, 4, 50]
        );
    }

    #[test]
    fn arithmetic_never_traps() {
        assert_eq!(int_div(7, 0), 0);
        assert_eq!(int_div(i64::MIN, -1), i64::MIN);
        assert_eq!(int_div(-7, 2), -3);
        assert_eq!(int_rem(7, 0), 0);
        assert_eq!(int_rem(i64::MIN, -1), 0);
        assert_eq!(trunc_sat(f64::NAN), 0);
        assert_eq!(trunc_sat(1e300), i64::MAX);
        assert_eq!(trunc_sat(-2.9), -2);
        assert_eq!(bb_chips(2.5, 100), 250);
    }

    #[test]
    fn float_min_max_follow_wasm() {
        assert!(fmin(f64::NAN, 1.0).is_nan());
        assert!(fmax(1.0, f64::NAN).is_nan());
        assert!(fmin(0.0, -0.0).is_sign_negative());
        assert!(fmin(-0.0, 0.0).is_sign_negative());
        assert!(fmax(-0.0, 0.0).is_sign_positive());
        assert_eq!(fmin(1.0, 2.0), 1.0);
        assert_eq!(fmax(1.0, 2.0), 2.0);
    }
}
