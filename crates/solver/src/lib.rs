//! A poker solver.
//!
//! [`cfr`] finds near-equilibrium strategies for any two-player betting game
//! described by a [`tree`]. [`small`] holds the toy games that prove it
//! works, [`holdem`] shrinks No-Limit Hold'em to a size it can solve,
//! [`bot`] plays the result in the arena, and [`exploit`] measures how
//! beatable any bot is.

pub mod bot;
pub mod cfr;
pub mod exploit;
pub mod holdem;
pub mod small;
pub mod tree;
