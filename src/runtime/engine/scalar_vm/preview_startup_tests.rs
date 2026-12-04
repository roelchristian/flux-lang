//! Mixed Preview keeps legacy deferred demand under reference-owned startup.
const SOURCE: &str =
    include_str!("../../../../tests/fixtures/consummatio/preview-stream-demand.flx");
use crate::{
    hir_eval::{cancellation::during_poll_countdown, with_registrum},
    parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend, FsInput, RuntimeOptions,
};

#[test]
fn preview_legacy_demand_startup_preserves_work_effects_cancellation_and_first_fault() {
    let base = SOURCE.split("! =>").next().unwrap().replace("4000n", "4n");
    let success = format!("{base}!^ =>\n    ! print (first, again)\n");
    let failure = success.replace("stream.iterate &inc 8z", "stream.from [8z]");
    for source in [&success, &failure] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, cutoff| {
                let mut output = Vec::new();
                let mut options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                options.resources.max_work = cutoff;
                let result = backend.during(|| {
                    prepared.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        options,
                        true,
                    )
                });
                (result, output)
            };
            let (reference, expected_output) = run(ExecutionBackend::Hir, 1_000_000);
            let (preview, output) = run(ExecutionBackend::Preview, 1_000_000);
            assert_eq!(
                output,
                expected_output,
                "Preview error: {:?}",
                preview.as_ref().err()
            );
            match (preview, reference) {
                (Ok((actual, metrics, actual_work)), Ok((expected, _, work))) => {
                    assert_eq!(actual.status, expected.status);
                    assert_eq!(actual_work.unwrap().work_units, work.unwrap().work_units);
                    assert_eq!(output, b"([8 9 10 11], [8 9 10 11])\n");
                    assert_eq!(metrics.vm_startup_initializer_publications, 0);
                    assert_eq!(metrics.vm_owned_stream_collects, 0);
                    assert!(metrics.hir_dispatches > 0 && metrics.scalar_vm_instructions > 0);
                }
                (Err(actual), Err(expected)) => {
                    assert_eq!(actual, expected);
                    assert!(actual.message.contains("division by zero"));
                    assert!(output.is_empty());
                }
                _ => panic!("Preview changed the reference outcome"),
            }
            let basic = |backend: ExecutionBackend, cutoff| {
                let (result, output) = run(backend, cutoff);
                (result.map(|(result, _, _)| result.status), output)
            };
            let expected = basic(ExecutionBackend::Hir, 1_000_000);
            let mut reached = false;
            for cutoff in 1..=2048 {
                let reference = basic(ExecutionBackend::Hir, cutoff);
                assert_eq!(
                    basic(ExecutionBackend::Preview, cutoff),
                    reference,
                    "optimize={optimize}, work={cutoff}; {source}"
                );
                if reference == expected {
                    reached = true;
                    break;
                }
            }
            assert!(reached);
            let strict = basic(ExecutionBackend::Vm, 1_000_000);
            assert!(strict.1.is_empty());
            assert!(strict
                .0
                .unwrap_err()
                .message
                .contains("stream source continuation is not VM-owned"));

            let poll = |backend: ExecutionBackend, cutoff| {
                let mut output = Vec::new();
                let token = CancellationToken::new();
                let mut invoke = || {
                    backend
                        .during(|| {
                            prepared.run_with_host_cancellation(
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
                        })
                        .map(|result| result.status)
                };
                let result = match cutoff {
                    Some(count) => during_poll_countdown(count, invoke),
                    None => invoke(),
                };
                (result, output)
            };
            let expected = poll(ExecutionBackend::Hir, None);
            let mut reached = false;
            for cutoff in 0..2048 {
                let reference = poll(ExecutionBackend::Hir, Some(cutoff));
                assert_eq!(
                    poll(ExecutionBackend::Preview, Some(cutoff)),
                    reference,
                    "optimize={optimize}, poll={cutoff}; {source}"
                );
                if reference == expected {
                    reached = true;
                    break;
                }
            }
            assert!(reached);
            let legacy = with_registrum(true, || {
                let mut output = Vec::new();
                let result = prepared
                    .run_with_host_options(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                    .map(|result| result.status);
                (result, output)
            });
            assert_eq!(
                legacy, expected,
                "legacy toggle must select the same Preview"
            );
        }
    }
}
