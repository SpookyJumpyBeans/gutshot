//! `gutshot`: the Gutshot compiler driver.
//!
//! ```text
//! gutshot check <file.gut>...   parse and type-check files, report errors
//! gutshot ast <file.gut>        print the syntax tree
//! gutshot build <file.gut> [-o out.wasm]   compile to WebAssembly
//! ```

use lang::ast::Program;
use lang::diag::{render_all, Diagnostic};
use lang::parser::parse;
use std::io::IsTerminal;
use std::process::ExitCode;

const USAGE: &str = "\
usage:
  gutshot check <file.gut>...   parse and type-check files, report errors
  gutshot ast <file.gut>        print the syntax tree
  gutshot build <file.gut> [-o out.wasm]
                                compile to WebAssembly (default: next to the source)";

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

/// Runs `front` (parsing, or parsing and checking) on one file. Prints the
/// errors and returns `None` on failure.
fn load<T>(path: &str, front: impl Fn(&str) -> Result<T, Vec<Diagnostic>>) -> Option<T> {
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return None;
        }
    };
    match front(&src) {
        Ok(p) => Some(p),
        Err(diags) => {
            eprintln!("{}", colorize(&render_all(&diags, &src, path)));
            let n = diags.len();
            eprintln!("{path}: {n} error{}", if n == 1 { "" } else { "s" });
            None
        }
    }
}

fn summary(p: &Program) -> String {
    format!(
        "bot {}, {} fn, {} var",
        p.bot.name.name,
        p.bot.fns.len(),
        p.bot.vars.len()
    )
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
                match load(f, lang::check_source) {
                    Some((p, _)) => println!("{f}: ok ({})", summary(&p)),
                    None => ok = false,
                }
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        ["build", file, rest @ ..] => {
            let out = match rest {
                [] => std::path::Path::new(file)
                    .with_extension("wasm")
                    .to_string_lossy()
                    .into_owned(),
                ["-o", out] => out.to_string(),
                _ => {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
            };
            let Some((p, checked)) = load(file, lang::check_source) else {
                return ExitCode::FAILURE;
            };
            let bytes = lang::codegen::compile(&p, &checked);
            if let Err(e) = std::fs::write(&out, &bytes) {
                eprintln!("error: cannot write {out}: {e}");
                return ExitCode::FAILURE;
            }
            println!("{file} -> {out} ({} bytes, {})", bytes.len(), summary(&p));
            ExitCode::SUCCESS
        }
        ["ast", file] => match load(file, parse) {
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
