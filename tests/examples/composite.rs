//! End-to-end authored applications shared with the performance corpus.
use flux_lang::{
    parser,
    semantic::{self, Mode},
    FsInput, RuntimeOptions,
};

#[test]
fn applications_preserve_their_checked_outputs_under_both_policies() {
    for (name, source, expected) in [
        (
            "mathematics",
            include_str!("../../benchmarks/workloads/composite/mathematics.flx"),
            include_str!("../../benchmarks/workloads/composite/expected/mathematics.stdout"),
        ),
        (
            "reconciliation",
            include_str!("../../benchmarks/workloads/composite/reconciliation.flx"),
            include_str!("../../benchmarks/workloads/composite/expected/reconciliation.stdout"),
        ),
        (
            "streaming",
            include_str!("../../benchmarks/workloads/composite/streaming.flx"),
            include_str!("../../benchmarks/workloads/composite/expected/streaming.stdout"),
        ),
        (
            "settlement",
            include_str!("../../benchmarks/workloads/composite/settlement.flx"),
            include_str!("../../benchmarks/workloads/composite/expected/settlement.stdout"),
        ),
        (
            "symbolic-control",
            include_str!("../../benchmarks/workloads/composite/symbolic-control.flx"),
            include_str!("../../benchmarks/workloads/composite/expected/symbolic-control.stdout"),
        ),
        (
            "demand-control",
            include_str!("../../benchmarks/workloads/composite/demand-control.flx"),
            include_str!("../../benchmarks/workloads/composite/expected/demand-control.stdout"),
        ),
        (
            "aligned-reconciliation",
            include_str!("../../benchmarks/workloads/composite/aligned-reconciliation.flx"),
            include_str!(
                "../../benchmarks/workloads/composite/expected/aligned-reconciliation.stdout"
            ),
        ),
        (
            "optional-reconciliation",
            include_str!("../../benchmarks/workloads/composite/optional-reconciliation.flx"),
            include_str!(
                "../../benchmarks/workloads/composite/expected/optional-reconciliation.stdout"
            ),
        ),
    ] {
        let parsed = parser::parse(source).unwrap_or_else(|error| panic!("{name}: {error}"));
        let prepared = semantic::prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let mut sink = Vec::new();
            let outcome = prepared
                .run_with_host_options(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut sink,
                    RuntimeOptions {
                        optimize,
                        ..RuntimeOptions::default()
                    },
                )
                .unwrap_or_else(|error| panic!("{name}/{optimize}: {error}"));
            assert_eq!(outcome.status, 0, "{name}/{optimize}");
            assert_eq!(sink, expected.as_bytes(), "{name}/{optimize}");
        }
    }
}
