//! Controlled projection experiment; the original six composite pairs stay fixed.
use super::{
    composite::{phases, token_characters},
    metrics, verify_pairs, Pair,
};
use std::fmt::Write as _;

#[path = "oeconomia_projection_edges.rs"]
mod edges;

const BASELINE: &str =
    include_str!("../../benchmarks/oeconomia/composite-reconciliation/canonical.flx");
const DIRECT: &str =
    include_str!("../../benchmarks/oeconomia/composite-reconciliation/projection-direct.flx");
const BUNDLE: &str =
    include_str!("../../benchmarks/oeconomia/composite-reconciliation/projection-bundle.flx");
const STDOUT: &str =
    include_str!("../../benchmarks/oeconomia/composite-reconciliation/expected.stdout");
const FORMS: &[(&str, &str)] = &[
    ("Three maps", BASELINE),
    ("Direct paths", DIRECT),
    ("Table bundle", BUNDLE),
];

#[test]
fn projection_sources_agree_in_checked_hir_and_both_execution_policies() {
    verify_pairs(&[
        Pair {
            name: "projection-direct",
            expanded: BASELINE,
            canonical: DIRECT,
            stdout: STDOUT,
        },
        Pair {
            name: "projection-bundle",
            expanded: BASELINE,
            canonical: BUNDLE,
            stdout: STDOUT,
        },
    ]);
}

#[test]
fn projection_report_isolates_the_join_bridge() {
    let mut report = String::from(
        "| Form | Tokens | Token characters | Depth | Bindings | Join bridge tokens | Join bridge characters |\n\
         |---|---:|---:|---:|---:|---:|---:|\n",
    );
    let baseline = phases(BASELINE);
    for &(name, source) in FORMS {
        let slices = phases(source);
        assert_eq!(baseline.len(), slices.len(), "{name}");
        let mut join = None;
        let mut accounted = 0;
        for ((base_phase, base_source), (phase, phase_source)) in baseline.iter().zip(&slices) {
            assert_eq!(base_phase, phase, "{name}");
            accounted += metrics(phase_source).tokens;
            if *phase == "bridge-join" {
                join = Some(*phase_source);
            } else {
                assert_eq!(base_source, phase_source, "{name}: drift in {phase}");
            }
        }
        let m = metrics(source);
        assert_eq!(accounted, m.tokens, "{name}: phase accounting");
        let join = join.unwrap();
        writeln!(
            report,
            "| {name} | {} | {} | {} | {} | {} | {} |",
            m.tokens,
            token_characters(source),
            m.depth,
            m.bindings,
            metrics(join).tokens,
            token_characters(join)
        )
        .unwrap();
    }
    print!("{report}");
    assert_eq!(
        report,
        include_str!("../../benchmarks/oeconomia/projection-report.md"),
        "review the generated projection table before updating projection-report.md"
    );
}
