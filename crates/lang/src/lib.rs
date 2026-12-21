//! The Gutshot language: lexer, parser, type checker and (soon) WebAssembly
//! code generator.

pub mod ast;
pub mod check;
pub mod diag;
pub mod interp;
pub mod lexer;
pub mod parser;
pub mod rt;
pub mod wasm;

/// Parses and type-checks a source file: everything before code generation.
/// On failure, returns every error found, sorted by position.
pub fn check_source(src: &str) -> Result<(ast::Program, check::Checked), Vec<diag::Diagnostic>> {
    let program = parser::parse(src)?;
    let checked = check::check(&program)?;
    Ok((program, checked))
}
