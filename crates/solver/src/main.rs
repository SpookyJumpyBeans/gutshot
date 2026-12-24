//! `solve`: train strategies and measure how good they are.

use solver::cfr::{exploitability, value, Solver};
use solver::small::{kuhn, leduc};

fn main() {
    for (name, game) in [("kuhn", kuhn()), ("leduc", leduc())] {
        for iters in [1_000, 10_000, 100_000, 1_000_000, 10_000_000] {
            let s = Solver::new(&game);
            s.train(iters, 1, 1);
            let avg = s.average();
            println!(
                "{name} {iters:>9}  value {:+.5}  exploitability {:.5}",
                value(&game, [&avg, &avg]),
                exploitability(&game, &avg)
            );
        }
    }
}
