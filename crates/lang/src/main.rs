//! `gutshot`: the Gutshot compiler driver.
//!
//! ```text
//! gutshot check <file.gut>...   parse files and report errors
//! gutshot ast <file.gut>        print the syntax tree
//! ```

use lang::diag::render_all;
use lang::parser::parse;
use std::io::IsTerminal;
use std::process::ExitCode;

const USAGE: &str = "\
usage:
  gutshot check <file.gut>...   parse files and report errors
  gutshot ast <file.gut>        print the syntax tree";

fn colorize(report: &str) -> String {
    if !std::io::stderr().is_terminal() {
        return report.to_string();
    }
    report
        .lines()
        .map(|l| match l.strip_prefix("error:") {
            Some(rest) => format!("\x1b[1;31merror\x1b[0m\x1b[1m:{rest}\x1b[0m"),
            None if l.trim_start().starts_with('|') && l.contains('^') => {
                l.replace('^', "\x1b[1;31m^\x1b[0m")
            }
            None => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parses one file; prints errors and returns the program on success.
fn load(path: &str) -> Option<lang::ast::Program> {
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return None;
        }
    };
    match parse(&src) {
        Ok(p) => Some(p),
        Err(diags) => {
            eprintln!("{}", colorize(&render_all(&diags, &src, path)));
            let n = diags.len();
            eprintln!("{path}: {n} error{}", if n == 1 { "" } else { "s" });
            None
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["check", files @ ..] if !files.is_empty() => {
            let mut ok = true;
            for f in files {
                match load(f) {
                    Some(p) => println!(
                        "{f}: ok (bot {}, {} fn, {} var)",
                        p.bot.name.name,
                        p.bot.fns.len(),
                        p.bot.vars.len()
                    ),
                    None => ok = false,
                }
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        ["ast", file] => match load(file) {
            Some(p) => {
                println!("{p}");
                ExitCode::SUCCESS
            }
            None => ExitCode::FAILURE,
        },
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
