//! Heads-up No-Limit Hold'em, shrunk to a size that can be solved.
//!
//! The real game has about 10^160 decision points. Two simplifications bring
//! it down to something that trains in minutes:
//!
//! - **Bets** are limited to a few fractions of the pot, plus all in.
//! - **Cards** are grouped into buckets of similar hands: all 169 starting
//!   hands, then on the flop and turn a grid of how strong the hand is now by
//!   how strong it will be at the end (which tells a flush draw from a weak
//!   pair), and on the river its strength alone.

use crate::cfr::{Deal, Game};
use crate::tree::{Rules, Spot, Tree};
use poker::cards::{Card, Deck};
use poker::eval::{evaluate, HandRank};
use poker::game::{Config, Street};
use poker::rng::Rng;

const END_BINS: usize = 15;
const NOW_BINS: usize = 5;
const RIVER_BINS: usize = 40;
pub const BUCKETS: [usize; 4] = [169, END_BINS * NOW_BINS, END_BINS * NOW_BINS, RIVER_BINS];

/// Random run-outs used to place a flop or turn hand in a bucket.
const SAMPLES: u32 = 250;

pub fn tree() -> Tree {
    let cfg = Config::default();
    let blinds = [cfg.small_blind, cfg.big_blind];
    Tree::new(&Rules {
        stack: cfg.stack,
        paid: blinds,
        bet: blinds,
        min_raise: cfg.big_blind,
        first: vec![0, 1, 1, 1],
        buckets: BUCKETS.to_vec(),
        raises,
    })
}

/// The bet sizes the solver may use.
fn raises(s: &Spot) -> Vec<u32> {
    let sizes: &[f32] = match (s.round, s.raises) {
        (0, 0..=2) => &[0.75],
        (0, _) => &[],
        (_, 0) => &[0.33, 0.75],
        (_, 1) => &[0.75],
        _ => &[],
    };
    let opp = s.bet[1 - s.player];
    let mut out = vec![];
    for f in sizes {
        let to = opp + ((f * s.called_pot() as f32) as u32).max(s.last_raise);
        // A bet that leaves little behind might as well be all in.
        let total = s.paid[s.player] + to - s.bet[s.player];
        if total * 3 < s.stack * 2 && out.last() != Some(&to) {
            out.push(to);
        }
    }
    out.push(s.all_in());
    out
}

/// Bins a value in `0..=1`, with narrower bins near the top: big pots are
/// fought between strong hands, so that is where detail matters.
fn bin(x: f32, bins: usize) -> usize {
    (((1.0 - (1.0 - x).max(0.0).sqrt()) * bins as f32) as usize).min(bins - 1)
}

fn preflop_bucket(h: [Card; 2]) -> usize {
    let (hi, lo) = (h[0].rank().max(h[1].rank()), h[0].rank().min(h[1].rank()));
    let (hi, lo) = (hi as usize, lo as usize);
    if h[0].suit() == h[1].suit() {
        hi * 13 + lo
    } else {
        lo * 13 + hi
    }
}

fn mask(cards: &[Card]) -> u64 {
    cards.iter().fold(0, |m, c| m | 1 << c.0)
}

fn half_wins(a: HandRank, b: HandRank) -> u32 {
    match a.cmp(&b) {
        std::cmp::Ordering::Greater => 2,
        std::cmp::Ordering::Equal => 1,
        std::cmp::Ordering::Less => 0,
    }
}

/// Groups a hand on the flop or turn by its strength now and at the end.
fn draw_bucket(hole: [Card; 2], board: &[Card], rng: &mut Rng) -> usize {
    let n = 2 + board.len();
    let mut mine = [Card(0); 7];
    mine[..2].copy_from_slice(&hole);
    mine[2..n].copy_from_slice(board);
    let mut theirs = mine;
    let used = mask(&mine[..n]);
    let mine_now = evaluate(&mine[..n]);

    let (mut now, mut end) = (0, 0);
    for _ in 0..SAMPLES {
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
        for i in n..7 {
            mine[i] = draw();
            theirs[i] = mine[i];
        }
        now += half_wins(mine_now, evaluate(&theirs[..n]));
        end += half_wins(evaluate(&mine), evaluate(&theirs));
    }
    let share = |wins: u32| wins as f32 / (2 * SAMPLES) as f32;
    bin(share(end), END_BINS) * NOW_BINS + bin(share(now), NOW_BINS)
}

/// Every possible two-card hand on a full board, with its rank.
fn rank_all(board: &[Card; 5]) -> Vec<(u64, HandRank)> {
    let used = mask(board);
    let free: Vec<Card> = (0..52).map(Card).filter(|c| used >> c.0 & 1 == 0).collect();
    let mut hand = [Card(0); 7];
    hand[2..].copy_from_slice(board);
    let mut out = Vec::with_capacity(1081);
    for (i, &a) in free.iter().enumerate() {
        for &b in &free[i + 1..] {
            hand[0] = a;
            hand[1] = b;
            out.push((mask(&[a, b]), evaluate(&hand)));
        }
    }
    out
}

/// Groups a river hand by the exact share of other hands it beats.
fn river_bucket(hole: [Card; 2], all: &[(u64, HandRank)]) -> usize {
    let held = mask(&hole);
    let mine = all.iter().find(|h| h.0 == held).expect("hole on board").1;
    let (mut wins, mut n) = (0, 0);
    for &(cards, rank) in all {
        if cards & held == 0 {
            wins += half_wins(mine, rank);
            n += 2;
        }
    }
    bin(wins as f32 / n as f32, RIVER_BINS)
}

/// The bucket a hand falls in. The bot and the training deals share this.
pub fn bucket(hole: [Card; 2], board: &[Card], street: Street, rng: &mut Rng) -> usize {
    match street {
        Street::Preflop => preflop_bucket(hole),
        Street::Flop | Street::Turn => draw_bucket(hole, board, rng),
        Street::River => {
            let board = board.try_into().expect("five board cards");
            river_bucket(hole, &rank_all(board))
        }
    }
}

fn deal(rng: &mut Rng) -> Deal {
    let mut deck = Deck::shuffled(rng);
    let holes = [[deck.deal(), deck.deal()], [deck.deal(), deck.deal()]];
    let board: [Card; 5] = std::array::from_fn(|_| deck.deal());
    let all = rank_all(&board);
    let buckets = holes.map(|h| {
        [
            preflop_bucket(h) as u16,
            draw_bucket(h, &board[..3], rng) as u16,
            draw_bucket(h, &board[..4], rng) as u16,
            river_bucket(h, &all) as u16,
        ]
    });
    let rank = |h: [Card; 2]| all.iter().find(|x| x.0 == mask(&h)).unwrap().1;
    let winner = half_wins(rank(holes[0]), rank(holes[1])) as i8 - 1;
    Deal { buckets, winner }
}

/// Deals `n` random hands, split over `threads`.
pub fn deals(n: usize, threads: usize, seed: u64) -> Vec<Deal> {
    let blank = Deal {
        buckets: [[0; 4]; 2],
        winner: 0,
    };
    let mut out = vec![blank; n];
    if threads <= 1 {
        let mut rng = Rng::new(seed).fork();
        out.fill_with(|| deal(&mut rng));
        return out;
    }
    std::thread::scope(|scope| {
        for (t, chunk) in out.chunks_mut(n.div_ceil(threads).max(1)).enumerate() {
            scope.spawn(move || {
                let mut rng = Rng::new(seed).fork();
                for _ in 0..t {
                    rng = rng.fork();
                }
                chunk.fill_with(|| deal(&mut rng));
            });
        }
    });
    out
}

pub fn game(n_deals: usize, threads: usize, seed: u64) -> Game {
    Game {
        tree: tree(),
        deals: deals(n_deals, threads, seed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poker::cards::parse_cards;

    fn bucket_of(hole: &str, board: &str) -> usize {
        let h = parse_cards(hole).unwrap();
        let b = parse_cards(board).unwrap();
        let street = Street::ALL
            .into_iter()
            .find(|s| s.board_len() == b.len())
            .unwrap();
        bucket([h[0], h[1]], &b, street, &mut Rng::new(1))
    }

    #[test]
    fn starting_hands_ignore_suits_and_order() {
        assert_eq!(bucket_of("As Kh", ""), bucket_of("Kd Ac", ""));
        assert_ne!(bucket_of("As Ks", ""), bucket_of("As Kh", ""));
        let all: std::collections::HashSet<_> = (0..52)
            .flat_map(|a| (0..52).filter(move |&b| b != a).map(move |b| (a, b)))
            .map(|(a, b)| preflop_bucket([Card(a), Card(b)]))
            .collect();
        assert_eq!(all.len(), 169);
    }

    #[test]
    fn draws_and_made_hands_are_told_apart() {
        // About even to win by the river, but only one is ahead now.
        let draw = bucket_of("Js Ts", "9s 8s 2d");
        let pair = bucket_of("Ah 2c", "Ks 9d 2s");
        assert!(draw % NOW_BINS < pair % NOW_BINS);
        assert!(draw / NOW_BINS >= pair / NOW_BINS);
    }

    #[test]
    fn the_nuts_get_the_top_river_bucket() {
        assert_eq!(bucket_of("As Ks", "Qs Js Ts 2d 3c"), RIVER_BINS - 1);
        assert_eq!(bucket_of("3h 2d", "Qs Jc 9h 7d 5c"), 0);
    }

    #[test]
    fn bets_stay_legal() {
        for node in &tree().nodes {
            if let crate::tree::Node::Act { moves, .. } = node {
                assert!(moves.len() >= 2);
            }
        }
    }
}
