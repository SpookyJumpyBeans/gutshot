//! Hand evaluation for 5 to 7 cards.
//!
//! The result is a single `u32` where a larger value is a stronger hand, so
//! showdowns are a plain integer comparison. Layout:
//!
//! ```text
//! bits 20..24  category (0 = high card … 8 = straight flush)
//! bits  0..20  up to five 4-bit ranks, most significant first (tie-breakers)
//! ```

use crate::cards::Card;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct HandRank(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Category {
    HighCard = 0,
    Pair,
    TwoPair,
    Trips,
    Straight,
    Flush,
    FullHouse,
    Quads,
    StraightFlush,
}

impl HandRank {
    pub fn category(self) -> Category {
        use Category::*;
        match self.0 >> 20 {
            0 => HighCard,
            1 => Pair,
            2 => TwoPair,
            3 => Trips,
            4 => Straight,
            5 => Flush,
            6 => FullHouse,
            7 => Quads,
            _ => StraightFlush,
        }
    }
}

#[inline]
fn pack(cat: Category, ranks: &[u8]) -> HandRank {
    let mut v = (cat as u32) << 20;
    for (i, &r) in ranks.iter().take(5).enumerate() {
        v |= (r as u32) << (16 - 4 * i);
    }
    HandRank(v)
}

/// Highest card of a straight contained in `mask` (bit `r` set = rank `r`
/// present), treating the ace as low for the wheel (A-2-3-4-5).
#[inline]
fn straight_high(mask: u16) -> Option<u8> {
    // Add a "low ace" bit below the deuce: shift ranks up by one.
    let m = ((mask as u32) << 1) | ((mask as u32 >> 12) & 1);
    let runs = m & (m >> 1) & (m >> 2) & (m >> 3) & (m >> 4);
    if runs == 0 {
        None
    } else {
        // Bit k of `runs` means ranks k-1 .. k+3 (in shifted space) present,
        // so the high card is rank k + 3.
        Some((31 - runs.leading_zeros()) as u8 + 3)
    }
}

/// Top `n` ranks of a mask, highest first.
#[inline]
fn top_ranks(mut mask: u16, n: usize, out: &mut [u8; 5]) -> usize {
    let mut k = 0;
    while mask != 0 && k < n {
        let r = 15 - mask.leading_zeros() as u8;
        out[k] = r;
        k += 1;
        mask &= !(1 << r);
    }
    k
}

/// Evaluates the best five-card hand from 5–7 cards.
pub fn evaluate(cards: &[Card]) -> HandRank {
    debug_assert!((5..=7).contains(&cards.len()));
    let mut suit_mask = [0u16; 4];
    let mut counts = [0u8; 13];
    for &c in cards {
        suit_mask[c.suit() as usize] |= 1 << c.rank();
        counts[c.rank() as usize] += 1;
    }
    let all = suit_mask[0] | suit_mask[1] | suit_mask[2] | suit_mask[3];

    // Flushes and straight flushes.
    for &sm in &suit_mask {
        if sm.count_ones() >= 5 {
            if let Some(h) = straight_high(sm) {
                return pack(Category::StraightFlush, &[h]);
            }
            let mut r = [0u8; 5];
            top_ranks(sm, 5, &mut r);
            return pack(Category::Flush, &r);
        }
    }

    // Group ranks by multiplicity, highest rank first.
    let (mut quads, mut trips, mut pairs) = (0u16, 0u16, 0u16);
    for (r, &n) in counts.iter().enumerate() {
        match n {
            4 => quads |= 1 << r,
            3 => trips |= 1 << r,
            2 => pairs |= 1 << r,
            _ => {}
        }
    }

    let hi = |m: u16| 15 - m.leading_zeros() as u8;

    if quads != 0 {
        let q = hi(quads);
        let kicker = hi(all & !(1 << q));
        return pack(Category::Quads, &[q, kicker]);
    }
    if trips != 0 {
        let t = hi(trips);
        // Second trips counts as a pair for a full house.
        let rest = (trips & !(1 << t)) | pairs;
        if rest != 0 {
            return pack(Category::FullHouse, &[t, hi(rest)]);
        }
    }
    if let Some(h) = straight_high(all) {
        return pack(Category::Straight, &[h]);
    }
    if trips != 0 {
        let t = hi(trips);
        let mut k = [0u8; 5];
        top_ranks(all & !(1 << t), 2, &mut k);
        return pack(Category::Trips, &[t, k[0], k[1]]);
    }
    if pairs.count_ones() >= 2 {
        let p1 = hi(pairs);
        let p2 = hi(pairs & !(1 << p1));
        let kicker = hi(all & !(1 << p1) & !(1 << p2));
        return pack(Category::TwoPair, &[p1, p2, kicker]);
    }
    if pairs != 0 {
        let p = hi(pairs);
        let mut k = [0u8; 5];
        top_ranks(all & !(1 << p), 3, &mut k);
        return pack(Category::Pair, &[p, k[0], k[1], k[2]]);
    }
    let mut r = [0u8; 5];
    top_ranks(all, 5, &mut r);
    pack(Category::HighCard, &r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::parse_cards;

    fn ev(s: &str) -> HandRank {
        evaluate(&parse_cards(s).unwrap())
    }

    #[test]
    fn categories() {
        use Category::*;
        let cases = [
            ("As Ks Qs Js Ts 2d 3c", StraightFlush),
            ("Ah 2h 3h 4h 5h Kd Kc", StraightFlush),
            ("9c 9d 9h 9s 2d 3c 4h", Quads),
            ("Kc Kd Kh 2s 2d 3c 4h", FullHouse),
            ("Kc Kd Kh 2s 2d 2c 4h", FullHouse),
            ("Ac 9c 7c 4c 2c Kd Qh", Flush),
            ("Tc Jd Qh Ks Ad 2c 2h", Straight),
            ("Ac 2d 3h 4s 5d Kc Kh", Straight),
            ("7c 7d 7h 2s 9d Kc 4h", Trips),
            ("7c 7d 9h 9s 2d Kc 4h", TwoPair),
            ("7c 7d 9h Js 2d Kc 4h", Pair),
            ("7c 3d 9h Js 2d Kc 4h", HighCard),
        ];
        for (hand, cat) in cases {
            assert_eq!(ev(hand).category(), cat, "{hand}");
        }
    }

    #[test]
    fn orderings() {
        // Wheel is the lowest straight.
        assert!(ev("Ac 2d 3h 4s 5d") < ev("2c 3d 4h 5s 6d"));
        // Kicker decides.
        assert!(ev("Ac Ad Kh 7s 2d") > ev("Ac Ad Qh 7s 2d"));
        // Two pair: third pair on board does not play as kicker if lower.
        assert!(ev("Kc Kd 9h 9s 3d 3c Ah") > ev("Kc Kd 9h 9s 3d 3c Qh"));
        // Higher full house wins.
        assert!(ev("Qc Qd Qh 2s 2d") > ev("Jc Jd Jh As Ad"));
        // Flush beats straight.
        assert!(ev("2c 4c 6c 8c Tc") > ev("Tc Jd Qh Ks Ad"));
        // Identical best five = tie (7-card board plays).
        assert_eq!(ev("As Ks Qs Js Ts 2d 3c"), ev("As Ks Qs Js Ts 4h 5h"));
    }

    #[test]
    fn exhaustive_five_card_category_counts() {
        // Known counts over all C(52,5) = 2,598,960 hands.
        let mut counts = [0u32; 9];
        let mut c = [Card(0); 5];
        for a in 0..52u8 {
            for b in a + 1..52 {
                for d in b + 1..52 {
                    for e in d + 1..52 {
                        for f in e + 1..52 {
                            c[0] = Card(a);
                            c[1] = Card(b);
                            c[2] = Card(d);
                            c[3] = Card(e);
                            c[4] = Card(f);
                            counts[evaluate(&c).category() as usize] += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(
            counts,
            [1_302_540, 1_098_240, 123_552, 54_912, 10_200, 5_108, 3_744, 624, 40]
        );
    }
}
