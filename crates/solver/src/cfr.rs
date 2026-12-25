//! Monte Carlo counterfactual regret minimisation (external sampling).
//!
//! Two copies of the strategy play each other. On every deal one player tries
//! all of its actions while the other samples one, and each action's regret
//! records how much better it would have done than the current mix. Playing
//! actions in proportion to positive regret drives the *average* strategy
//! towards a Nash equilibrium.
//!
//! Iterations are weighted linearly, so the poor early strategies fade out of
//! the average.

use crate::tree::{Node, Tree, MAX_ACTIONS};
use poker::rng::Rng;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

/// One deal of the cards, reduced to what the solver needs.
#[derive(Clone, Copy, Debug)]
pub struct Deal {
    /// `buckets[player][round]`: what each player knows about its cards.
    pub buckets: [[u16; 4]; 2],
    /// 1 if player 0 wins the showdown, -1 if player 1 does, 0 for a tie.
    pub winner: i8,
}

/// A betting tree plus a list of equally likely deals.
pub struct Game {
    pub tree: Tree,
    pub deals: Vec<Deal>,
}

/// `f32`s that threads update without locks. A lost update now and then is
/// harmless noise next to the sampling itself.
struct Table(Vec<AtomicU32>);

impl Table {
    fn new(n: usize) -> Table {
        Table((0..n).map(|_| AtomicU32::new(0)).collect())
    }
    #[inline]
    fn get(&self, i: usize) -> f32 {
        f32::from_bits(self.0[i].load(Relaxed))
    }
    #[inline]
    fn add(&self, i: usize, x: f32) {
        self.0[i].store((self.get(i) + x).to_bits(), Relaxed);
    }
}

/// Probabilities for every node, bucket and action, laid out by
/// [`Node::Act::offset`].
#[derive(Clone)]
pub struct Strategy(pub Vec<f32>);

pub struct Solver<'a> {
    game: &'a Game,
    regret: Table,
    total: Table,
    /// When set, this player learns a best response to a fixed strategy.
    target: Option<(usize, &'a Strategy)>,
}

/// Runs `work(0)`, `work(1)`, ... on `threads` threads and collects the
/// results in order. One thread means this one: WebAssembly has no others.
pub fn in_parallel<T: Send>(threads: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    if threads <= 1 {
        return vec![work(0)];
    }
    std::thread::scope(|scope| {
        let work = &work;
        let handles: Vec<_> = (0..threads).map(|t| scope.spawn(move || work(t))).collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("a worker thread panicked"))
            .collect()
    })
}

/// Scales weights to sum to 1; all zeros become equal shares.
pub fn normalise(weights: &mut [f32]) {
    let sum: f32 = weights.iter().sum();
    let n = weights.len() as f32;
    for w in weights.iter_mut() {
        *w = if sum > 0.0 { *w / sum } else { 1.0 / n };
    }
}

fn pick(probs: &[f32], rng: &mut Rng) -> usize {
    let mut x = rng.float() as f32;
    for (a, &p) in probs.iter().enumerate() {
        x -= p;
        if x < 0.0 {
            return a;
        }
    }
    // Rounding can leave a sliver; give it to the likeliest action.
    (0..probs.len())
        .max_by(|&a, &b| probs[a].total_cmp(&probs[b]))
        .unwrap()
}

impl<'a> Solver<'a> {
    pub fn new(game: &'a Game) -> Solver<'a> {
        Solver {
            game,
            regret: Table::new(game.tree.size),
            total: Table::new(game.tree.size),
            target: None,
        }
    }

    /// A solver in which only `player` learns, against a fixed `strategy`.
    pub fn responder(game: &'a Game, player: usize, strategy: &'a Strategy) -> Solver<'a> {
        Solver {
            target: Some((player, strategy)),
            ..Solver::new(game)
        }
    }

    /// Whether training ever reached this row of the tables.
    pub fn visited(&self, row: usize, n: usize) -> bool {
        (row..row + n).any(|i| self.regret.get(i) != 0.0)
    }

    /// Runs `iters` deals, split over `threads`. With one thread the result
    /// depends only on `seed`.
    pub fn train(&self, iters: u64, threads: usize, seed: u64) {
        const CHUNK: u64 = 1024;
        let next = AtomicU64::new(0);
        in_parallel(threads, |t| {
            let mut rng = Rng::new(seed ^ (t as u64).wrapping_mul(0xA076_1D64_78BD_642F));
            loop {
                let start = next.fetch_add(CHUNK, Relaxed);
                if start >= iters {
                    break;
                }
                for i in start..(start + CHUNK).min(iters) {
                    let weight = (i + 1) as f32 / iters as f32;
                    let d = rng.below(self.game.deals.len() as u64) as usize;
                    for player in 0..2 {
                        if self.target.is_none_or(|(p, _)| p == player) {
                            self.walk(0, player, &self.game.deals[d], weight, &mut rng);
                        }
                    }
                }
            }
        });
    }

    /// The value of node `id` to the learning player `me`.
    fn walk(&self, id: u32, me: usize, deal: &Deal, weight: f32, rng: &mut Rng) -> f32 {
        let (player, round, children, offset) = match &self.game.tree.nodes[id as usize] {
            Node::Act {
                player,
                round,
                children,
                offset,
                ..
            } => (*player, *round, children, *offset),
            leaf => return payoff(leaf, me, deal),
        };
        let n = children.len();
        let row = offset + deal.buckets[player][round] as usize * n;
        let mut probs = [0.0f32; MAX_ACTIONS];
        let probs = &mut probs[..n];
        match self.target {
            Some((p, fixed)) if p != player => probs.copy_from_slice(&fixed.0[row..row + n]),
            _ => {
                for (a, p) in probs.iter_mut().enumerate() {
                    *p = self.regret.get(row + a).max(0.0);
                }
                normalise(probs);
            }
        }

        if player != me {
            if self.target.is_none() {
                for (a, &p) in probs.iter().enumerate() {
                    self.total.add(row + a, weight * p);
                }
            }
            return self.walk(children[pick(probs, rng)], me, deal, weight, rng);
        }

        let mut values = [0.0f32; MAX_ACTIONS];
        let mut mean = 0.0;
        for a in 0..n {
            values[a] = self.walk(children[a], me, deal, weight, rng);
            mean += probs[a] * values[a];
        }
        for (a, v) in values[..n].iter().enumerate() {
            self.regret.add(row + a, weight * (v - mean));
        }
        mean
    }

    /// The average strategy, which is what converges to equilibrium.
    pub fn average(&self) -> Strategy {
        self.per_row(|_| (), &self.total)
    }

    /// The action with the most regret everywhere: a learned best response.
    pub fn greedy(&self) -> Strategy {
        self.per_row(
            |row| {
                let best = (0..row.len())
                    .max_by(|&a, &b| row[a].total_cmp(&row[b]))
                    .unwrap();
                for (a, x) in row.iter_mut().enumerate() {
                    *x = (a == best) as u8 as f32;
                }
            },
            &self.regret,
        )
    }

    fn per_row(&self, f: impl Fn(&mut [f32]), table: &Table) -> Strategy {
        let mut out: Vec<f32> = (0..self.game.tree.size).map(|i| table.get(i)).collect();
        self.game.tree.for_rows(|_, _, row| {
            f(&mut out[row.clone()]);
            normalise(&mut out[row]);
        });
        Strategy(out)
    }
}

fn payoff(leaf: &Node, me: usize, deal: &Deal) -> f32 {
    match leaf {
        Node::Fold { winner, amount } if *winner == me => *amount,
        Node::Fold { amount, .. } => -amount,
        Node::Showdown { amount } if me == 0 => deal.winner as f32 * amount,
        Node::Showdown { amount } => -(deal.winner as f32) * amount,
        Node::Act { .. } => unreachable!("not a leaf"),
    }
}

/// Player 0's expected winnings per hand when `s[0]` plays `s[1]`.
pub fn value(game: &Game, s: [&Strategy; 2]) -> f64 {
    fn go(game: &Game, s: [&Strategy; 2], id: u32, deal: &Deal) -> f64 {
        match &game.tree.nodes[id as usize] {
            Node::Act {
                player,
                round,
                children,
                offset,
                ..
            } => {
                let row = offset + deal.buckets[*player][*round] as usize * children.len();
                let mut sum = 0.0;
                for (a, &c) in children.iter().enumerate() {
                    let p = s[*player].0[row + a] as f64;
                    if p > 0.0 {
                        sum += p * go(game, s, c, deal);
                    }
                }
                sum
            }
            leaf => payoff(leaf, 0, deal) as f64,
        }
    }
    let sum: f64 = game.deals.iter().map(|d| go(game, s, 0, d)).sum();
    sum / game.deals.len() as f64
}

/// Winnings per hand of the best possible opponent of `s` playing as `me`,
/// found by walking the whole game.
///
/// Exact only if `game.deals` lists every deal and a player's bucket in each
/// round implies its earlier ones, as in Kuhn and Leduc.
pub fn best_response(game: &Game, s: &Strategy, me: usize) -> f64 {
    // `reach` pairs each deal still possible with the chance the opponent's
    // strategy gets here.
    fn go(game: &Game, s: &Strategy, me: usize, id: u32, reach: &[(usize, f64)]) -> f64 {
        match &game.tree.nodes[id as usize] {
            Node::Act {
                player,
                round,
                children,
                ..
            } if *player == me => {
                // Choose separately for each hand we could be holding.
                let mut sum = 0.0;
                for b in 0..game.tree.buckets[*round] {
                    let mine: Vec<_> = reach
                        .iter()
                        .copied()
                        .filter(|(d, _)| game.deals[*d].buckets[me][*round] as usize == b)
                        .collect();
                    if !mine.is_empty() {
                        sum += children
                            .iter()
                            .map(|&c| go(game, s, me, c, &mine))
                            .fold(f64::NEG_INFINITY, f64::max);
                    }
                }
                sum
            }
            Node::Act {
                player,
                round,
                children,
                offset,
                ..
            } => {
                let n = children.len();
                let mut sum = 0.0;
                for (a, &c) in children.iter().enumerate() {
                    let next: Vec<_> = reach
                        .iter()
                        .map(|&(d, w)| {
                            let b = game.deals[d].buckets[*player][*round] as usize;
                            (d, w * s.0[offset + b * n + a] as f64)
                        })
                        .filter(|&(_, w)| w > 0.0)
                        .collect();
                    sum += go(game, s, me, c, &next);
                }
                sum
            }
            leaf => reach
                .iter()
                .map(|&(d, w)| w * payoff(leaf, me, &game.deals[d]) as f64)
                .sum(),
        }
    }
    let w = 1.0 / game.deals.len() as f64;
    let all: Vec<_> = (0..game.deals.len()).map(|d| (d, w)).collect();
    go(game, s, me, 0, &all)
}

/// How much a perfect opponent wins per hand, averaged over both seats.
/// Zero means `s` is a Nash equilibrium.
pub fn exploitability(game: &Game, s: &Strategy) -> f64 {
    (best_response(game, s, 0) + best_response(game, s, 1)) / 2.0
}
