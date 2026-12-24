//! Kuhn and Leduc poker: games small enough to check the solver exactly.

use crate::cfr::{Deal, Game};
use crate::tree::{Rules, Tree};

/// Kuhn poker: three cards, a one-chip ante and at most one one-chip bet.
/// Its value to the first player is known to be exactly -1/18.
pub fn kuhn() -> Game {
    let tree = Tree::new(&Rules {
        stack: 2,
        paid: [1, 1],
        bet: [0, 0],
        min_raise: 1,
        first: vec![0],
        buckets: vec![3],
        raises: |s| vec![s.all_in()],
    });
    let mut deals = vec![];
    for a in 0..3u16 {
        for b in (0..3).filter(|&b| b != a) {
            deals.push(Deal {
                buckets: [[a, 0, 0, 0], [b, 0, 0, 0]],
                winner: if a > b { 1 } else { -1 },
            });
        }
    }
    Game { tree, deals }
}

/// Leduc poker: six cards (two each of three ranks), one shared card, two
/// rounds of betting with bets of 2 then 4 and at most two raises a round.
pub fn leduc() -> Game {
    let tree = Tree::new(&Rules {
        stack: 13,
        paid: [1, 1],
        bet: [0, 0],
        min_raise: 2,
        first: vec![0, 0],
        // Round two: own rank and shared rank together.
        buckets: vec![3, 9],
        raises: |s| {
            if s.raises < 2 {
                vec![s.bet[1 - s.player] + if s.round == 0 { 2 } else { 4 }]
            } else {
                vec![]
            }
        },
    });
    let mut deals = vec![];
    for a in 0..6u16 {
        for b in (0..6).filter(|&b| b != a) {
            for c in (0..6).filter(|&c| c != a && c != b) {
                let (a, b, c) = (a / 2, b / 2, c / 2);
                // A pair beats any high card.
                let strength = |x: u16| if x == c { 10 } else { x };
                deals.push(Deal {
                    buckets: [[a, a * 3 + c, 0, 0], [b, b * 3 + c, 0, 0]],
                    winner: match strength(a).cmp(&strength(b)) {
                        std::cmp::Ordering::Greater => 1,
                        std::cmp::Ordering::Less => -1,
                        std::cmp::Ordering::Equal => 0,
                    },
                });
            }
        }
    }
    Game { tree, deals }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cfr::{best_response, exploitability, value, Solver, Strategy};

    fn solve(game: &Game, iters: u64) -> Strategy {
        let solver = Solver::new(game);
        solver.train(iters, 1, 7);
        solver.average()
    }

    #[test]
    fn trees_have_the_known_shape() {
        // Kuhn has 12 information sets; Leduc has 288.
        let infosets = |g: &Game| {
            g.tree
                .nodes
                .iter()
                .map(|n| match n {
                    crate::tree::Node::Act { round, .. } => g.tree.buckets[*round],
                    _ => 0,
                })
                .sum::<usize>()
        };
        assert_eq!(infosets(&kuhn()), 12);
        assert_eq!(infosets(&leduc()), 288);
    }

    #[test]
    fn kuhn_reaches_equilibrium() {
        let g = kuhn();
        let s = solve(&g, 1_000_000);
        assert!((value(&g, [&s, &s]) + 1.0 / 18.0).abs() < 0.005);
        let e = exploitability(&g, &s);
        assert!((0.0..0.005).contains(&e), "exploitability {e}");
    }

    #[test]
    fn leduc_reaches_equilibrium() {
        // The published value to the first player is about -0.0856.
        let g = leduc();
        let s = solve(&g, 1_000_000);
        let v = value(&g, [&s, &s]);
        assert!((v + 0.0856).abs() < 0.01, "value {v}");
        let e = exploitability(&g, &s);
        assert!((0.0..0.03).contains(&e), "exploitability {e}");
    }

    #[test]
    fn learned_response_approaches_the_exact_one() {
        // The learned best response is how hold'em is measured, so check it
        // where the true answer can be computed.
        let g = leduc();
        let uniform = solve(&g, 0);
        for me in 0..2 {
            let r = Solver::responder(&g, me, &uniform);
            r.train(300_000, 1, 3);
            let r = r.greedy();
            let learned = if me == 0 {
                value(&g, [&r, &uniform])
            } else {
                -value(&g, [&uniform, &r])
            };
            let exact = best_response(&g, &uniform, me);
            assert!(learned <= exact + 1e-6 && learned > exact - 0.05);
        }
    }
}
