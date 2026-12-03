use super::{
    composite::{phases, token_characters},
    metrics, verify_pairs, Pair,
};

const EXPANDED: &str =
    include_str!("../../benchmarks/oeconomia/probatio-v-reconciliation/expanded.flx");
const CANONICAL: &str =
    include_str!("../../benchmarks/oeconomia/probatio-v-reconciliation/canonical.flx");
const STDOUT: &str =
    include_str!("../../benchmarks/oeconomia/probatio-v-reconciliation/expected.stdout");

#[test]
fn reconciliation_forms_preserve_values_order_and_effect_trace() {
    verify_pairs(&[Pair {
        name: "probatio-v-reconciliation",
        expanded: EXPANDED,
        canonical: CANONICAL,
        stdout: STDOUT,
    }]);
}

#[test]
fn report_composite_density_by_authored_phase() {
    let expanded = phases(EXPANDED);
    let canonical = phases(CANONICAL);
    assert_eq!(expanded.len(), canonical.len());
    for ((old_label, old), (label, new)) in expanded.into_iter().zip(canonical) {
        assert_eq!(old_label, label);
        show(label, old, new);
    }
    show("whole", EXPANDED, CANONICAL);
}

fn show(label: &str, old: &str, new: &str) {
    let (a, b) = (metrics(old), metrics(new));
    println!(
        "{label}: tokens {} -> {}; token characters {} -> {}; nesting {} -> {}; bindings {} -> {}",
        a.tokens,
        b.tokens,
        token_characters(old),
        token_characters(new),
        a.depth,
        b.depth,
        a.bindings,
        b.bindings,
    );
}
