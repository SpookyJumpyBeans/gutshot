//! Head-to-head matches using duplicate deals.
//!
//! Each deal is played twice from an identical deck: first with bot A on the
//! button, then with bot B on the button (so B gets the exact cards A had).
//! Card luck largely cancels, which shrinks the number of hands needed for a
//! statistically clear result.

use crate::cards::Deck;
use crate::game::{play_hand, Bot, Config, HandResult};
use crate::rng::Rng;

#[derive(Clone, Debug, Default)]
pub struct MatchStats {
    pub deals: u64,
    /// Net chips for bot A.
    pub net: i64,
    sum_sq: f64,
    pub showdowns: u64,
    pub big_blind: u32,
}

impl MatchStats {
    pub fn hands(&self) -> u64 {
        self.deals * 2
    }

    /// Bot A's win rate in big blinds per 100 hands.
    pub fn bb_per_100(&self) -> f64 {
        if self.deals == 0 {
            return 0.0;
        }
        self.net as f64 / self.big_blind as f64 / self.hands() as f64 * 100.0
    }

    /// Half-width of the 95% confidence interval on [`bb_per_100`], computed
    /// from the variance of per-deal (two-hand) results.
    pub fn ci95(&self) -> f64 {
        if self.deals < 2 {
            return f64::INFINITY;
        }
        let n = self.deals as f64;
        let mean = self.net as f64 / n;
        let var = (self.sum_sq - n * mean * mean) / (n - 1.0);
        let se_per_deal = (var / n).sqrt();
        // A deal is two hands; convert chips/deal to bb/100 hands.
        1.96 * se_per_deal / self.big_blind as f64 * 50.0
    }

    /// Adds the deals of another match between the same bots.
    pub fn merge(&mut self, other: &MatchStats) {
        self.deals += other.deals;
        self.net += other.net;
        self.sum_sq += other.sum_sq;
        self.showdowns += other.showdowns;
        self.big_blind = other.big_blind;
    }

    fn record(&mut self, deal_net: i64, showdowns: u64) {
        self.deals += 1;
        self.net += deal_net;
        self.sum_sq += (deal_net as f64) * (deal_net as f64);
        self.showdowns += showdowns;
    }
}

/// Plays `deals` duplicate deals (2 × `deals` hands) between `a` and `b`.
pub fn play_match(
    cfg: &Config,
    a: &mut dyn Bot,
    b: &mut dyn Bot,
    deals: u64,
    seed: u64,
) -> MatchStats {
    play_match_observed(cfg, a, b, deals, seed, |_, _| {})
}

/// [`play_match`], calling `observe(a_seat, result)` after every hand, where
/// `a_seat` is the seat bot A sat in.
pub fn play_match_observed(
    cfg: &Config,
    a: &mut dyn Bot,
    b: &mut dyn Bot,
    deals: u64,
    seed: u64,
    mut observe: impl FnMut(usize, &HandResult),
) -> MatchStats {
    let mut rng = Rng::new(seed);
    let mut stats = MatchStats {
        big_blind: cfg.big_blind,
        ..Default::default()
    };
    for _ in 0..deals {
        let deck = Deck::shuffled(&mut rng);
        let first = play_hand(cfg, [&mut *a, &mut *b], &mut deck.clone());
        let second = play_hand(cfg, [&mut *b, &mut *a], &mut deck.clone());
        observe(0, &first);
        observe(1, &second);
        stats.record(
            first.delta[0] + second.delta[1],
            first.showdown as u64 + second.showdown as u64,
        );
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::{CallingStation, Maniac};

    #[test]
    fn identical_deterministic_bots_tie_exactly() {
        // Duplicate dealing makes a mirror match a perfect zero.
        let s = play_match(
            &Config::default(),
            &mut CallingStation,
            &mut CallingStation,
            2_000,
            1,
        );
        assert_eq!(s.net, 0);
        let s = play_match(&Config::default(), &mut Maniac, &mut Maniac, 2_000, 1);
        assert_eq!(s.net, 0);
    }

    #[test]
    fn same_seed_same_result() {
        let r1 = play_match(
            &Config::default(),
            &mut Maniac,
            &mut CallingStation,
            500,
            42,
        );
        let r2 = play_match(
            &Config::default(),
            &mut Maniac,
            &mut CallingStation,
            500,
            42,
        );
        assert_eq!(r1.net, r2.net);
    }
}
