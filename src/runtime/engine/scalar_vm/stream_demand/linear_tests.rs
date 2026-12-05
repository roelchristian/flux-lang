//! General linear stage callbacks retain their native return custody.
use crate::{
    parser,
    semantic::{prepare, Mode},
    ExecutionBackend, FsInput, RuntimeOptions,
};

const COMPOSED: &str = include_str!("../../../../../benchmarks/workloads/composite/streaming.flx");
const CALLBACKS: &str = r#"<< stream
with_offset(delta:n, values:[n]):n := + delta (+/ values)
make(delta:n):([n] -> n) := \values -> + delta (+/ values)
id(value) := value
captured := make 4n
bound := @ &with_offset 8n
root := stream.range 1n 4n
windows := @[] 2n captured root
batches := @][ 3n bound root
!^ =>
    ! print (stream.collect windows)
    ! print (stream.collect batches)
    ! print (stream.collect (stream.map &id windows))
"#;
const SCANS: &str = r#"<< stream
step(acc:n, item:n):n := + acc item
first(acc:n):(n -> n) := \item -> + acc item
with_offset(offset:n, acc:n, item:n):n := + offset (+ acc item)
bound := @ &with_offset 3n
root := stream.range 1n 3n
fast := \: &step 0n root
curried := \: &first 0n root
prefixed := \: bound 0n root
nested := \: &first 1n (\: &step 0n root)
!^ =>
    ! print (stream.collect fast)
    ! print (stream.collect curried)
    ! print (stream.collect prefixed)
    ! print (stream.collect nested)
    ! print (stream.collect ([: 0n fast))
    ! print (stream.collect (\: &first 0n ([: 0n root)))
    ! print (stream.collect (:] 1n fast))
    ! print (stream.collect fast)
"#;
const NESTED: &str = r#"<< stream
step(acc:n, item:n):n := + acc item
window(values:[n]):n := /: &step 0n values
advance(acc:n, item:n):n := + acc (+/ (stream.collect ([: 1n (stream.repeat item))))
plan := \: &advance 0n (@[] 2n &window (stream.range 1n 4n))
!^ =>
    ! print (stream.collect plan)
    ! print (stream.collect plan)
"#;
const SHAPE: &str = r#"<< arr
<< stream
erase(a:[|n]):[|n] := a
first(a:[|n | 2]):n := arr.get [1n] a
samples := stream.from [erase [|1n 2n] erase [|3n]]
plan := stream.map &first samples
!^ =>
    ! print "before"
    ! print (stream.collect plan)
"#;
const SUSPENSIONS: &str = r#"<< stream
step(value:n):!n := ! =>
    seen := ! print value
    + value 1n
!^ =>
    ! print "begin"
    pending := stream.collect (stream.map &step (stream.from [1n 2n]))
    first := ! (?! (.: 1n pending))
    repeated := ! (?! (.: 1n pending))
    second := ! (?! (.: 2n pending))
    ! print (first, repeated, second)
    ! print "end"
"#;

#[cfg(not(feature = "vm-only-qualification"))]
fn compare_every_boundary(source: &str, expected_output: Option<&[u8]>) {
    use crate::{hir_eval::cancellation::during_poll_countdown, CancellationToken};
    let syntax = parser::parse(source).unwrap();
    let ready = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend, work| {
            let mut output = Vec::new();
            let result = backend.during(|| {
                ready.run_with_host_execution_metrics(
                    &mut FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut output,
                    RuntimeOptions {
                        optimize,
                        resources: crate::ResourcePolicy {
                            max_work: work,
                            ..crate::ResourcePolicy::default()
                        },
                    },
                    true,
                )
            });
            (result, output)
        };
        let (reference, expected) = run(ExecutionBackend::Hir, usize::MAX);
        if let Some(output) = expected_output {
            assert_eq!(expected, output);
        }
        let reference_view = reference
            .as_ref()
            .map(|(out, _, _)| out.status)
            .map_err(Clone::clone);
        let (candidate, output) = run(ExecutionBackend::Vm, usize::MAX);
        assert_eq!(
            candidate
                .as_ref()
                .map(|(out, _, _)| out.status)
                .map_err(Clone::clone),
            reference_view,
            "optimize={optimize}, source={source}"
        );
        assert_eq!(output, expected);
        if let (Ok((_, _, logical)), Ok((_, metrics, actual))) = (&reference, &candidate) {
            assert_eq!(actual.unwrap().work_units, logical.unwrap().work_units);
            assert!(metrics.vm_owned_stream_collects > 0);
            assert_eq!(
                metrics.vm_stream_publications,
                metrics.vm_owned_stream_collects
            );
            assert_eq!(
                metrics.vm_stream_callback_entries,
                metrics.vm_stream_callback_returns
            );
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_fallback_dispatches, 0);
            assert_eq!(metrics.hir_root_action_entries, 0);
        }
        let mut reached = false;
        for work in 1..=2048 {
            let view = |backend| {
                let (result, output) = run(backend, work);
                (result.map(|(out, _, _)| out.status), output)
            };
            let reference = view(ExecutionBackend::Hir);
            assert_eq!(
                view(ExecutionBackend::Vm),
                reference,
                "optimize={optimize}, work={work}, source={source}"
            );
            if reference == (reference_view.clone(), expected.clone()) {
                reached = true;
                break;
            }
        }
        assert!(reached, "work sweep must cover the complete execution");

        let controlled = |backend: ExecutionBackend, cutoff| {
            let token = CancellationToken::new();
            let mut output = Vec::new();
            let mut execute = || {
                backend.during(|| {
                    ready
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
                        .map(|out| out.status)
                })
            };
            let result = match cutoff {
                Some(poll) => during_poll_countdown(poll, execute),
                None => execute(),
            };
            (result, output)
        };
        let full = controlled(ExecutionBackend::Hir, None);
        assert_eq!(controlled(ExecutionBackend::Vm, None), full);
        let mut reached = false;
        for poll in 0..2048 {
            let reference = controlled(ExecutionBackend::Hir, Some(poll));
            assert_eq!(
                controlled(ExecutionBackend::Vm, Some(poll)),
                reference,
                "optimize={optimize}, poll={poll}, source={source}"
            );
            if reference == full {
                reached = true;
                break;
            }
        }
        assert!(
            reached,
            "cancellation sweep must cover the complete execution"
        );
    }
}

const ITERATE: &str = r#"<< stream
next(x:z):z := + x 1z
plan := stream.iterate &next 1z
!^ =>
    ! print (stream.collect ([: 0n plan))
    ! print (stream.collect ([: 4n plan))
    ! print (stream.collect ([: 2n plan))
"#;

const UNFOLD: &str = r#"<< stream
next(x:z):?(z,z) := ? (< x 3z) (?1 (x, + x 1z)) ?0
plan := stream.unfold 1z &next
!^ =>
    ! print (stream.collect ([: 0n plan))
    ! print (stream.collect ([: 4n plan))
    ! print (stream.collect ([: 1n plan))
"#;

const MERGE: &str = r#"<< stream
inc(x:n):n := + x 1n
prefix(acc:n):(n -> n) := \item -> + acc item
bad(x:n):n := // x 0n
lhs := stream.map &inc (stream.range 1n 3n)
rhs := stream.from [8n 9n]
concat := stream.concat lhs rhs
mixed := stream.interleave lhs rhs
paired := stream.zip lhs lhs
fault := stream.map &bad rhs
!^ =>
    ! print (stream.collect concat)
    ! print (stream.collect mixed)
    ! print (stream.collect paired)
    ! print (stream.collect (\: &prefix 0n concat))
    ! print (stream.collect ([: 1n (stream.concat lhs fault)))
    ! print (stream.collect ([: 0n (stream.interleave fault lhs)))
    ! print (stream.collect concat)
"#;

#[cfg(not(feature = "vm-only-qualification"))]
#[test]
fn generic_linear_streams_preserve_every_work_and_cancellation_boundary() {
    compare_every_boundary(
        COMPOSED,
        Some(b"[29 50 77]\n[29 79 156]\n[29 50 77]\n[]\n[]\n"),
    );
    compare_every_boundary(ITERATE, Some(b"[]\n[1 2 3 4]\n[1 2]\n"));
    compare_every_boundary(UNFOLD, Some(b"[]\n[1 2]\n[1]\n"));
    compare_every_boundary(
        MERGE,
        Some(b"[2 3 4 8 9]\n[2 8 3 9 4]\n[(2, 2) (3, 3) (4, 4)]\n[0 2 5 9 17 26]\n[2]\n[]\n[2 3 4 8 9]\n"),
    );
    let iterate_fault = ITERATE.replace("+ x 1z", "// 1z (- 1z x)");
    compare_every_boundary(&iterate_fault, Some(b"[]\n"));
    for source in [CALLBACKS, SCANS, NESTED, SHAPE, SUSPENSIONS] {
        compare_every_boundary(source, None);
    }
    let short = CALLBACKS.replace("@[] 2n captured root", "@[] 5n captured root");
    compare_every_boundary(&short, None);
    let prefix_fault = SCANS.replace(
        "first(acc:n):(n -> n) := \\item -> + acc item",
        "first(acc:n):(n -> n) :=\n    doomed := // acc 0n\n    \\item -> + doomed item",
    );
    assert_ne!(prefix_fault, SCANS);
    compare_every_boundary(&prefix_fault, None);
    let element_fault = SCANS.replace("\\item -> + acc item", "\\item -> // acc (- 2n item)");
    assert_ne!(element_fault, SCANS);
    compare_every_boundary(&element_fault, None);
}

#[cfg(feature = "vm-only-qualification")]
#[test]
fn vm_only_generic_linear_streams_run_without_recursive_hir() {
    for source in [
        COMPOSED,
        CALLBACKS,
        SCANS,
        NESTED,
        SUSPENSIONS,
        ITERATE,
        UNFOLD,
        MERGE,
    ] {
        for optimize in [false, true] {
            let output = ExecutionBackend::Vm
                .during(|| {
                    crate::run_source_with_options(
                        source,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                })
                .unwrap();
            assert_eq!(output.status, 0);
            assert!(!output.stdout.is_empty());
        }
    }
}

#[cfg(feature = "backend-audit")]
#[test]
fn generic_linear_collect_refuses_unowned_source_protocols_after_prior_effects() {
    use crate::hir_eval::engine::audit::Request;
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let sources = [
        "inner := stream[x ; x: stream.range 1n 2n, y: stream.range x 2n]\nplan := stream.concat (stream.range 1n 2n) inner",
        "plan := stream[x ; x: stream.range 1n 2n, y: stream.range x 2n]",
    ];
    for plan in sources {
        let source = format!("<< stream\n{plan}\n!^ =>\n    ! print \"before\"\n    ! print (stream.collect ([: 2n plan))\n");
        let syntax = parser::parse(&source).unwrap();
        let ready = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let path = std::env::temp_dir().join(format!(
                "flux-linear-frontier-{}-{}.jsonl",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let mut output = Vec::new();
            let result = Request::during_strict_test(path.clone(), || {
                ExecutionBackend::Vm.during(|| {
                    ready.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                        true,
                    )
                })
            });
            let error = result.unwrap_err();
            assert!(
                error
                    .message
                    .contains("stream source continuation is not VM-owned"),
                "{error}"
            );
            assert_eq!(output, b"before\n", "earlier authored effects are retained");
            let contents = std::fs::read_to_string(&path).unwrap();
            std::fs::remove_file(path).unwrap();
            let row: serde_json::Value = serde_json::from_str(contents.trim()).unwrap();
            for field in [
                "hir_eval_entries",
                "hir_fallback_entries",
                "hir_root_action_entries",
                "reference_eval_entries",
                "reference_reentries_refused",
            ] {
                assert_eq!(row[field], 0, "{field}");
            }
            assert_eq!(row["paths"]["stream_owned"], 0);
            assert_eq!(row["paths"]["stream_published"], 0);
            assert_eq!(row["unsupported_entries"], 1);
            assert_eq!(row["static_unsupported_entries"], 0);
            assert_eq!(row["runtime_unsupported_entries"], 1);
        }
    }
}
