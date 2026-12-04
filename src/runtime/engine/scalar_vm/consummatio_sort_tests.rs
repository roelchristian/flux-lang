//! Selectors, stable ordering and publication keep every cancellation poll.
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend, FsInput, RuntimeOptions,
};

#[test]
fn stable_sort_preserves_every_controlled_cancellation_checkpoint() {
    for source in [
        include_str!("../../../../tests/fixtures/consummatio/sort-callable-forms.flx"),
        include_str!("../../../../tests/fixtures/consummatio/sort-table.flx"),
        include_str!("../../../../tests/fixtures/consummatio/sort-stacked-table.flx"),
        include_str!("../../../../tests/fixtures/consummatio/sort-eager.flx"),
        include_str!("../../../../tests/fixtures/consummatio/sort-empty-factory-fault.flx"),
        include_str!("../../../../tests/fixtures/consummatio/sort-first-fault.flx"),
        include_str!("../../../../tests/fixtures/consummatio/sort-shape-fault.flx"),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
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
            let expected = run(ExecutionBackend::Hir, None);
            assert_eq!(run(ExecutionBackend::Vm, None), expected, "{source}");
            let mut reached = false;
            for cutoff in 0..1024 {
                let reference = run(ExecutionBackend::Hir, Some(cutoff));
                assert_eq!(
                    run(ExecutionBackend::Vm, Some(cutoff)),
                    reference,
                    "optimize={optimize}, cancellation poll={cutoff}; {source}"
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
            assert!(reached, "keep each complete poll sweep bounded; {source}");
        }
    }
}
