//! Every doc and all condemned code in `docs/budgets.toml` is within its
//! size budget
//! (src/budgets.rs says why).

use std::path::Path;

#[test]
fn docs_and_condemned_code_are_within_their_size_budgets() {
    // Relative to the package, where cargo runs tests: lanes share built
    // binaries, and a path compiled in names the lane that built this.
    let root = Path::new("../..");
    let text = std::fs::read_to_string(root.join("docs/budgets.toml")).unwrap();
    let budgets = leak_check::budgets::parse(&text).unwrap();
    let problems = leak_check::budgets::check(root, &budgets);
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}
