//! A poker solver.
//!
//! [`cfr`] finds near-equilibrium strategies for any two-player betting game
//! described by a [`tree`]. [`small`] holds the toy games that prove it works,
//! and [`holdem`] shrinks No-Limit Hold'em to a size it can solve.

pub mod cfr;
pub mod holdem;
pub mod small;
pub mod tree;
