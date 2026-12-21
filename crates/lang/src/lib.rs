//! The Gutshot language: lexer, parser, type checker, reference interpreter
//! and WebAssembly code generator.

pub mod ast;
pub mod check;
pub mod codegen;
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

/// Compiles a source file all the way to the bytes of a Wasm module.
pub fn compile_source(src: &str) -> Result<Vec<u8>, Vec<diag::Diagnostic>> {
    let (program, checked) = check_source(src)?;
    Ok(codegen::compile(&program, &checked))
}
