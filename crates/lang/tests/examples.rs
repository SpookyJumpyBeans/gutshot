//! Every bot in `examples/` must parse and type-check; every bot in
//! `examples/broken/` must fail with exactly the errors it was written to
//! show.

use lang::check_source;
use lang::diag::render_all;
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
fn examples_check() {
    for path in gut_files("") {
        let src = std::fs::read_to_string(&path).unwrap();
        if let Err(diags) = check_source(&src) {
            panic!("{}", render_all(&diags, &src, &path.display().to_string()));
        }
    }
}

#[test]
fn broken_examples_report_every_error() {
    // typos.gut has one syntax mistake in each of its four items; types.gut
    // parses but has five type errors.
    let expected = [("typos.gut", 4), ("types.gut", 5)];
    for path in gut_files("broken") {
        let name = path.file_name().unwrap().to_str().unwrap();
        let Some(&(_, want)) = expected.iter().find(|(n, _)| *n == name) else {
            panic!("add {name} to the expected error counts");
        };
        let src = std::fs::read_to_string(&path).unwrap();
        let diags = check_source(&src).expect_err("broken example checked");
        assert_eq!(diags.len(), want, "{name}: {diags:#?}");
    }
}
