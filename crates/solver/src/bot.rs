//! The trained strategy as a bot, and the file it is stored in.
//!
//! Real opponents bet amounts the solver never considered, so the bot follows
//! the hand along the simplified tree and treats each unknown size as one of
//! its two neighbours, picked at random ("pseudo-harmonic mapping",
//! Ganzfried and Sandholm, 2013).

use crate::cfr::{normalise, Strategy};
use crate::holdem::{bucket, tree};
use crate::tree::{Move, Node, Tree};
use poker::bots::pot_odds;
use poker::equity::{equity, DEFAULT_SAMPLES};
use poker::game::{Action, Bot, Config, Event, HandResult, Street, View};
use poker::rng::Rng;
use std::sync::Arc;

/// The strategy `solve holdem` trained, as probabilities.
pub fn trained(tree: &Tree) -> Strategy {
    let mut s = unpack(include_bytes!("../strategy.bin"), tree.size)
        .expect("the built-in strategy matches the tree");
    tree.for_rows(|_, _, row| normalise(&mut s.0[row]));
    s
}

const MAGIC: &[u8; 4] = b"GCFR";

/// Four bits per probability. Anything under 1 in 30 becomes zero, which
/// also clears out the noise left by sampling.
pub fn pack(s: &Strategy) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend((s.0.len() as u32).to_le_bytes());
    let nibble = |p: f32| (p * 15.0).round() as u8;
    out.extend(
        s.0.chunks(2)
            .map(|c| nibble(c[0]) | nibble(c.get(1).copied().unwrap_or(0.0)) << 4),
    );
    out
}

/// Reads [`pack`]'s format. The entries are relative weights.
pub fn unpack(bytes: &[u8], size: usize) -> Result<Strategy, String> {
    let body = bytes
        .strip_prefix(MAGIC)
        .and_then(|b| b.strip_prefix(&(size as u32).to_le_bytes()))
        .filter(|b| b.len() == size.div_ceil(2))
        .ok_or("strategy file does not match the betting tree: run `solve holdem` again")?;
    let mut out: Vec<f32> = body
        .iter()
        .flat_map(|b| [(b & 15) as f32, (b >> 4) as f32])
        .collect();
    out.truncate(size);
    Ok(Strategy(out))
}

/// Plays the strategy `solve holdem` trained.
pub struct CfrBot {
    tree: Arc<Tree>,
    strategy: Arc<Strategy>,
    rng: Rng,
    /// Where the hand is in the tree; `None` once it has left it.
    node: Option<u32>,
    /// Events of this hand already followed.
    seen: usize,
    /// Chips put in so far: this street, and over the whole hand.
    bet: [u32; 2],
    paid: [u32; 2],
    street: Street,
    /// This street's bucket, worked out once.
    bucket: Option<usize>,
    /// What the opponent did this hand: tree node and action.
    opp_moves: Vec<(u32, usize)>,
}

impl CfrBot {
    pub fn new(seed: u64) -> CfrBot {
        let tree = Arc::new(tree());
        let strategy = trained(&tree);
        CfrBot::with(tree, Arc::new(strategy), seed)
    }

    pub fn with(tree: Arc<Tree>, strategy: Arc<Strategy>, seed: u64) -> CfrBot {
        let mut bot = CfrBot {
            tree,
            strategy,
            rng: Rng::new(seed),
            node: None,
            seen: 0,
            bet: [0; 2],
            paid: [0; 2],
            street: Street::Preflop,
            bucket: None,
            opp_moves: vec![],
        };
        bot.reset();
        bot
    }

    fn reset(&mut self) {
        let cfg = Config::default();
        self.node = Some(0);
        self.seen = 0;
        self.bet = [cfg.small_blind, cfg.big_blind];
        self.paid = self.bet;
        self.street = Street::Preflop;
        self.bucket = None;
        self.opp_moves.clear();
    }

    /// The opponent's moves this hand, including those after our last
    /// decision. Call before [`Bot::hand_end`].
    pub fn opponent_moves(&mut self, seat: usize, r: &HandResult) -> &[(u32, usize)] {
        self.catch_up(seat, &r.history);
        &self.opp_moves
    }

    /// Follows everything that happened since the last decision.
    fn catch_up(&mut self, seat: usize, history: &[Event]) {
        for e in &history[self.seen..] {
            self.enter(e.street);
            let (p, o) = (e.seat, 1 - e.seat);
            let to = match e.action {
                Action::Fold => self.bet[p],
                Action::Check | Action::Call => self.bet[o].max(self.bet[p]),
                Action::Raise(to) => to,
            };
            // Our own moves were followed when we made them.
            if p != seat {
                let called = 2 * self.paid[o];
                let frac = to.saturating_sub(self.bet[o]) as f32 / called as f32;
                let left = Config::default().stack - (self.paid[p] + to - self.bet[p]);
                let tree = self.tree.clone();
                self.node = self.node.and_then(|n| {
                    let Node::Act {
                        player,
                        moves,
                        children,
                        ..
                    } = &tree.nodes[n as usize]
                    else {
                        return None;
                    };
                    let a = match e.action {
                        _ if *player != p => None,
                        Action::Raise(_) => self.match_raise(moves, frac, left == 0),
                        Action::Fold => moves.iter().position(|m| *m == Move::Fold),
                        _ => moves.iter().position(|m| *m == Move::Call),
                    }?;
                    self.opp_moves.push((n, a));
                    Some(children[a])
                });
            }
            self.paid[p] += to - self.bet[p];
            self.bet[p] = to;
        }
        self.seen = history.len();
    }

    fn enter(&mut self, street: Street) {
        if street != self.street {
            self.street = street;
            self.bet = [0; 2];
            self.bucket = None;
        }
    }

    /// The tree's raise that stands in for one of `x` times the pot.
    fn match_raise(&mut self, moves: &[Move], x: f32, all_in: bool) -> Option<usize> {
        let sizes: Vec<(f32, usize)> = moves
            .iter()
            .enumerate()
            .filter_map(|(a, m)| match m {
                Move::Raise { frac, .. } => Some((*frac, a)),
                _ => None,
            })
            .collect();
        let last = *sizes.last()?;
        if all_in || x >= last.0 {
            return Some(last.1);
        }
        let above = sizes.iter().position(|s| s.0 > x)?;
        if above == 0 {
            return Some(sizes[0].1);
        }
        let ((a, small), (b, big)) = (sizes[above - 1], sizes[above]);
        let p_small = (b - x) * (1.0 + a) / ((b - a) * (1.0 + x));
        Some(if (self.rng.float() as f32) < p_small {
            small
        } else {
            big
        })
    }

    fn tree_move(&mut self, v: &View) -> Option<Action> {
        let Node::Act {
            player,
            round,
            moves,
            children,
            offset,
        } = &self.tree.nodes[self.node? as usize]
        else {
            return None;
        };
        if *player != v.seat || *round != v.street as usize {
            return None;
        }
        let b = match self.bucket {
            Some(b) => b,
            None => bucket(v.hole, v.board, v.street, &mut self.rng),
        };
        self.bucket = Some(b);
        let row = offset + b * moves.len();
        let weights = &self.strategy.0[row..row + moves.len()];
        let mut x = self.rng.float() as f32 * weights.iter().sum::<f32>();
        let mut choice = moves.iter().position(|m| *m == Move::Call)?;
        for (a, w) in weights.iter().enumerate() {
            if x < *w {
                choice = a;
                break;
            }
            x -= w;
        }
        self.node = Some(children[choice]);
        Some(match moves[choice] {
            Move::Fold => Action::Fold,
            Move::Call => Action::Call,
            Move::Raise { all_in: true, .. } => Action::Raise(v.max_raise),
            Move::Raise { frac, .. } => {
                let called = (v.pot + v.to_call) as f32;
                Action::Raise(v.opp_committed + (frac * called) as u32)
            }
        })
    }

    /// For hands the tree has finished but the table has not, such as when a
    /// huge bet was treated as all in and called.
    fn off_tree(&mut self, v: &View) -> Action {
        let eq = equity(v.hole, v.board, DEFAULT_SAMPLES, &mut self.rng);
        if eq > 0.75 {
            Action::Raise(v.max_raise)
        } else if eq > pot_odds(v) + 0.05 {
            Action::Call
        } else {
            Action::Fold
        }
    }
}

impl Bot for CfrBot {
    fn name(&self) -> &str {
        "cfr"
    }

    fn act(&mut self, v: &View) -> Action {
        if v.history.len() < self.seen {
            self.reset();
        }
        self.catch_up(v.seat, v.history);
        self.enter(v.street);
        match self.tree_move(v) {
            Some(a) => a,
            None => {
                self.node = None;
                self.off_tree(v)
            }
        }
    }

    fn hand_end(&mut self, _: usize, _: &HandResult) {
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cfr::Solver;
    use crate::holdem;
    use poker::bots::{by_name, NAMES};
    use poker::matchup::play_match;

    #[test]
    fn strategies_survive_packing() {
        let s = Strategy(vec![1.0, 0.0, 0.2, 0.8, 0.01, 0.99, 1.0]);
        let back = unpack(&pack(&s), 7).unwrap();
        assert_eq!(back.0, [15.0, 0.0, 3.0, 12.0, 0.0, 15.0, 15.0]);
        assert!(unpack(&pack(&s), 8).is_err());
        assert!(unpack(b"junk", 7).is_err());
    }

    #[test]
    fn mirror_match_never_leaves_the_tree() {
        /// Fails the test if the bot has to improvise.
        struct Strict(CfrBot);
        impl Bot for Strict {
            fn name(&self) -> &str {
                "strict"
            }
            fn act(&mut self, v: &View) -> Action {
                let a = self.0.act(v);
                assert!(self.0.node.is_some(), "left the tree: {v:?}");
                a
            }
            fn hand_end(&mut self, seat: usize, r: &HandResult) {
                self.0.hand_end(seat, r);
            }
        }
        // An untrained strategy tries everything.
        let bot = |seed| {
            let game = holdem::game(1, 1, 1);
            let s = Solver::new(&game).average();
            Strict(CfrBot::with(Arc::new(game.tree), Arc::new(s), seed))
        };
        play_match(&Config::default(), &mut bot(1), &mut bot(2), 1_000, 3);
    }

    #[test]
    fn beats_every_built_in_bot() {
        for name in NAMES {
            let mut opp = by_name(name, 5).unwrap();
            let s = play_match(
                &Config::default(),
                &mut CfrBot::new(1),
                opp.as_mut(),
                3_000,
                9,
            );
            assert!(
                s.bb_per_100() > s.ci95(),
                "{name}: {} ± {}",
                s.bb_per_100(),
                s.ci95()
            );
        }
    }
}
