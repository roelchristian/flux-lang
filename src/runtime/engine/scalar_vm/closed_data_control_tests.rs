//! Large tuple counts retain canonical reservation, work and poll order.
use super::*;
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, FsInput, RuntimeOptions,
};

fn tuple_source(width: usize) -> String {
    let items = (0..width)
        .map(|index| format!("{index}z"))
        .collect::<Vec<_>>()
        .join(",");
    format!("id(x:~a):~a := x\n!^ =>\n    ! print \"before\"\n    stored := id ({items})\n    ! print (.{width} stored)\n")
}

#[test]
fn closed_data_tuple_width_preserves_reservation_work_and_cancellation_boundaries() {
    let source = tuple_source(300);
    let syntax = parser::parse(&source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend, work, elements, poll| {
            let mut output = Vec::new();
            let token = CancellationToken::new();
            let mut execute = || {
                backend
                    .during(|| {
                        prepared.run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                resources: crate::ResourcePolicy {
                                    max_work: work,
                                    max_elements: elements,
                                    ..Default::default()
                                },
                            },
                            &token,
                        )
                    })
                    .map(|exit| exit.status)
            };
            let result = match poll {
                Some(poll) => during_poll_countdown(poll, execute),
                None => execute(),
            };
            (result, output)
        };
        for elements in [299, 300, 301] {
            let expected = run(ExecutionBackend::Hir, usize::MAX, elements, None);
            assert_eq!(
                run(ExecutionBackend::Vm, usize::MAX, elements, None),
                expected
            );
            // Heterogeneous tuple backing has its own tracked allocation;
            // it does not acquire the homogeneous collection element cap.
            assert_eq!(expected, (Ok(0), b"before\n299\n".to_vec()));
        }
        let elements = crate::ResourcePolicy::default().max_elements;
        let expected = run(ExecutionBackend::Hir, usize::MAX, elements, None);
        let mut complete = false;
        for work in 1..4096 {
            let reference = run(ExecutionBackend::Hir, work, elements, None);
            assert_eq!(
                run(ExecutionBackend::Vm, work, elements, None),
                reference,
                "work={work}, optimize={optimize}"
            );
            if reference == expected {
                complete = true;
                break;
            }
        }
        assert!(complete);
        let mut complete = false;
        for poll in 0..4096 {
            let reference = run(ExecutionBackend::Hir, usize::MAX, elements, Some(poll));
            assert_eq!(
                run(ExecutionBackend::Vm, usize::MAX, elements, Some(poll)),
                reference,
                "poll={poll}, optimize={optimize}"
            );
            if reference == expected {
                complete = true;
                break;
            }
        }
        assert!(complete);
    }
}

#[test]
fn closed_data_seventy_formals_preserve_every_work_and_cancellation_checkpoint() {
    let source = include_str!("../../../../tests/fixtures/consummatio/wide-arity.flx");
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend, work, poll| {
            let mut output = Vec::new();
            let token = CancellationToken::new();
            let mut execute = || {
                backend
                    .during(|| {
                        prepared.run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                resources: crate::ResourcePolicy {
                                    max_work: work,
                                    ..Default::default()
                                },
                            },
                            &token,
                        )
                    })
                    .map(|exit| exit.status)
            };
            let result = match poll {
                Some(poll) => during_poll_countdown(poll, execute),
                None => execute(),
            };
            (result, output)
        };
        let expected = run(ExecutionBackend::Hir, usize::MAX, None);
        assert_eq!(expected, (Ok(0), b"69\n69\n71\n69\n".to_vec()));
        assert_eq!(run(ExecutionBackend::Vm, usize::MAX, None), expected);
        let mut complete = false;
        for work in 1..4096 {
            let reference = run(ExecutionBackend::Hir, work, None);
            assert_eq!(
                run(ExecutionBackend::Vm, work, None),
                reference,
                "work={work}, optimize={optimize}"
            );
            if reference == expected {
                complete = true;
                break;
            }
        }
        assert!(complete);
        let mut complete = false;
        for poll in 0..4096 {
            let reference = run(ExecutionBackend::Hir, usize::MAX, Some(poll));
            assert_eq!(
                run(ExecutionBackend::Vm, usize::MAX, Some(poll)),
                reference,
                "poll={poll}, optimize={optimize}"
            );
            if reference == expected {
                complete = true;
                break;
            }
        }
        assert!(complete);
    }
}
