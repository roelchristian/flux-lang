use super::{composite::token_characters, metrics, verify_pairs, Pair};

const EXPANDED: &str = include_str!("../../benchmarks/oeconomia/applicatio/expanded.flx");
const CANONICAL: &str = include_str!("../../benchmarks/oeconomia/applicatio/canonical.flx");
const STDOUT: &str = include_str!("../../benchmarks/oeconomia/applicatio/expected.stdout");

#[test]
fn aligned_reconciliation_matches_explicit_pairing() {
    verify_pairs(&[Pair {
        name: "applicatio-aligned-reconciliation",
        expanded: EXPANDED,
        canonical: CANONICAL,
        stdout: STDOUT,
    }]);

    let old = metrics(EXPANDED);
    let new = metrics(CANONICAL);
    let old_chars = token_characters(EXPANDED);
    let new_chars = token_characters(CANONICAL);
    println!(
        "aligned reconciliation: tokens {} -> {}, token characters {old_chars} -> {new_chars}, nesting {} -> {}, bindings {} -> {}",
        old.tokens, new.tokens, old.depth, new.depth, old.bindings, new.bindings,
    );
    assert!(new.tokens < old.tokens);
    assert!(new_chars < old_chars);
    assert!(new.depth < old.depth);
    assert_eq!(new.bindings, old.bindings);
}
