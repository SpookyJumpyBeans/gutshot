//! Every bot in `examples/` must parse; every bot in `examples/broken/` must
//! not.

use lang::parser::parse;
use std::path::PathBuf;

fn gut_files(dir: &str) -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(dir);
    let mut files: Vec<_> = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("{}: {e}", root.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "gut"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no .gut files in {}", root.display());
    files
}

#[test]
fn examples_parse() {
    for path in gut_files("") {
        let src = std::fs::read_to_string(&path).unwrap();
        if let Err(diags) = parse(&src) {
            panic!(
                "{}",
                lang::diag::render_all(&diags, &src, &path.display().to_string())
            );
        }
    }
}

#[test]
fn broken_examples_report_every_error() {
    for path in gut_files("broken") {
        let src = std::fs::read_to_string(&path).unwrap();
        let diags = parse(&src).expect_err("broken example parsed");
        // typos.gut has one mistake in each of its four items.
        assert_eq!(diags.len(), 4, "{diags:#?}");
    }
}
