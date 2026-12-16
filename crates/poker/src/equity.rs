//! Monte Carlo equity: the probability that a hand beats a uniformly random
//! opponent hand once the board is complete. Ties count as half a win.
//!
//! This backs the `equity(hand, board)` built-in of the Gutshot language.

use crate::cards::Card;
use crate::eval::evaluate;
use crate::rng::Rng;

pub const DEFAULT_SAMPLES: u32 = 300;

/// Estimates equity of `hole` against one random hand, given `board`
/// (0–5 cards), using `samples` random run-outs.
pub fn equity(hole: [Card; 2], board: &[Card], samples: u32, rng: &mut Rng) -> f64 {
    debug_assert!(board.len() <= 5);
    let mut used = 0u64;
    for &c in hole.iter().chain(board) {
        used |= 1 << c.0;
    }

    let mut mine = [Card(0); 7];
    let mut theirs = [Card(0); 7];
    mine[..2].copy_from_slice(&hole);
    mine[2..2 + board.len()].copy_from_slice(board);
    theirs[2..2 + board.len()].copy_from_slice(board);

    let need = 5 - board.len();
    let mut score = 0u32; // in half-wins
    for _ in 0..samples {
        let mut taken = used;
        let mut draw = || loop {
            let c = rng.below(52) as u8;
            if taken & (1 << c) == 0 {
                taken |= 1 << c;
                return Card(c);
            }
        };
        theirs[0] = draw();
        theirs[1] = draw();
        for i in 0..need {
            let c = draw();
            mine[2 + board.len() + i] = c;
            theirs[2 + board.len() + i] = c;
        }
        let (a, b) = (evaluate(&mine), evaluate(&theirs));
        score += if a > b {
            2
        } else if a == b {
            1
        } else {
            0
        };
    }
    score as f64 / (2 * samples) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::parse_cards;

    fn eq(hole: &str, board: &str) -> f64 {
        let h = parse_cards(hole).unwrap();
        let b = parse_cards(board).unwrap();
        equity([h[0], h[1]], &b, 20_000, &mut Rng::new(1))
    }

    #[test]
    fn preflop_reference_values() {
        // Published values vs one random hand: AA ~85.2%, 72o ~34.6%.
        assert!((eq("As Ah", "") - 0.852).abs() < 0.01);
        assert!((eq("7c 2d", "") - 0.346).abs() < 0.01);
    }

    #[test]
    fn nuts_on_river_always_wins() {
        assert_eq!(eq("As Ks", "Qs Js Ts 2d 3c"), 1.0);
    }
}
