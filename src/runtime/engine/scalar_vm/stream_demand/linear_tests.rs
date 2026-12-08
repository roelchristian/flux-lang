//! Stream graph and linear callbacks retain their native return custody.
#[cfg(not(feature = "vm-only-qualification"))]
use crate::{
    parser,
    semantic::{prepare, Mode},
    FsInput,
};
use crate::{ExecutionBackend, RuntimeOptions};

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
            assert!(
                metrics.vm_owned_stream_collects
                    + metrics.vm_owned_stream_folds
                    + metrics.vm_tuple_apply_publications
                    > 0
            );
            assert_eq!(
                metrics.vm_tuple_apply_stage_entries,
                metrics.vm_tuple_apply_stage_returns
            );
            assert_eq!(
                metrics.vm_stream_fold_publications,
                metrics.vm_owned_stream_folds
            );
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

const FLATMAP: &str = r#"<< stream
plus(offset:n,item:n):n := + offset item
spread(x:n):stream[n] := stream.concat (stream.map (@ &plus x) (stream.range 1n 2n)) ([: 1n (stream.repeat x))
choose(x:n):stream[n] := ? (= x 1n) (stream.repeat 7n) (stream.repeat (// x 0n))
outer := stream.range 1n 2n
plan := stream[y ; x: outer, y: spread x]
bounded := stream[y ; x: outer, y: choose x]
!^ =>
    ! print (stream.collect plan)
    ! print (stream.collect ([: 4n bounded))
    ! print (stream.collect ([: 0n bounded))
    ! print (stream.collect plan)
"#;

const FOLD: &str = r#"<< stream
append(acc:n, item:n):n := + (* 10n acc) item
curried(acc:n):(n -> n) := \item -> append acc item
plan := stream.range 1n 3n
dependent := stream[y ; x: plan, y: stream.range x 2n]
startup := stream.foldwith &append 4n (stream.take 1n plan)
!^ =>
    ! print startup
    ! print (stream.fold 4n &append plan)
    ! print (stream.foldwith &curried 4n dependent)
    ! print (/: &curried 4n (stream.concat plan (stream.range 4n 1n)))
    ! print (stream.foldwith &append 4n (stream.take 0n plan))
    ! print (stream.fold 1n &+ plan)
"#;

const FOLD_REFERENCE: &str = r#"<< stream
append(acc:n, item:n):n := + (* 10n acc) item
curried(acc:n):(n -> n) := \item -> append acc item
by_seed : n -> (n -> n -> n) -> stream[n] -> n := &stream.fold
by_reducer : (n -> n -> n) -> n -> stream[n] -> n := &stream.foldwith
compact : stream[n] -> n => stream.foldwith append 4n
first := @ (@ by_seed 4n) &curried
second := @ (@ by_reducer &append) 4n
plan := stream.range 1n 3n
dependent := stream[y ; x: plan, y: stream.range x 2n]
startup := @ first (stream.take 1n plan)
tacit_startup := compact (stream.take 2n plan)
!^ =>
    ! print (startup, tacit_startup)
    ! print (@ first dependent)
    ! print (@ second plan)
    ! print (compact plan)
    ! print (@ second (stream.take 0n plan))
"#;

const FOLD_TUPLE: &str = r#"<< stream
append(acc:n, item:n):n := + (* 10n acc) item
curried(acc:n):(n -> n) := \item -> append acc item
by_seed : n -> (n -> n -> n) -> stream[n] -> n := &stream.fold
by_reducer : (n -> n -> n) -> n -> stream[n] -> n := &stream.foldwith
seeded := @ by_seed 4n
plan := stream.range 1n 3n
dependent := stream[y ; x: plan, y: stream.range x 2n]
startup := @@ seeded (&curried, stream.take 1n plan)
!^ =>
    ! print startup
    ! print (@@ by_seed (4n, &curried, dependent))
    ! print (@@ by_reducer (&append, 4n, plan))
    bundle := (&append, stream.take 0n plan)
    ! print (@@ seeded bundle)
    ready := @@ by_seed (4n, &append)
    ! print (@ ready plan)
"#;

#[cfg(not(feature = "vm-only-qualification"))]
const FOLD_TUPLE_FAULT: &str = r#"<< stream
bad(acc:n):(n -> n) := \item -> // acc (- 2n item)
fold : n -> (n -> n -> n) -> stream[n] -> n := &stream.fold
!^ =>
    ! print "before"
    ! print (@@ fold (4n, &bad, stream.range 1n 2n))
"#;

const FOLD_CALLBACK: &str = r#"<< stream
add(acc:n):(n -> n) := \item -> + acc item
fold : (n -> n -> n) -> n -> stream[n] -> n := &stream.foldwith
fold_streams : (n -> stream[n] -> n) -> n -> stream[stream[n]] -> n := &stream.foldwith
with_reducer := @ fold &add
held := @ with_reducer 0n
nested := @ (@ fold_streams with_reducer) 0n
left := stream.range 1n 2n
right := stream.range 4n 2n
empty := stream.take 0n left
plans := stream.from [left right empty]
!^ =>
    ! print (@: held [left empty right])
    ! print (stream.collect (stream.map held plans))
    ! print (@: nested [plans (stream.from [right])])
    ! print (@: held [left])
"#;

#[cfg(not(feature = "vm-only-qualification"))]
const FOLD_CALLBACK_FAULT: &str = r#"<< stream
good(acc:n,item:n):n := + acc item
bad(acc:n):(n -> n) := \item -> // acc (- 2n item)
fold : (n -> n -> n) -> n -> stream[n] -> n := &stream.foldwith
held := @ (@ fold &bad) 4n
!^ =>
    ! print (stream.fold 1n &good (stream.range 1n 1n))
    ! print (@: held [(stream.range 1n 1n) (stream.range 2n 1n)])
    ! print "after"
"#;

const DYNAMIC_TUPLE: &str = r#"<< stream
append(acc:n, item:n):n := + (* 10n acc) item
curried(acc:n):(n -> n) := \item -> append acc item
sum4(a:n,b:n,c:n,d:n):n := + (+ a b) (+ c d)
fold : n -> (n -> n -> n) -> stream[n] -> n := &stream.fold
reverse : (n -> n -> n) -> n -> stream[n] -> n := &stream.foldwith
plan := stream.range 1n 3n
run(f:n -> (n -> n -> n) -> stream[n] -> n, values:(n,n)) : n := @@ f (.1 values, &curried, stream.take (.2 values) plan)
run_reverse(f:(n -> n -> n) -> n -> stream[n] -> n):n := @@ f (&append, 4n, plan)
pair(f:n -> n -> n, operands:(n,n)):n := @@ f operands
wide(f:n -> n -> n -> n -> n):n := @@ f (1n, 2n, 3n, 4n)
startup := run fold (4n, 1n)
!^ =>
    ! print startup
    ! print (run fold (4n, 3n))
    ! print (run_reverse reverse)
    ! print (pair &append (4n, 2n))
    ! print (pair &curried (4n, 3n))
    ! print (wide &sum4)
"#;

#[cfg(not(feature = "vm-only-qualification"))]
const DYNAMIC_TUPLE_FAULT: &str = r#"<< stream
fail(acc:n):(n -> n) := \item -> // acc (- 2n item)
fold : (n -> n -> n) -> n -> stream[n] -> n := &stream.foldwith
run(f:(n -> n -> n) -> n -> stream[n] -> n):n := @@ f (&fail, 4n, stream.range 1n 2n)
!^ =>
    ! print "before"
    ! print (run fold)
    ! print "after"
"#;

#[cfg(not(feature = "vm-only-qualification"))]
const FOLD_REFERENCE_FAULT: &str = r#"<< stream
bad(acc:n):(n -> n) := \item -> // acc (- 2n item)
fold : (n -> n -> n) -> n -> stream[n] -> n := &stream.foldwith
held := @ (@ fold &bad) 4n
!^ =>
    ! print "before"
    ! print (@ held (stream.range 1n 2n))
"#;

#[cfg(not(feature = "vm-only-qualification"))]
const FOLD_PREFIX_FAULT: &str = r#"<< stream
bad(acc:n):(n -> n) :=
    zero := - acc acc
    failed := // acc zero
    \item -> + failed item
!^ =>
    ! print "before"
    ! print (stream.fold 1n &bad (stream.range 1n 2n))
"#;

#[cfg(not(feature = "vm-only-qualification"))]
const FOLD_ITEM_FAULT: &str = r#"<< stream
bad(acc:n):(n -> n) := \item -> // acc (- 2n item)
!^ =>
    ! print "before"
    ! print (stream.foldwith &bad 1n (stream.range 1n 2n))
"#;

#[cfg(not(feature = "vm-only-qualification"))]
const GENERATOR_FAULT: &str = r#"<< stream
choose(x:n):stream[n] := ? (= x 1n) ([: 1n (stream.repeat 7n)) (stream.repeat (// x 0n))
plan := stream[y ; x: stream.range 1n 2n, y: choose x]
!^ =>
    ! print "before"
    ! print (stream.collect plan)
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
    compare_every_boundary(
        FLATMAP,
        Some(b"[2 3 1 3 4 2]\n[7 7 7 7]\n[]\n[2 3 1 3 4 2]\n"),
    );
    compare_every_boundary(GENERATOR_FAULT, Some(b"before\n"));
    compare_every_boundary(FOLD, Some(b"41\n4123\n4122334\n41234\n4\n7\n"));
    compare_every_boundary(FOLD_PREFIX_FAULT, Some(b"before\n"));
    compare_every_boundary(FOLD_ITEM_FAULT, Some(b"before\n"));
    compare_every_boundary(FOLD_REFERENCE, Some(b"(41, 412)\n4122334\n4123\n4123\n4\n"));
    compare_every_boundary(FOLD_REFERENCE_FAULT, Some(b"before\n"));
    compare_every_boundary(FOLD_TUPLE, Some(b"41\n4122334\n4123\n4\n4123\n"));
    compare_every_boundary(FOLD_TUPLE_FAULT, Some(b"before\n"));
    compare_every_boundary(FOLD_CALLBACK, Some(b"[3 0 9]\n[3 9 0]\n[12 9]\n[3]\n"));
    compare_every_boundary(FOLD_CALLBACK_FAULT, Some(b"2\n"));
    compare_every_boundary(DYNAMIC_TUPLE, Some(b"41\n4123\n4123\n42\n43\n10\n"));
    compare_every_boundary(DYNAMIC_TUPLE_FAULT, Some(b"before\n"));
    let tuple_operand_fault =
        FOLD_TUPLE_FAULT.replace("stream.range 1n 2n", "stream.range 1n (// 1n 0n)");
    compare_every_boundary(&tuple_operand_fault, Some(b"before\n"));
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
        FLATMAP,
        FOLD,
        FOLD_REFERENCE,
        FOLD_TUPLE,
        FOLD_CALLBACK,
        DYNAMIC_TUPLE,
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
