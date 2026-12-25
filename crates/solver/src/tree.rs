//! Betting trees.
//!
//! A tree holds every betting sequence of a two-player game, without the
//! cards. Kuhn, Leduc and hold'em differ only in their [`Rules`], so all
//! three are built, solved and tested by the same code.

/// Most actions available at one decision.
pub const MAX_ACTIONS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    Fold,
    /// Check or call.
    Call,
    /// Raise, with the size as a fraction of the pot after calling.
    Raise {
        frac: f32,
        all_in: bool,
    },
}

#[derive(Clone, Debug)]
pub enum Node {
    /// Someone folded; `winner` takes `amount` from the other player.
    Fold { winner: usize, amount: f32 },
    /// The better hand takes `amount`.
    Showdown { amount: f32 },
    Act {
        player: usize,
        round: usize,
        moves: Vec<Move>,
        children: Vec<u32>,
        /// Where this node's rows start in the regret and strategy tables.
        offset: usize,
    },
}

/// The betting situation a player faces.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    pub round: usize,
    pub player: usize,
    /// Chips each player has put in over the whole hand.
    pub paid: [u32; 2],
    /// Chips each player has put in this round.
    pub bet: [u32; 2],
    /// Raises made this round.
    pub raises: u32,
    /// Size of the last raise, which is the smallest legal next one.
    pub last_raise: u32,
    pub stack: u32,
}

impl Spot {
    pub fn to_call(&self) -> u32 {
        self.bet[1 - self.player] - self.bet[self.player]
    }

    /// The pot once the player to act has called.
    pub fn called_pot(&self) -> u32 {
        2 * self.paid[1 - self.player]
    }

    /// The raise-to amount that puts the player all in.
    pub fn all_in(&self) -> u32 {
        self.bet[self.player] + self.stack - self.paid[self.player]
    }
}

pub struct Rules {
    pub stack: u32,
    /// Blinds or antes.
    pub paid: [u32; 2],
    /// The part of `paid` that counts as a bet in the first round.
    pub bet: [u32; 2],
    pub min_raise: u32,
    /// Who acts first in each round.
    pub first: Vec<usize>,
    /// Private card buckets in each round.
    pub buckets: Vec<usize>,
    /// Raise-to amounts allowed at a spot, in increasing order.
    pub raises: fn(&Spot) -> Vec<u32>,
}

pub struct Tree {
    pub nodes: Vec<Node>,
    pub buckets: Vec<usize>,
    /// Entries needed in a table with one value per node, bucket and action.
    pub size: usize,
}

impl Tree {
    pub fn new(rules: &Rules) -> Tree {
        let mut tree = Tree {
            nodes: vec![],
            buckets: rules.buckets.clone(),
            size: 0,
        };
        let spot = Spot {
            round: 0,
            player: rules.first[0],
            paid: rules.paid,
            bet: rules.bet,
            raises: 0,
            last_raise: rules.min_raise,
            stack: rules.stack,
        };
        tree.grow(rules, spot, false);
        tree
    }

    /// Adds the subtree at `s` and returns its index. `opp_acted` says
    /// whether a call would end the round.
    fn grow(&mut self, rules: &Rules, s: Spot, opp_acted: bool) -> u32 {
        let (p, o) = (s.player, 1 - s.player);
        let mut moves = vec![];
        if s.to_call() > 0 {
            moves.push((Move::Fold, 0));
        }
        moves.push((Move::Call, 0));
        if s.paid[o] < s.stack {
            for to in (rules.raises)(&s) {
                let frac = (to - s.bet[o]) as f32 / s.called_pot() as f32;
                let all_in = to == s.all_in();
                moves.push((Move::Raise { frac, all_in }, to));
            }
        }
        debug_assert!(moves.len() <= MAX_ACTIONS);

        let id = self.nodes.len();
        self.nodes.push(Node::Act {
            player: p,
            round: s.round,
            moves: moves.iter().map(|m| m.0).collect(),
            children: vec![],
            offset: self.size,
        });
        self.size += self.buckets[s.round] * moves.len();

        let kids = moves
            .iter()
            .map(|&(m, to)| match m {
                Move::Fold => self.leaf(Node::Fold {
                    winner: o,
                    amount: s.paid[p] as f32,
                }),
                Move::Call => self.call(rules, s, opp_acted),
                Move::Raise { .. } => {
                    let mut next = s;
                    next.paid[p] += to - s.bet[p];
                    next.bet[p] = to;
                    next.raises += 1;
                    next.last_raise = s.last_raise.max(to - s.bet[o]);
                    next.player = o;
                    self.grow(rules, next, true)
                }
            })
            .collect();
        if let Node::Act { children, .. } = &mut self.nodes[id] {
            *children = kids;
        }
        id as u32
    }

    fn call(&mut self, rules: &Rules, s: Spot, opp_acted: bool) -> u32 {
        let (p, o) = (s.player, 1 - s.player);
        let mut next = s;
        next.paid[p] = s.paid[o];
        next.bet[p] = s.bet[o];
        next.player = o;
        if !opp_acted {
            return self.grow(rules, next, true);
        }
        if s.round + 1 == rules.first.len() || next.paid[p] == s.stack {
            return self.leaf(Node::Showdown {
                amount: next.paid[p] as f32,
            });
        }
        next.round += 1;
        next.player = rules.first[next.round];
        next.bet = [0, 0];
        next.raises = 0;
        next.last_raise = rules.min_raise;
        self.grow(rules, next, false)
    }

    fn leaf(&mut self, n: Node) -> u32 {
        self.nodes.push(n);
        self.nodes.len() as u32 - 1
    }

    /// Calls `f(node, bucket, row)` for every row of a table laid out by this
    /// tree, where `row` is the range of its entries.
    pub fn for_rows(&self, mut f: impl FnMut(usize, usize, std::ops::Range<usize>)) {
        for (id, node) in self.nodes.iter().enumerate() {
            if let Node::Act {
                round,
                moves,
                offset,
                ..
            } = node
            {
                let n = moves.len();
                for b in 0..self.buckets[*round] {
                    let start = offset + b * n;
                    f(id, b, start..start + n);
                }
            }
        }
    }

    pub fn decisions(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| matches!(n, Node::Act { .. }))
            .count()
    }
}
