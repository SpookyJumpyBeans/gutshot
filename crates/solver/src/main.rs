//! `solve`: train strategies and measure how good they are.

use poker::game::Config;
use solver::bot::pack;
use solver::cfr::{exploitability, value, Game, Solver, Strategy};
use solver::holdem;
use solver::small::{kuhn, leduc};
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "\
usage:
  solve check                    solve Kuhn and Leduc and print the exact error
  solve holdem [options]         train the hold'em strategy
    --deals N     random deals to train on      (default 4,000,000)
    --iters N     training iterations           (default 100,000,000)
    --threads N   (default 8)
    --seed N      (default 1)
    --out FILE    (default crates/solver/strategy.bin)";

fn check() {
    for (name, game) in [("kuhn", kuhn()), ("leduc", leduc())] {
        for iters in [1_000, 10_000, 100_000, 1_000_000] {
            let s = Solver::new(&game);
            s.train(iters, 1, 1);
            let avg = s.average();
            println!(
                "{name:5} {iters:>9} iterations  value {:+.4}  exploitability {:.4}",
                value(&game, [&avg, &avg]),
                exploitability(&game, &avg)
            );
        }
    }
}

/// Trains an opponent to beat `s` and returns its win rate in bb/100,
/// measured on deals neither side trained on. The true best response inside
/// the simplified game wins at least this much, up to sampling error.
fn learned_exploitability(game: &Game, s: &Strategy, test: &Game, iters: u64, o: &Opts) -> f64 {
    let respond = |me| {
        let r = Solver::responder(game, me, s);
        r.train(iters, o.threads, o.seed + 1);
        r.greedy()
    };
    let (first, second) = (respond(0), respond(1));
    let gain = (value(test, [&first, s]) - value(test, [s, &second])) / 2.0;
    gain / Config::default().big_blind as f64 * 100.0
}

fn train(o: &Opts) -> Result<(), String> {
    let t = Instant::now();
    let game = holdem::game(o.deals, o.threads, o.seed);
    println!(
        "{} decision points, {} strategy entries, {} deals ({:.0?})",
        game.tree.decisions(),
        game.tree.size,
        game.deals.len(),
        t.elapsed()
    );
    let test = holdem::game(100_000, o.threads, o.seed ^ 0xDEA1);

    let t = Instant::now();
    let solver = Solver::new(&game);
    solver.train(o.iters, o.threads, o.seed);
    let avg = solver.average();
    println!("trained {} iterations ({:.0?})", o.iters, t.elapsed());

    std::fs::write(&o.out, pack(&avg)).map_err(|e| format!("cannot write {}: {e}", o.out))?;
    println!("wrote {}", o.out);

    let untrained = Solver::new(&game).average();
    // The better a strategy is, the longer a winning reply takes to find.
    let runs = [
        ("untrained", &untrained, o.iters / 10),
        ("trained", &avg, o.iters),
    ];
    for (name, s, iters) in runs {
        println!(
            "{name}: a learned best response wins {:.1} bb/100",
            learned_exploitability(&game, s, &test, iters, o)
        );
    }
    Ok(())
}

struct Opts {
    deals: usize,
    iters: u64,
    threads: usize,
    seed: u64,
    out: String,
}

fn run() -> Result<(), String> {
    let mut o = Opts {
        deals: 4_000_000,
        iters: 100_000_000,
        threads: 8,
        seed: 1,
        out: "crates/solver/strategy.bin".into(),
    };
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    while let Some(flag) = args.next() {
        let v = args.next().ok_or(format!("{flag} needs a value"))?;
        let num = || {
            v.replace(['_', ','], "")
                .parse::<u64>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or(format!("{flag}: '{v}' is not a positive number"))
        };
        match flag.as_str() {
            "--deals" => o.deals = num()? as usize,
            "--iters" => o.iters = num()?,
            "--threads" => o.threads = num()? as usize,
            "--seed" => o.seed = num()?,
            "--out" => o.out = v,
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    match command.as_str() {
        "check" => check(),
        "holdem" => train(&o)?,
        _ => println!("{USAGE}"),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
