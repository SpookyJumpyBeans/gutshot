//! A poker solver.
//!
//! [`cfr`] finds near-equilibrium strategies for any two-player betting game
//! described by a [`tree`]. [`small`] holds the toy games that prove it works.

pub mod cfr;
pub mod small;
pub mod tree;
