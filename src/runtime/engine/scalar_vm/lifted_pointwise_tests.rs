use super::*;
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, FsInput, RuntimeOptions,
};

const SOURCE: &str = include_str!("../../../../tests/fixtures/consummatio/lifted-pointwise.flx");
const ARRAY_FAULT: &str = r#"!^ =>
    ! print "before"
    ! print (+ (form [2n 2n] [1z 2z 3z 4z]) (form [3n] [2z 3z 4z]))
    ! print "after"
"#;
const SEQUENCE_FAULT: &str = r#"!^ =>
    ! print "before"
    ! print (< [1z 2z] [1z])
    ! print "after"
"#;
const CAST_FAULT: &str = r#"!^ =>
    ! print "before"
    ! print (: n (form [3n] [1z -2z 3z]))
    ! print "after"
"#;

#[test]
fn lifted_pointwise_preserves_ordered_output_faults_work_and_cancellation() {
    for (source, fault) in [
        (SOURCE, None),
        (ARRAY_FAULT, Some("incompatible trailing axes")),
        (SEQUENCE_FAULT, Some("sequence lengths differ")),
        (CAST_FAULT, Some("cannot represent value as n")),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend, max_work, poll| {
                let mut output = Vec::new();
                let mut options = RuntimeOptions {
                    optimize,
                    ..Default::default()
                };
                options.resources.max_work = max_work;
                let token = CancellationToken::new();
                let mut execute = || {
                    backend.during(|| {
                        prepared
                            .run_with_host_cancellation(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                options,
                                &token,
                            )
                            .map(|result| result.status)
                    })
                };
                let result = match poll {
                    Some(poll) => during_poll_countdown(poll, execute),
                    None => execute(),
                };
                (output, result)
            };
            let full = run(ExecutionBackend::Hir, usize::MAX, None);
            assert_eq!(run(ExecutionBackend::Vm, usize::MAX, None), full);
            if let Some(fault) = fault {
                assert_eq!(full.0, b"before\n");
                assert!(full.1.as_ref().unwrap_err().message.contains(fault));
            } else {
                assert_eq!(full.1, Ok(0));
                assert_eq!(full.0, b"([3 1], [0 1 2], [0 1 4], [0b 1b 0b])\n([0 0], [cx(-1, 0) cx(0, 2) cx(3, 4)])\n([1b 0b 1b], [1b 0b 1b], [1b 0b 1b], [0b 1b])\n");
            }
            assert!((1..=512).any(|work| {
                let reference = run(ExecutionBackend::Hir, work, None);
                assert_eq!(
                    run(ExecutionBackend::Vm, work, None),
                    reference,
                    "work={work}"
                );
                reference == full
            }));
            assert!((0..512).any(|poll| {
                let reference = run(ExecutionBackend::Hir, usize::MAX, Some(poll));
                assert_eq!(
                    run(ExecutionBackend::Vm, usize::MAX, Some(poll)),
                    reference,
                    "poll={poll}"
                );
                reference == full
            }));
        }
    }
}
