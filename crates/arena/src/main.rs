//! `arena`: run matches between poker bots from the command line.
//!
//! ```text
//! arena <bot-a> <bot-b> [--deals N] [--seed S]   head-to-head match
//! arena round-robin [bots...] [--deals N] [--seed S]
//!                                                every bot vs every bot
//! arena exploit <bot>... [--quick] [--seed S]    how beatable each bot is
//! arena bench [--deals N]                        engine throughput
//! arena list                                     available bots
//! ```

mod gut;

use poker::bots::{self, CallingStation, Maniac};
use poker::game::Config;
use poker::matchup::{play_match, MatchStats};
use solver::exploit::{Budget, Lab};
use std::process::ExitCode;
use std::time::Instant;

struct Opts {
    positional: Vec<String>,
    deals: u64,
    seed: u64,
    quick: bool,
}

fn parse_args() -> Result<Opts, String> {
    let mut opts = Opts {
        positional: vec![],
        deals: 10_000,
        seed: 1,
        quick: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut num = |flag: &str| -> Result<u64, String> {
            let v = args.next().ok_or(format!("{flag} needs a value"))?;
            v.replace('_', "")
                .parse()
                .map_err(|_| format!("{flag}: '{v}' is not a number"))
        };
        match a.as_str() {
            "--deals" | "-n" => opts.deals = num("--deals")?,
            "--seed" | "-s" => opts.seed = num("--seed")?,
            "--quick" => opts.quick = true,
            "-h" | "--help" => opts.positional = vec!["help".into()],
            _ if a.starts_with('-') => return Err(format!("unknown option {a}")),
            _ => opts.positional.push(a),
        }
    }
    Ok(opts)
}

const USAGE: &str = "\
usage:
  arena <bot-a> <bot-b> [--deals N] [--seed S]   head-to-head match
  arena round-robin [bots...] [--deals N] [--seed S]
                                                 built-in bots, plus any listed,
                                                 every bot vs every bot
  arena exploit <bot>... [--quick] [--seed S]    how beatable each bot is: what a
                                                 strategy built to beat it wins
                                                 (--quick: as the playground does)
  arena bench [--deals N]                        engine throughput
  arena list                                     available bots

A bot is a built-in name (see `arena list`), a Gutshot source file
(bot.gut, compiled on the fly) or a compiled module (bot.wasm).

A deal is played twice with seats swapped (duplicate poker),
so N deals = 2N hands.";

fn make(name: &str, seed: u64) -> Result<Box<dyn poker::game::Bot>, String> {
    let bb = Config::default().big_blind;
    let label = || {
        std::path::Path::new(name)
            .file_stem()
            .map_or(name.to_string(), |s| s.to_string_lossy().into_owned())
    };
    let read_err = |e: std::io::Error| format!("cannot read {name}: {e}");
    if name.ends_with(".gut") {
        let src = std::fs::read_to_string(name).map_err(read_err)?;
        let bytes = lang::compile_source(&src).map_err(|d| {
            let report = lang::diag::render_all(&d, &src, name);
            format!("{name} does not compile:\n{report}")
        })?;
        let bot = gut::GutBot::from_wasm(&label(), &bytes, seed, bb)?;
        return Ok(Box::new(bot));
    }
    if name.ends_with(".wasm") {
        let bytes = std::fs::read(name).map_err(read_err)?;
        return Ok(Box::new(gut::GutBot::from_wasm(
            &label(),
            &bytes,
            seed,
            bb,
        )?));
    }
    if name == "cfr" {
        return Ok(Box::new(solver::bot::CfrBot::new(seed)));
    }
    bots::by_name(name, seed).ok_or_else(|| {
        format!(
            "unknown bot '{name}' (try: {}, cfr, or a .gut or .wasm file)",
            bots::NAMES.join(", ")
        )
    })
}

/// The name a bot is shown under: the file stem for files.
fn label(name: &str) -> &str {
    if name.ends_with(".gut") || name.ends_with(".wasm") {
        std::path::Path::new(name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(name)
    } else {
        name
    }
}

fn describe(s: &MatchStats) -> String {
    format!("{:+8.1} ± {:5.1} bb/100", s.bb_per_100(), s.ci95())
}

fn head_to_head(a: &str, b: &str, o: &Opts) -> Result<(), String> {
    let cfg = Config::default();
    let (mut ba, mut bb) = (make(a, o.seed ^ 0xA)?, make(b, o.seed ^ 0xB)?);
    let t = Instant::now();
    let s = play_match(&cfg, ba.as_mut(), bb.as_mut(), o.deals, o.seed);
    let secs = t.elapsed().as_secs_f64();
    let (a, b) = (label(a), label(b));
    println!("{a} vs {b}: {} hands (seed {})", s.hands(), o.seed);
    println!("  {a}: {}", describe(&s));
    println!(
        "  showdowns: {:.1}%",
        100.0 * s.showdowns as f64 / s.hands() as f64
    );
    let verdict = if s.bb_per_100().abs() <= s.ci95() {
        "not significant at 95%: play more hands".to_string()
    } else if s.bb_per_100() > 0.0 {
        format!("{a} wins")
    } else {
        format!("{b} wins")
    };
    println!("  result: {verdict}");
    println!("  ({:.2}s, {:.0} hands/s)", secs, s.hands() as f64 / secs);
    Ok(())
}

fn round_robin(extra: &[&str], o: &Opts) -> Result<(), String> {
    let cfg = Config::default();
    let names: Vec<&str> = bots::NAMES
        .iter()
        .copied()
        .chain(["cfr"])
        .chain(extra.iter().copied())
        .collect();
    let mut totals = vec![0.0f64; names.len()];
    let w = names.iter().map(|n| label(n).len()).max().unwrap_or(0);

    print!("{:w$}", "");
    for n in &names {
        print!("  {:>16}", label(n));
    }
    println!("   (row's bb/100 vs column)");
    for (i, a) in names.iter().enumerate() {
        print!("{:w$}", label(a));
        for (j, b) in names.iter().enumerate() {
            if i == j {
                print!("  {:>16}", "—");
                continue;
            }
            let (mut ba, mut bb) = (
                make(a, o.seed ^ i as u64)?,
                make(b, o.seed ^ (j as u64) << 8)?,
            );
            let s = play_match(&cfg, ba.as_mut(), bb.as_mut(), o.deals, o.seed);
            totals[i] += s.bb_per_100();
            print!("  {:>+9.1} ±{:>5.1}", s.bb_per_100(), s.ci95());
        }
        println!();
    }
    println!("\nranking (average bb/100):");
    let mut order: Vec<usize> = (0..names.len()).collect();
    order.sort_by(|&x, &y| totals[y].total_cmp(&totals[x]));
    for (rank, i) in order.into_iter().enumerate() {
        println!(
            "  {}. {:w$} {:+8.1}",
            rank + 1,
            label(names[i]),
            totals[i] / (names.len() - 1) as f64
        );
    }
    Ok(())
}

fn exploit(bots: &[&str], o: &Opts) -> Result<(), String> {
    for b in bots {
        make(b, 0)?;
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let budget = if o.quick {
        Budget::quick()
    } else {
        // Leave some of the machine free.
        Budget::full((cores / 2).max(1))
    };
    let lab = Lab::new(budget, o.seed);
    let w = bots.iter().map(|n| label(n).len()).max().unwrap_or(0);
    for b in bots {
        let t = Instant::now();
        let s = lab.score(
            &|seed| make(b, seed).expect("checked above"),
            o.seed,
            |_| (),
        );
        println!(
            "{:w$}  loses at least {:7.1} ± {:5.1} bb/100  (counter from round {}, {:.0?})",
            label(b),
            s.stats.bb_per_100(),
            s.stats.ci95(),
            s.round,
            t.elapsed()
        );
    }
    Ok(())
}

fn bench(o: &Opts) {
    let cfg = Config::default();
    let deals = o.deals.max(100_000);
    let t = Instant::now();
    let s = play_match(&cfg, &mut Maniac, &mut CallingStation, deals, o.seed);
    let secs = t.elapsed().as_secs_f64();
    println!(
        "{} hands in {:.2}s = {:.2} M hands/s (maniac vs calling-station)",
        s.hands(),
        secs,
        s.hands() as f64 / secs / 1e6
    );
}

fn run() -> Result<(), String> {
    let o = parse_args()?;
    match o
        .positional
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["list"] => {
            for n in bots::NAMES {
                println!("{n}");
            }
            println!("cfr");
        }
        ["bench"] => bench(&o),
        ["round-robin", extra @ ..] => round_robin(extra, &o)?,
        ["exploit", names @ ..] if !names.is_empty() => exploit(names, &o)?,
        [a, b] => head_to_head(a, b, &o)?,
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
