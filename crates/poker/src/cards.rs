//! Cards and decks.
//!
//! A card is a `u8` in `0..52`: `rank * 4 + suit`, with rank `0` = deuce and
//! `12` = ace. Keeping cards as plain integers makes them trivially cheap to
//! copy and maps directly onto the `i32` card type in compiled Gutshot code.

use crate::rng::Rng;
use std::fmt;

pub const RANK_CHARS: &[u8; 13] = b"23456789TJQKA";
pub const SUIT_CHARS: &[u8; 4] = b"cdhs";

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Card(pub u8);

impl Card {
    pub fn new(rank: u8, suit: u8) -> Card {
        debug_assert!(rank < 13 && suit < 4);
        Card(rank * 4 + suit)
    }

    #[inline]
    pub fn rank(self) -> u8 {
        self.0 >> 2
    }

    #[inline]
    pub fn suit(self) -> u8 {
        self.0 & 3
    }

    /// Parses a two-character card such as `"As"` or `"Td"`.
    pub fn parse(s: &str) -> Option<Card> {
        let b = s.as_bytes();
        if b.len() != 2 {
            return None;
        }
        let rank = RANK_CHARS
            .iter()
            .position(|&c| c == b[0].to_ascii_uppercase())?;
        let suit = SUIT_CHARS
            .iter()
            .position(|&c| c == b[1].to_ascii_lowercase())?;
        Some(Card::new(rank as u8, suit as u8))
    }
}

impl fmt::Display for Card {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}{}",
            RANK_CHARS[self.rank() as usize] as char,
            SUIT_CHARS[self.suit() as usize] as char
        )
    }
}

impl fmt::Debug for Card {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Parses a space-separated list of cards, e.g. `"As Kd 7h"`.
pub fn parse_cards(s: &str) -> Option<Vec<Card>> {
    s.split_whitespace().map(Card::parse).collect()
}

#[derive(Clone)]
pub struct Deck {
    cards: [Card; 52],
    next: usize,
}

impl Deck {
    /// A freshly shuffled deck.
    pub fn shuffled(rng: &mut Rng) -> Deck {
        let mut cards = [Card(0); 52];
        for (i, c) in cards.iter_mut().enumerate() {
            *c = Card(i as u8);
        }
        // Fisher-Yates.
        for i in (1..52).rev() {
            let j = rng.below(i as u64 + 1) as usize;
            cards.swap(i, j);
        }
        Deck { cards, next: 0 }
    }

    pub fn deal(&mut self) -> Card {
        let c = self.cards[self.next];
        self.next += 1;
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_display_round_trip() {
        for i in 0..52 {
            let c = Card(i);
            assert_eq!(Card::parse(&c.to_string()), Some(c));
        }
        assert_eq!(Card::parse("As").unwrap().rank(), 12);
        assert_eq!(Card::parse("2c").unwrap().0, 0);
        assert_eq!(Card::parse("Xx"), None);
    }

    #[test]
    fn shuffled_deck_is_a_permutation() {
        let mut rng = Rng::new(7);
        let mut d = Deck::shuffled(&mut rng);
        let mut seen = [false; 52];
        for _ in 0..52 {
            let c = d.deal();
            assert!(!seen[c.0 as usize]);
            seen[c.0 as usize] = true;
        }
    }
}
