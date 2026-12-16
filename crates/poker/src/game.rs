//! A single hand of heads-up No-Limit Hold'em.
//!
//! Seat 0 is the button: it posts the small blind, acts first preflop and
//! last on every later street. Stacks reset every hand.
//!
//! Bots cannot make illegal moves: [`normalize`] turns whatever a bot returns
//! into the closest legal action (see SPEC.md §6).

use crate::cards::{Card, Deck};
use crate::eval::evaluate;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Fold,
    Check,
    Call,
    /// Raise so this street's total bet is this many chips.
    Raise(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Street {
    Preflop,
    Flop,
    Turn,
    River,
}

impl Street {
    pub const ALL: [Street; 4] = [Street::Preflop, Street::Flop, Street::Turn, Street::River];

    pub fn board_len(self) -> usize {
        match self {
            Street::Preflop => 0,
            Street::Flop => 3,
            Street::Turn => 4,
            Street::River => 5,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub small_blind: u32,
    pub big_blind: u32,
    pub stack: u32,
}

impl Default for Config {
    /// 50/100 blinds, 100 big blinds deep.
    fn default() -> Self {
        Config {
            small_blind: 50,
            big_blind: 100,
            stack: 10_000,
        }
    }
}

/// One action that happened, after normalisation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub seat: usize,
    pub street: Street,
    pub action: Action,
}

/// Everything a bot may see when deciding.
#[derive(Debug)]
pub struct View<'a> {
    pub seat: usize,
    pub hole: [Card; 2],
    pub board: &'a [Card],
    pub street: Street,
    /// All chips in the middle, including this street's bets.
    pub pot: u32,
    /// Chips needed to call (capped at my stack). 0 means checking is free.
    pub to_call: u32,
    pub stack: u32,
    pub opp_stack: u32,
    /// My bet on this street so far.
    pub committed: u32,
    pub opp_committed: u32,
    /// Smallest legal raise-to amount (equal to `max_raise` if short).
    pub min_raise: u32,
    /// Largest legal raise-to amount (all-in).
    pub max_raise: u32,
    pub button: bool,
    pub big_blind: u32,
    pub opp_raises: u32,
    pub history: &'a [Event],
}

#[derive(Clone, Debug)]
pub struct HandResult {
    /// Net chips won by each seat. Always sums to zero.
    pub delta: [i64; 2],
    pub showdown: bool,
    /// Seat that folded, if any.
    pub folded: Option<usize>,
    pub hole: [[Card; 2]; 2],
    pub board: [Card; 5],
    /// Board cards actually dealt before the hand ended.
    pub board_shown: usize,
    pub raises: [u32; 2],
    pub history: Vec<Event>,
}

pub trait Bot {
    fn name(&self) -> &str;
    fn act(&mut self, view: &View) -> Action;
    /// Called after every hand. `seat` is the seat this bot played.
    fn hand_end(&mut self, _seat: usize, _result: &HandResult) {}
}

/// Maps any requested action to the closest legal one.
pub fn normalize(
    a: Action,
    to_call: u32,
    min_raise: u32,
    max_raise: u32,
    can_raise: bool,
) -> Action {
    let passive = if to_call == 0 {
        Action::Check
    } else {
        Action::Call
    };
    match a {
        Action::Fold if to_call == 0 => Action::Check,
        Action::Fold => Action::Fold,
        Action::Check | Action::Call => passive,
        Action::Raise(_) if !can_raise => passive,
        Action::Raise(x) => Action::Raise(x.clamp(min_raise, max_raise)),
    }
}

struct Chips {
    stack: [u32; 2],
    /// Bets on the current street.
    committed: [u32; 2],
    /// Bets over the whole hand.
    contributed: [u32; 2],
}

impl Chips {
    fn pay(&mut self, seat: usize, amount: u32) {
        let amount = amount.min(self.stack[seat]);
        self.stack[seat] -= amount;
        self.committed[seat] += amount;
        self.contributed[seat] += amount;
    }
}

/// Plays one hand. `bots[0]` is on the button.
pub fn play_hand(cfg: &Config, bots: [&mut dyn Bot; 2], deck: &mut Deck) -> HandResult {
    let mut bots = bots;
    let hole = [[deck.deal(), deck.deal()], [deck.deal(), deck.deal()]];
    let board: [Card; 5] = std::array::from_fn(|_| deck.deal());

    let mut raises = [0u32; 2];
    let mut history = Vec::with_capacity(16);

    let mut chips = Chips {
        stack: [cfg.stack; 2],
        committed: [0; 2],
        contributed: [0; 2],
    };
    chips.pay(0, cfg.small_blind);
    chips.pay(1, cfg.big_blind);

    for street in Street::ALL {
        let board_shown = street.board_len();
        if street != Street::Preflop {
            chips.committed = [0, 0];
        }
        let mut last_raise = cfg.big_blind;
        let mut acted = [false; 2];
        let mut p = if street == Street::Preflop { 0 } else { 1 };

        loop {
            let o = 1 - p;
            if acted[p] && acted[o] && chips.committed[p] == chips.committed[o] {
                break;
            }
            if chips.stack[p] == 0 {
                // All-in: nothing to decide.
                acted[p] = true;
                if chips.stack[o] == 0 || (acted[o] && chips.committed[o] >= chips.committed[p]) {
                    break;
                }
                p = o;
                continue;
            }
            if chips.stack[o] == 0 && chips.committed[p] >= chips.committed[o] {
                break;
            }

            let to_call = chips.committed[o]
                .saturating_sub(chips.committed[p])
                .min(chips.stack[p]);
            let max_raise = chips.committed[p] + chips.stack[p];
            let min_raise = (chips.committed[o] + last_raise).min(max_raise);
            let can_raise = chips.stack[o] > 0 && max_raise > chips.committed[o];
            let pot = chips.contributed[0] + chips.contributed[1];

            let view = View {
                seat: p,
                hole: hole[p],
                board: &board[..board_shown],
                street,
                pot,
                to_call,
                stack: chips.stack[p],
                opp_stack: chips.stack[o],
                committed: chips.committed[p],
                opp_committed: chips.committed[o],
                min_raise,
                max_raise,
                button: p == 0,
                big_blind: cfg.big_blind,
                opp_raises: raises[o],
                history: &history,
            };
            let action = normalize(bots[p].act(&view), to_call, min_raise, max_raise, can_raise);
            history.push(Event {
                seat: p,
                street,
                action,
            });

            match action {
                Action::Fold => {
                    return finish(
                        o,
                        &chips.contributed,
                        false,
                        Some(p),
                        hole,
                        board,
                        board_shown,
                        raises,
                        history,
                        &mut bots,
                    );
                }
                Action::Check => {}
                Action::Call => chips.pay(p, to_call),
                Action::Raise(to) => {
                    let increment = to - chips.committed[o];
                    if increment >= last_raise {
                        last_raise = increment;
                    }
                    chips.pay(p, to - chips.committed[p]);
                    raises[p] += 1;
                    acted = [false; 2];
                }
            }
            acted[p] = true;
            p = o;
        }
    }

    // Showdown.
    let r0 = evaluate(&[
        hole[0][0], hole[0][1], board[0], board[1], board[2], board[3], board[4],
    ]);
    let r1 = evaluate(&[
        hole[1][0], hole[1][1], board[0], board[1], board[2], board[3], board[4],
    ]);
    let winner = match r0.cmp(&r1) {
        std::cmp::Ordering::Greater => 0,
        std::cmp::Ordering::Less => 1,
        std::cmp::Ordering::Equal => 2, // split
    };
    finish(
        winner,
        &chips.contributed,
        true,
        None,
        hole,
        board,
        5,
        raises,
        history,
        &mut bots,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish(
    winner: usize,
    contributed: &[u32; 2],
    showdown: bool,
    folded: Option<usize>,
    hole: [[Card; 2]; 2],
    board: [Card; 5],
    board_shown: usize,
    raises: [u32; 2],
    history: Vec<Event>,
    bots: &mut [&mut dyn Bot; 2],
) -> HandResult {
    // Only the matched part of the bets is at stake; any excess is returned.
    let at_stake = contributed[0].min(contributed[1]) as i64;
    let delta = match winner {
        0 => [at_stake, -at_stake],
        1 => [-at_stake, at_stake],
        _ => [0, 0],
    };
    let result = HandResult {
        delta,
        showdown,
        folded,
        hole,
        board,
        board_shown,
        raises,
        history,
    };
    bots[0].hand_end(0, &result);
    bots[1].hand_end(1, &result);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::Rng;

    /// Plays a fixed script of actions, then checks.
    struct Script(Vec<Action>, usize);
    impl Bot for Script {
        fn name(&self) -> &str {
            "script"
        }
        fn act(&mut self, _: &View) -> Action {
            let a = self.0.get(self.1).copied().unwrap_or(Action::Check);
            self.1 += 1;
            a
        }
    }

    fn play(a: Vec<Action>, b: Vec<Action>) -> HandResult {
        let mut deck = Deck::shuffled(&mut Rng::new(3));
        let (mut x, mut y) = (Script(a, 0), Script(b, 0));
        play_hand(&Config::default(), [&mut x, &mut y], &mut deck)
    }

    #[test]
    fn button_folds_preflop_loses_small_blind() {
        let r = play(vec![Action::Fold], vec![]);
        assert_eq!(r.delta, [-50, 50]);
        assert_eq!(r.folded, Some(0));
    }

    #[test]
    fn big_blind_gets_option_after_limp() {
        let r = play(vec![Action::Call, Action::Fold], vec![Action::Raise(300)]);
        // Button limps, BB raises to 300, button folds: button loses 100.
        assert_eq!(r.delta, [-100, 100]);
        assert_eq!(r.history.len(), 3);
    }

    #[test]
    fn small_raise_is_clamped_to_min_raise() {
        let r = play(
            vec![Action::Raise(101), Action::Fold],
            vec![Action::Raise(0)],
        );
        assert_eq!(r.history[0].action, Action::Raise(200));
        // Min re-raise is to 200 + 100 = 300.
        assert_eq!(r.history[1].action, Action::Raise(300));
        assert_eq!(r.delta, [-200, 200]);
    }

    #[test]
    fn all_in_and_call_runs_out_the_board() {
        let r = play(vec![Action::Raise(u32::MAX)], vec![Action::Call]);
        assert!(r.showdown);
        assert_eq!(r.history.len(), 2);
        assert!(r.delta[0].abs() == 10_000 || r.delta[0] == 0);
    }

    #[test]
    fn fold_with_nothing_to_call_is_a_check() {
        let r = play(vec![Action::Call], vec![Action::Fold]);
        assert_eq!(r.history[1].action, Action::Check);
    }

    #[test]
    fn chips_are_conserved_with_random_bots() {
        struct Rand(Rng);
        impl Bot for Rand {
            fn name(&self) -> &str {
                "rand"
            }
            fn act(&mut self, v: &View) -> Action {
                match self.0.below(4) {
                    0 => Action::Fold,
                    1 => Action::Call,
                    _ => Action::Raise(v.min_raise + self.0.below(2000) as u32),
                }
            }
        }
        let mut rng = Rng::new(99);
        let (mut a, mut b) = (Rand(rng.fork()), Rand(rng.fork()));
        for _ in 0..20_000 {
            let mut deck = Deck::shuffled(&mut rng);
            let r = play_hand(&Config::default(), [&mut a, &mut b], &mut deck);
            assert_eq!(r.delta[0] + r.delta[1], 0);
            assert!(r.delta[0].abs() <= 10_000);
            // Nobody acts twice in a row on the same street.
            for w in r.history.windows(2) {
                assert!(
                    w[0].seat != w[1].seat || w[0].street != w[1].street,
                    "{:?}",
                    r.history
                );
            }
        }
    }
}
