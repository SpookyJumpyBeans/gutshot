//! Reference bots written in plain Rust.
//!
//! They exist to test the engine before the Gutshot compiler exists, and later
//! serve as fixed opponents in the playground. `TightAggro` is the same
//! strategy as the example in SPEC.md, so the compiled version can be checked
//! against it hand for hand.

use crate::equity::{equity, DEFAULT_SAMPLES};
use crate::game::{Action, Bot, Street, View};
use crate::rng::Rng;

/// Never folds, never raises.
pub struct CallingStation;

impl Bot for CallingStation {
    fn name(&self) -> &str {
        "calling-station"
    }
    fn act(&mut self, _: &View) -> Action {
        Action::Call
    }
}

/// Picks fold / call / raise uniformly at random.
pub struct RandomBot(pub Rng);

impl Bot for RandomBot {
    fn name(&self) -> &str {
        "random"
    }
    fn act(&mut self, v: &View) -> Action {
        match self.0.below(3) {
            0 => Action::Fold,
            1 => Action::Call,
            _ => Action::Raise(v.min_raise + self.0.below(v.pot as u64 + 1) as u32),
        }
    }
}

/// Raises a pot-sized bet every time it can.
pub struct Maniac;

impl Bot for Maniac {
    fn name(&self) -> &str {
        "maniac"
    }
    fn act(&mut self, v: &View) -> Action {
        Action::Raise(v.opp_committed + v.pot + v.to_call)
    }
}

/// Plays strong starting hands, then bets when equity beats the price.
pub struct TightAggro {
    pub rng: Rng,
}

impl TightAggro {
    pub fn new(seed: u64) -> TightAggro {
        TightAggro {
            rng: Rng::new(seed),
        }
    }
}

impl Bot for TightAggro {
    fn name(&self) -> &str {
        "tight-aggro"
    }
    fn act(&mut self, v: &View) -> Action {
        let (a, b) = (v.hole[0], v.hole[1]);
        let high = a.rank().max(b.rank());
        let is_pair = a.rank() == b.rank();
        match v.street {
            Street::Preflop => {
                // Rank 10 = queen.
                if is_pair || high >= 10 {
                    Action::Raise(3 * v.big_blind)
                } else {
                    Action::Fold
                }
            }
            _ => {
                let eq = equity(v.hole, v.board, DEFAULT_SAMPLES, &mut self.rng);
                let pot_odds = pot_odds(v);
                if eq > pot_odds + 0.1 {
                    Action::Raise(v.pot / 2)
                } else if eq > pot_odds {
                    Action::Call
                } else {
                    Action::Fold
                }
            }
        }
    }
}

/// `to_call / (pot + to_call)`: the equity needed to break even on a call.
pub fn pot_odds(v: &View) -> f64 {
    if v.to_call == 0 {
        0.0
    } else {
        v.to_call as f64 / (v.pot + v.to_call) as f64
    }
}

/// Names accepted by [`by_name`].
pub const NAMES: &[&str] = &["calling-station", "random", "maniac", "tight-aggro"];

/// Builds a reference bot by name.
pub fn by_name(name: &str, seed: u64) -> Option<Box<dyn Bot>> {
    Some(match name {
        "calling-station" => Box::new(CallingStation),
        "random" => Box::new(RandomBot(Rng::new(seed))),
        "maniac" => Box::new(Maniac),
        "tight-aggro" => Box::new(TightAggro::new(seed)),
        _ => return None,
    })
}
