//! A poker solver.
//!
//! [`cfr`] finds near-equilibrium strategies for any two-player betting game
//! described by a [`tree`]. [`small`] holds the toy games that prove it
//! works, [`holdem`] shrinks No-Limit Hold'em to a size it can solve, and
//! [`bot`] plays the result in the arena.

pub mod bot;
pub mod cfr;
pub mod holdem;
pub mod small;
pub mod tree;
