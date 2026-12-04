//! Test every cancellation checkpoint through the shared native demand ABI.
//! A host-effect trigger alone cannot interrupt a pure mapped callback.
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend, FsInput, RuntimeOptions,
};

const RECORDS: &str =
    include_str!("../../../../tests/fixtures/consummatio/map-record-optional.flx");
const ACTIONS: &str = include_str!("../../../../tests/fixtures/consummatio/map-suspension.flx");
const FACTORY_FAULT: &str =
    include_str!("../../../../tests/fixtures/consummatio/map-empty-factory-fault.flx");
const SHAPE_FAULT: &str =
    include_str!("../../../../tests/fixtures/consummatio/map-shape-fault.flx");
const CALLABLES: &str =
    include_str!("../../../../tests/fixtures/consummatio/map-callable-forms.flx");
const RECORD_ORDER: &str =
    include_str!("../../../../tests/fixtures/consummatio/map-record-order.flx");
const POLYMORPHIC: &str =
    include_str!("../../../../benchmarks/qualification/transitus/closures.flx");

fn compare_every_poll(source: &str) {
    let parsed = parser::parse(source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend, cutoff| {
            let token = CancellationToken::new();
            let mut output = Vec::new();
            let mut execute = || {
                backend.during(|| {
                    prepared
                        .run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            &token,
                        )
                        .map(|result| result.status)
                })
            };
            let result = match cutoff {
                Some(count) => during_poll_countdown(count, execute),
                None => execute(),
            };
            (result, output)
        };
        // A cancellation token suppresses optimization in both engines. We
        // still run both requested policies to catch admission/ingress drift.
        let expected = run(ExecutionBackend::Hir, None);
        assert_eq!(run(ExecutionBackend::Vm, None), expected, "{source}");
        let mut reached = false;
        for cutoff in 0..1024 {
            let reference = run(ExecutionBackend::Hir, Some(cutoff));
            assert_eq!(
                run(ExecutionBackend::Vm, Some(cutoff)),
                reference,
                "optimize={optimize}, cancellation poll={cutoff}, source={source}"
            );
            if reference == expected {
                reached = true;
                break;
            }
            assert_eq!(
                reference.0.as_ref().unwrap_err().message,
                "R0001: execution cancelled"
            );
            assert!(expected.1.starts_with(&reference.1));
        }
        assert!(
            reached,
            "keep each full cancellation sweep bounded: {source}"
        );
    }
}

#[test]
fn generic_map_preserves_every_controlled_cancellation_checkpoint() {
    for source in [
        RECORDS,
        ACTIONS,
        FACTORY_FAULT,
        SHAPE_FAULT,
        CALLABLES,
        RECORD_ORDER,
    ] {
        compare_every_poll(source);
    }
}

#[test]
fn polymorphic_map_composition_preserves_every_controlled_cancellation_checkpoint() {
    compare_every_poll(POLYMORPHIC);
}
