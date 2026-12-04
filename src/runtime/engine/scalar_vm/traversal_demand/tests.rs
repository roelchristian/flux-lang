use super::super::{constructio::watch, with_registrum};
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    FsInput, RuntimeOptions,
};

const SOURCE: &str = include_str!("../../../../../tests/fixtures/traversal/owned-contextual.flx");
const OUTPUT: &[u8] = b"?1 []\n?1 [2 4]\n?0\nok []\nok [2 4]\nerr 44\n";

#[test]
fn optional_and_result_traversal_own_every_demand_and_publish_once() {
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
                    assert_eq!(output, OUTPUT);
                    if vm {
                        assert_eq!(stats.vm_image_entries, 6, "{stats:?}");
                        assert_eq!(stats.vm_owned_sequence_traversals, 6, "{stats:?}");
                        assert_eq!(stats.vm_traversal_callback_entries, 8);
                        assert_eq!(stats.vm_traversal_callback_returns, 8);
                        assert_eq!(stats.vm_traversal_publications, 6);
                    }
                    work.unwrap().work_units
                })
            })
        };
        assert_eq!(run(true), run(false));
    }
}

#[test]
fn typed_stops_lose_to_earlier_fatals_and_preserve_work_and_polls() {
    let (definitions, _) = SOURCE.split_once("!^ =>").unwrap();
    let propagation = format!("{definitions}!^ =>\n    values := ^? result [16n 9n 0n]\n    ()\n");
    for source in [
        SOURCE.to_owned(),
        SOURCE.replacen("optional [16n 9n 0n]", "optional [16n 0n 9n]", 1),
        SOURCE.replacen("result [16n 9n 0n]", "result [16n 0n 9n]", 1),
        propagation,
    ] {
        let syntax = parser::parse(&source).unwrap();
        let ready = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..Default::default()
            };
            let run = |vm, work, poll| {
                let mut options = options;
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
            let max = options.resources.max_work;
            let expected = run(false, max, None);
            assert_eq!(run(true, max, None), expected);
            if source.contains("[16n 0n 9n]") {
                let fault = expected.0.as_ref().unwrap_err();
                assert!(fault.message.contains("division by zero"), "{fault:?}");
                let quotient = source.match_indices("// 32n x").collect::<Vec<_>>();
                let second = source.contains("result [16n 0n 9n]");
                let at = quotient[usize::from(second)].0;
                assert!(
                    (at.saturating_sub(1)..=at).contains(&fault.start),
                    "{fault:?}"
                );
                assert_eq!(
                    expected.1,
                    if second {
                        b"?1 []\n?1 [2 4]\n?0\nok []\nok [2 4]\n".as_slice()
                    } else {
                        b"?1 []\n?1 [2 4]\n".as_slice()
                    }
                );
            } else if source.contains("values := ^?") {
                let fault = expected.0.as_ref().unwrap_err();
                assert!(
                    fault
                        .message
                        .contains("uncaught operational failure: n: 44"),
                    "{fault:?}"
                );
                let authored = source.find("(^: 44n)").unwrap();
                assert_eq!(fault.start, authored);
                assert!(expected.1.is_empty());
            } else {
                assert_eq!(expected, (Ok(0), OUTPUT.to_vec()));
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

#[test]
fn opaque_callback_stays_outside_owned_traversal() {
    let source = r#"
pick(x:n):?n := ? (= x 9n) ?0 (?1 (// 32n x))
opaque(f:n->?n,xs:[n]):?[n] := @>/ f xs
!^ =>
    ! print (opaque &pick [16n 9n 0n])
"#;
    let syntax = parser::parse(source).unwrap();
    let ready = prepare(&syntax, Mode::Script).unwrap();
    with_registrum(true, || {
        watch::during(|| {
            let mut output = Vec::new();
            let (exit, stats, _) = ready
                .run_with_host_execution_metrics(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut output,
                    RuntimeOptions::default(),
                    true,
                )
                .unwrap();
            assert_eq!(exit.status, 0);
            assert_eq!(output, b"?0\n");
            assert_eq!(stats.vm_owned_sequence_traversals, 0);
            assert_eq!(stats.vm_traversal_callback_entries, 0);
        })
    });
}
