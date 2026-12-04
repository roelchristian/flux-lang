use super::super::{constructio::watch, with_registrum};
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    FsInput, RuntimeOptions,
};

const SOURCE: &str =
    include_str!("../../../../../benchmarks/traversatio_v/query-nested-stream.flx");

#[test]
fn query_callback_parks_under_linear_stream_and_seeded_fold_without_reentry() {
    let syntax = parser::parse(SOURCE).unwrap();
    let ready = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let options = RuntimeOptions {
                        optimize,
                        ..Default::default()
                    };
                    let (exit, stats, work) = ready
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                            true,
                        )
                        .unwrap();
                    assert_eq!(exit.status, 0);
                    assert_eq!(output, b"before\n[{id := 1}]\nafter\n");
                    if vm {
                        assert_eq!(stats.vm_startup_initializer_publications, 1);
                        assert_eq!(stats.vm_image_entries, 2); // startup and one composed body
                        assert_eq!(stats.vm_owned_query_materialize, 1);
                        assert_eq!(stats.vm_query_callback_entries, 1);
                        assert_eq!(stats.vm_query_callback_returns, 1);
                        assert_eq!(stats.vm_query_publications, 1);
                        assert_eq!(stats.vm_owned_stream_collects, 1);
                        assert_eq!(stats.vm_stream_callback_entries, 2);
                        assert_eq!(stats.vm_stream_callback_returns, 2);
                        assert_eq!(stats.vm_stream_publications, 1);
                        assert_eq!(stats.vm_seeded_fold_publications, 1);
                    }
                    work.unwrap().work_units
                })
            })
        };
        assert_eq!(run(true), run(false));
    }
}

#[test]
fn nested_stream_return_preserves_query_barrier_failure_and_all_cancellation_polls() {
    for source in [
        SOURCE.to_owned(),
        SOURCE
            .replace("+ x 1n", "// 9n (- 2n x)")
            .replace("query.limit 1n", "query.limit 0n"),
    ] {
        let syntax = parser::parse(&source).unwrap();
        let ready = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let default = RuntimeOptions {
                optimize,
                ..Default::default()
            };
            let run = |vm, work, poll| {
                let mut options = default;
                options.resources.max_work = work;
                with_registrum(vm, || {
                    watch::during(|| {
                        let mut output = Vec::new();
                        let token = crate::CancellationToken::new();
                        let mut execute = || {
                            ready
                                .run_with_host_cancellation(
                                    &mut FsInput,
                                    &mut std::io::empty(),
                                    &[],
                                    &mut output,
                                    options,
                                    &token,
                                )
                                .map(|result| result.status)
                        };
                        let result = if let Some(n) = poll {
                            during_poll_countdown(n, execute)
                        } else {
                            execute()
                        };
                        (result, output)
                    })
                })
            };
            let max = default.resources.max_work;
            let expected = run(false, max, None);
            assert_eq!(run(true, max, None), expected);
            if let Some(first) = source.find("// 9n") {
                let fault = expected.0.as_ref().unwrap_err();
                assert_eq!(fault.start, first);
                assert!(fault.message.contains("division by zero"), "{fault:?}");
                assert_eq!(expected.1, b"before\n");
            } else {
                assert_eq!(expected.0, Ok(0));
                assert_eq!(expected.1, b"before\n[{id := 1}]\nafter\n");
            }
            for work in 1..190 {
                assert_eq!(run(true, work, None), run(false, work, None), "work {work}");
            }
            let mut reached = false;
            for poll in 0..512 {
                let reference = run(false, max, Some(poll));
                assert_eq!(run(true, max, Some(poll)), reference, "poll {poll}");
                if reference == expected {
                    reached = true;
                    break;
                }
            }
            assert!(reached);
        }
    }
}
