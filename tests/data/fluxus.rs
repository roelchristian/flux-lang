use super::specialised_arrays::{equivalent, equivalent_canonical, Outcome};
use flux_lang::{
    hir::{CoreOp, ExprKind, Target},
    hir_eval, parser,
    semantic::{prepare, Mode, Policy},
    types::{Prim, Type},
    CancellationToken, RuntimeOptions,
};

#[test]
fn replayable_plans_do_not_pull_at_construction_and_preserve_order() {
    equivalent(
        r#"
<< "stream"
safe/1 : n -> n => + . 10n
can_fail/1 : n -> n => // 10n .
odd(x:n):b := = (% x 2n) 1n
never := stream.map &can_fail (stream.from [0n])
src := stream.range 1n 100n
evens := stream.map &safe (stream.filter &odd src)
limited := stream.take 3n evens
!^ =>
    ! print (stream.collect limited, stream.collect limited)
    ! print (stream.collect (stream.take 0n never))
    ! print (stream.collect (stream.take 1n (stream.map &can_fail (stream.from [2n 0n]))))
"#,
        Outcome::Ok("([11 13 15], [11 13 15])\n[]\n[5]\n"),
        &[],
    );
}

#[test]
fn batches_flush_upstream_before_downstream_and_take_does_not_overpull() {
    equivalent(
        r#"
<< "stream"
base := stream.range 1n 7n
nested := stream.batch 2n (stream.batch 3n base)
before := stream.batch 3n (stream.take 4n base)
after := stream.take 1n (stream.batch 2n base)
!^ =>
    ! print (stream.collect nested, stream.collect before, stream.collect after)
"#,
        Outcome::Ok("([[[1 2 3] [4 5 6]] [[7]]], [[1 2 3] [4]], [[1 2]])\n"),
        &[],
    );
}

#[test]
fn folding_larger_than_materialized_limit_and_reference_signatures() {
    equivalent(
        r#"
<< "stream"
fold : n -> (n -> n -> n) -> stream[n] -> n := &stream.fold
take : n -> stream[n] -> stream[n] := &stream.take
summarize/1 : [n] -> n => +/
batches := stream.batch 7n (stream.range 1n 1000n)
items := stream.map &summarize batches
!^ =>
    ! print (@@ fold (0n, &+, items))
    ! print (stream.collect (@@ take (2n, stream.range 1n 1000000000n)))
"#,
        Outcome::Ok("500500\n[1 2]\n"),
        &[("FLUX_MAX_ELEMENTS", "16")],
    );
}

#[test]
fn escaping_closures_and_mapped_actions_remain_valid_and_suspended() {
    equivalent(
        r#"
<< "stream"
<< "act"
capture(k:n):stream[n] :=
    plus/1 : n -> n => + . (@= k)
    stream.map &plus (stream.range 5n 3n)
make(x:n):!(()^ioerr) := print x
inert := stream.map &make (capture 1n)
!^ =>
    held := stream.collect inert
    ! print "before"
    actions := stream.collect (stream.take 1n inert)
    done := ! act.collect actions
    ! print (stream.collect (capture 7n))
"#,
        Outcome::Ok("before\n6\n[12 13 14]\n"),
        &[],
    );
}

#[test]
fn skipped_work_and_output_limits_are_fatal() {
    let rejected = r#"
<< "stream"
none(x:n):b := 0b
xs := stream.take 1n (stream.filter &none (stream.range 0n 1000000000n))
!^ =>
    ! print (stream.collect xs)
"#;
    equivalent(
        rejected,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["execution limit exhausted", "R0001"],
        },
        &[("FLUX_MAX_WORK", "400")],
    );
    let collecting = r#"
<< "stream"
!^ =>
    ! print (stream.collect (stream.range 0n 120n))
"#;
    equivalent(
        collecting,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["stream collection element limit", "R0001"],
        },
        &[("FLUX_MAX_ELEMENTS", "16")],
    );
    equivalent(
        &collecting.replace("120n", "12000n"),
        Outcome::Fault {
            stdout: "",
            diagnostic: &["tracked runtime memory limit", "R0001"],
        },
        &[("FLUX_MAX_MEMORY", "16384")],
    );
}

#[test]
fn natural_range_does_not_precompute_or_narrow_an_unseen_successor() {
    let source = r#"
<< "stream"
large := stream.range 170141183460469231731687303715884105727n 2n
!^ =>
    ! print (stream.collect (stream.take 1n large))
    ! print (stream.collect large)
"#;
    equivalent(
        source,
        Outcome::Ok("[170141183460469231731687303715884105727]\n[170141183460469231731687303715884105727 170141183460469231731687303715884105728]\n"),
        &[],
    );
    equivalent(
        source,
        Outcome::Fault {
            stdout: "[170141183460469231731687303715884105727]\n",
            diagnostic: &["exact", "limit", "R0001"],
        },
        &[("FLUX_MAX_EXACT_BITS", "127")],
    );
}

#[test]
fn type_checks_are_static_including_first_class_hir() {
    for source in [
        r#"<< "stream"; bad := stream.from 3n;"#,
        r#"<< "stream"; bad := stream.filter &. (stream.range 0n 1n);"#,
        r#"<< "stream"; bad : stream[z] := stream.range 0n 1n;"#,
        r#"<< "stream"; bad : n -> [n] := &stream.collect;"#,
        r#"<< "stream"; bad(x: stream[z]): b := = x x;"#,
    ] {
        assert!(
            flux_lang::check_source_with_syntax(source, flux_lang::SyntaxPolicy::Historical)
                .is_err(),
            "{source}"
        );
    }
    for (source, reference) in [
        (
            r#"<< "stream"
values := stream.collect (stream.range 0n 1n)"#,
            false,
        ),
        (
            r#"<< "stream"
collect : stream[n] -> [n] := &stream.collect"#,
            true,
        ),
    ] {
        let ast = parser::parse(source).unwrap();
        let prepared = prepare(&ast, Mode::Script, Policy::TypedOnly).unwrap();
        let mut hir = prepared.hir().unwrap().clone();
        let node = hir.arena.iter_mut().find(|node| {
            matches!(&node.kind, ExprKind::Reference(Target::Builtin(CoreOp::StreamCollect)) if reference)
                || matches!(&node.kind, ExprKind::Call(Target::Builtin(CoreOp::StreamCollect), _) if !reference)
        }).unwrap();
        node.ty = Type::Prim(Prim::B);
        assert!(hir_eval::run(&hir).unwrap_err().message.contains("HIR"));
    }
}

#[test]
fn cancellation_prevents_entering_a_pending_stream_terminal() {
    // Cancellation is set by the host when it observes the first print; the
    // next expression (a stream terminal) must not continue to invoke callbacks.
    use std::io::{self, Write};
    struct CancelOnWrite(CancellationToken);
    impl Write for CancelOnWrite {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.cancel();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let source = r#"
<< "stream"
none(x:n):b := 0b
!^ =>
    ! print "start"
    ! print (stream.collect (stream.filter &none (stream.range 0n 1000000000n)))
"#;
    let ast = parser::parse(source).unwrap();
    let ready = prepare(&ast, Mode::Script, Policy::TypedOnly).unwrap();
    let token = CancellationToken::new();
    let result = ready.run_with_host_cancellation(
        &mut flux_lang::FsInput,
        &mut io::empty(),
        &[],
        &mut CancelOnWrite(token.clone()),
        RuntimeOptions::default(),
        &token,
    );
    assert_eq!(result.unwrap_err().message, "R0001: execution cancelled");
}

#[test]
fn unfold_can_supply_a_finite_or_open_sequence_from_checked_state() {
    equivalent(
        r#"
<< "stream"
next/1 : n -> ?(n,n) => ? (< . 5n) (?1 (@, . (+ . 2n))) ?0
fibonacci/1 : (n,n) -> ?(n,(n,n)) =>
    ?1 (@, .1 (@, .2 (+ .1 .2)))
!^ =>
    ! print (stream.collect (stream.unfold 0n &next))
    ! print (stream.collect (stream.take 8n (stream.unfold (0n,1n) &fibonacci)))
"#,
        Outcome::Ok("[0 2 4]\n[0 1 1 2 3 5 8 13]\n"),
        &[],
    );
}

#[test]
fn symbolic_stream_map_replays_and_leaves_unrequested_work_and_actions_suspended() {
    equivalent(
        r#"
<< "stream"
<< "act"
reciprocal : n -> n => // 12n .
emit(x:n):!(()^ioerr) := print x
mapper : (n -> n) -> stream[n] -> stream[n] := &@:
xs := stream.from [2n 3n 0n]
symbolic := stream.take 2n (@: &reciprocal xs)
qualified := stream.take 2n (stream.map &reciprocal xs)
referenced := stream.take 2n (@@ mapper (&reciprocal, xs))
held := @: &emit symbolic
!^ =>
    ! print (stream.collect symbolic, stream.collect qualified)
    ! print (stream.collect referenced, stream.collect symbolic)
    actions := stream.collect held
    ! print "before"
    done := ! act.collect actions
"#,
        Outcome::Ok("([6 4], [6 4])\n([6 4], [6 4])\nbefore\n6\n4\n"),
        &[],
    );
}

#[test]
fn symbolic_stream_map_requires_the_concrete_hir_operation() {
    let source = r#"
<< "stream"
next : n -> n => + . 1n
direct := @: &next (stream.range 0n 1n)
mapper : (n -> n) -> stream[n] -> stream[n] := &@:
"#;
    let ast = parser::parse(source).unwrap();
    let prepared = prepare(&ast, Mode::Script, Policy::TypedOnly).unwrap();
    let hir = prepared.hir().unwrap();
    for reference in [false, true] {
        let mut forged = hir.clone();
        let target = forged
            .arena
            .iter_mut()
            .find_map(|node| match &mut node.kind {
                ExprKind::Reference(target @ Target::Builtin(CoreOp::StreamMap)) if reference => {
                    Some(target)
                }
                ExprKind::Call(target @ Target::Builtin(CoreOp::StreamMap), _) if !reference => {
                    Some(target)
                }
                _ => None,
            })
            .expect("a checked stream operand selects StreamMap");
        *target = Target::Builtin(CoreOp::Map);
        assert!(hir_eval::run(&forged)
            .unwrap_err()
            .message
            .contains("HIR contextual operation"));
    }
}

#[test]
fn ordered_stream_folds_share_checked_fold_semantics_but_keep_written_operand_order() {
    equivalent(
        r#"
<< "stream"
digits(acc:n, digit:n):n := + (* 10n acc) digit
fold : (n -> n -> n) -> n -> stream[n] -> n := &stream.foldwith
compact : stream[n] -> n => stream.foldwith digits 4n
source := stream.range 1n 3n
!^ =>
    ! print (stream.fold 4n &digits source, stream.foldwith &digits 4n source)
    seed := @ fold &digits
    evaluate := @ seed 4n
    ! print (@ evaluate source)
    ! print compact source
"#,
        Outcome::Ok("(4123, 4123)\n4123\n4123\n"),
        &[],
    );

    let template = r#"
<< "stream"
<< "math"
step(bad:r):n -> n -> n := &+
!^ =>
    ! print (VALUE)
"#;
    for (call, failure) in [
        (
            "stream.fold (// 1n 0n) (step (math.sqrt -1r)) (stream.range 0n 1n)",
            "division by zero",
        ),
        (
            "stream.foldwith (step (math.sqrt -1r)) (// 1n 0n) (stream.range 0n 1n)",
            "square root of a negative number",
        ),
    ] {
        equivalent(
            &template.replace("VALUE", call),
            Outcome::Fault {
                stdout: "",
                diagnostic: &[failure, "R0001"],
            },
            &[],
        );
    }

    for call in [
        "stream.foldwith 4n &+ (stream.range 0n 1n)",
        "stream.fold &+ 4n (stream.range 0n 1n)",
    ] {
        let source = format!(
            r#"<< "stream"
bad := {call}
"#
        );
        assert!(flux_lang::check_source(&source).is_err(), "{source}");
    }
}

#[test]
fn fluens_sources_replay_and_only_advance_on_demand() {
    super::specialised_arrays::equivalent_canonical(
        r#"
<< "stream" : s
<< "act"

advance(x: n): n := + x 2n
fatal(x: n): n := // x 0n
next : n -> stream[n] => s.iterate advance
drop_first : stream[n] -> stream[n] => s.drop 1n
signed_scan : (z -> n -> z) -> z -> stream[n] -> stream[z] := &s.scan
step(acc: z, x: n): z := + (* acc 10z) (:z x)
from_bad := s.iterate &fatal 7n
from_next := s.take 3n (next 1n)
inert := s.repeat (act.pure 42n)

!^ =>
    ! print (s.collect from_next, s.collect from_next, s.collect (drop_first from_next))
    ! print (s.collect (s.take 0n from_bad), s.collect (s.take 1n from_bad))
    ! print (s.collect (@@ signed_scan (&step, 0z, from_next)))
    ! print (s.collect (s.take 3n (s.repeat 7n)), s.collect (s.drop 4n from_next))
    saved := s.collect (s.take 2n inert)
    ! print "still suspended"
    ! print (! act.collect saved)
"#,
        Outcome::Ok("([1 3 5], [1 3 5], [3 5])\n([], [7])\n[0 1 13 135]\n([7 7 7], [])\nstill suspended\n[42 42]\n"),
        &[],
    );
}

#[test]
fn fluens_scan_yields_the_seed_before_upstream_and_respects_stage_cutoffs() {
    super::specialised_arrays::equivalent_canonical(
        r#"
<< "stream"

bad(x: n): n := // x 0n
first(ignored: n, x: n): n := x
needed := stream.map &bad (stream.repeat 1n)
early := stream.scan &+ 10n needed
outer := stream.scan &+ 100n (stream.scan &+ 10n (stream.range 1n 2n))

!^ =>
    ! print (stream.collect (stream.take 1n early), stream.collect (stream.take 0n early))
    ! print (stream.collect (stream.scan &first 3n (stream.take 0n needed)))
    ! print (stream.collect outer, stream.collect (stream.drop 1n outer))
    ! print (stream.collect (stream.batch 2n (stream.take 3n outer)))
    ! print (stream.collect (stream.scan &+ 51n (stream.take 0n early)))
"#,
        Outcome::Ok(
            "([10], [])\n[3]\n([100 110 121 134], [110 121 134])\n[[100 110] [121]]\n[51]\n",
        ),
        &[],
    );
}

#[test]
fn fluens_takewhile_stops_at_false_and_flushes_only_downstream_buffers() {
    super::specialised_arrays::equivalent_canonical(
        r#"
<< "stream"

bound(x: n): b := ? (< x 2n) 1b (? (= x 2n) 0b (= (// x 0n) 0n))
read(x: n): n := ? (< x 3n) x (// x 0n)
until : stream[n] -> stream[n] => stream.takewhile bound
source := stream.map &read (stream.range 0n 5n)
selected := until source
scanned := stream.scan &+ 9n selected

!^ =>
    ! print (stream.collect selected, stream.collect selected)
    ! print (stream.collect (stream.batch 3n selected), stream.collect scanned)
    ! print (stream.collect (stream.take 1n (stream.takewhile &bound source)))
"#,
        Outcome::Ok("([0 1], [0 1])\n([[0 1]], [9 9 10])\n[0]\n"),
        &[],
    );
}

#[test]
fn fluens_discards_lazily_but_keeps_first_fault_and_honors_work_limits() {
    use super::specialised_arrays::equivalent_canonical;
    equivalent_canonical(
        r#"
<< "stream"
bad(n: n): n := // n 0n
x := stream.iterate &bad 7n
!^ =>
    ! print (stream.collect (stream.take 0n (stream.drop 100n x)))
    ! print (stream.collect (stream.take 1n x))
    ! print (stream.collect (stream.take 1n (stream.drop 2n x)))
"#,
        Outcome::Fault {
            stdout: "[]\n[7]\n",
            diagnostic: &["R0001", "division by zero"],
        },
        &[],
    );
    equivalent_canonical(
        r#"
<< "stream"
xs := stream.drop 100000n (stream.repeat 1n)
!^ =>
    ! print (stream.collect (stream.take 1n xs))
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["R0001", "execution limit exhausted"],
        },
        &[("FLUX_MAX_WORK", "400")],
    );
}

#[test]
fn fluens_bounded_consumption_reclaims_scalar_scan_callback_frames() {
    super::specialised_arrays::equivalent_canonical(
        r#"
<< "stream"
advance(a: n, x: n): n :=
    next := + a x
    inner(delta: n): n := + next delta
    inner 0n
scanned := stream.scan &advance 0n (stream.repeat 1n)
!^ =>
    ! print (stream.collect (stream.take 2n (stream.drop 2048n scanned)))
"#,
        Outcome::Ok("[2048 2049]\n"),
        &[("FLUX_MAX_ELEMENTS", "16"), ("FLUX_MAX_FRAMES", "16")],
    );
}

#[test]
fn fluens_rejects_forged_checked_stream_signatures_for_calls_and_references() {
    use flux_lang::parser::SyntaxPolicy;
    let source = r#"
<< "stream"
next(x: n): n := + x 1n
always(x: n): b := 1b
root := stream.iterate &next 0n
constant := stream.repeat 3n
trimmed := stream.drop 1n root
prefix := stream.takewhile &always constant
scanned := stream.scan &+ 0n trimmed

iterate_ref : (n -> n) -> n -> stream[n] := &stream.iterate
repeat_ref : n -> stream[n] := &stream.repeat
drop_ref : n -> stream[n] -> stream[n] := &stream.drop
takewhile_ref : (n -> b) -> stream[n] -> stream[n] := &stream.takewhile
scan_ref : (n -> n -> n) -> n -> stream[n] -> stream[n] := &stream.scan
!^ =>
    ! print "must not execute before HIR validation"
"#;
    let ast = parser::parse_with_syntax(source, SyntaxPolicy::Canonical).unwrap();
    let prepared = prepare(&ast, Mode::Script, Policy::TypedOnly).unwrap();
    let hir = prepared.hir().unwrap();
    for op in [
        CoreOp::StreamIterate,
        CoreOp::StreamRepeat,
        CoreOp::StreamDrop,
        CoreOp::StreamTakeWhile,
        CoreOp::StreamScan,
    ] {
        for reference in [false, true] {
            let mut forged = hir.clone();
            let ty = &mut forged
                .arena
                .iter_mut()
                .find(|node| match &node.kind {
                    ExprKind::Reference(Target::Builtin(actual)) if reference => *actual == op,
                    ExprKind::Call(Target::Builtin(actual), _) if !reference => *actual == op,
                    _ => false,
                })
                .expect("checked stream operation")
                .ty;
            let mut tail = ty;
            while let Type::Fun(_, rest) = tail {
                tail = rest.as_mut();
            }
            *tail = Type::stream(Type::Prim(Prim::S));
            let mut out = Vec::new();
            let error = hir_eval::run_with_output(&forged, &mut out).unwrap_err();
            assert!(
                error.message.contains("HIR stream operation"),
                "{op:?}: {error}"
            );
            assert!(out.is_empty(), "{op:?}");
        }
    }
}

#[test]
fn stream_windows_replay_full_immutable_snapshots_and_respect_composition() {
    super::specialised_arrays::equivalent_canonical(
        r#"
<< "stream" : s

window : n -> stream[n] -> stream[[n]] := &s.window
width_two := @ window 2n
base := s.concat (s.range 1n 2n) (s.range 3n 3n)
windows := @ width_two base

!^ =>
    retained := s.collect windows
    ! print (retained, s.collect windows)
    ! print (s.collect (s.window 1n (s.take 2n base)), s.collect (s.window 6n base))
    ! print (s.collect (s.window 2n (s.batch 2n base)), s.collect (s.batch 3n windows))
"#,
        Outcome::Ok(concat!(
            "([[1 2] [2 3] [3 4] [4 5]], [[1 2] [2 3] [3 4] [4 5]])\n",
            "([[1] [2]], [])\n",
            "([[[1 2] [3 4]] [[3 4] [5]]], [[[1 2] [2 3] [3 4]] [[4 5]]])\n",
        )),
        &[],
    );
}

#[test]
fn stream_windows_do_not_pull_past_their_last_demanded_item() {
    use super::specialised_arrays::equivalent_canonical;
    let source = r#"
<< "stream"

advance(x: n): n := ? (< x 3n) (+ x 1n) (// x 0n)
fatal(x: n): n := // x 0n
root := stream.iterate &advance 1n
unrequested := stream.map &fatal (stream.repeat 1n)

!^ =>
    ! print (stream.collect (stream.take 0n (stream.window 3n unrequested)))
    ! print (stream.collect (stream.take 1n (stream.window 3n root)))
    ! print (stream.collect (stream.take 2n (stream.window 2n root)))
    ! print (stream.collect (stream.take 1n (stream.window 4n root)))
"#;
    equivalent_canonical(
        source,
        Outcome::Fault {
            stdout: "[]\n[[1 2 3]]\n[[1 2] [2 3]]\n",
            diagnostic: &["R0001", "division by zero"],
        },
        &[],
    );
}

#[test]
fn stream_windows_enforce_width_memory_and_snapshot_work_limits() {
    use super::specialised_arrays::equivalent_canonical;
    for width in ["0n", "17n"] {
        let source = format!(
            r#"
<< "stream"
pending := stream.take 0n (stream.window {width} (stream.repeat 1n))

!^ =>
    ! print (stream.collect pending)
"#
        );
        equivalent_canonical(
            &source,
            Outcome::Fault {
                stdout: "",
                diagnostic: &["R0001", "stream window width must be positive"],
            },
            &[("FLUX_MAX_ELEMENTS", "16")],
        );
    }
    equivalent_canonical(
        r#"
<< "stream"

short := stream.window 20000n (stream.range 1n 1n)
unused := stream.take 0n (stream.window 20000n (stream.repeat 1n))

!^ =>
    ! print (stream.collect short, stream.collect unused)
"#,
        Outcome::Ok("([], [])\n"),
        &[("FLUX_MAX_MEMORY", "16384")],
    );

    let demanded = r#"
<< "stream"

count(acc: n, window: [n]): n := + acc 1n
one := stream.take 1n (stream.window 256n (stream.repeat 1n))

!^ =>
    ! print stream.foldwith &count 0n one
"#;
    equivalent_canonical(demanded, Outcome::Ok("1\n"), &[]);
    // The no-copy batch path fits the same budget; a complete window
    // separately meters the width slots copied for its immutable snapshot.
    equivalent_canonical(
        &demanded.replace("stream.window", "stream.batch"),
        Outcome::Ok("1\n"),
        &[("FLUX_MAX_WORK", "700")],
    );
    equivalent_canonical(
        demanded,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["R0001", "execution limit exhausted"],
        },
        &[("FLUX_MAX_WORK", "700")],
    );
    equivalent_canonical(
        &demanded.replace("256n", "20000n"),
        Outcome::Fault {
            stdout: "",
            diagnostic: &["R0001", "tracked runtime memory limit"],
        },
        &[("FLUX_MAX_MEMORY", "16384")],
    );
}

#[test]
fn stream_window_result_type_is_independently_validated() {
    for (source, reference) in [
        (
            r#"<< "stream"
values := stream.window 2n (stream.range 1n 5n)"#,
            false,
        ),
        (
            r#"<< "stream"
window : n -> stream[n] -> stream[[n]] := &stream.window"#,
            true,
        ),
    ] {
        let ast = parser::parse(source).unwrap();
        let prepared = prepare(&ast, Mode::Script, Policy::TypedOnly).unwrap();
        let mut hir = prepared.hir().unwrap().clone();
        let node = hir
            .arena
            .iter_mut()
            .find(|node| match node.kind {
                ExprKind::Call(Target::Builtin(CoreOp::StreamWindow), _) => !reference,
                ExprKind::Reference(Target::Builtin(CoreOp::StreamWindow)) => reference,
                _ => false,
            })
            .expect("checked window operation");
        let mut result = &mut node.ty;
        while let Type::Fun(_, next) = result {
            result = next;
        }
        *result = Type::stream(Type::Seq(Box::new(Type::Prim(Prim::B))));
        let error = hir_eval::run(&hir).unwrap_err();
        assert!(
            error.message.contains("HIR stream operation disagrees"),
            "{error}"
        );
    }
}

#[test]
fn symbolic_stream_operations_preserve_order_and_plan_boundaries() {
    equivalent_canonical(
        r#"
<< "stream"
odd(x:n):b := = (% x 2n) 1n
danger(x:n):n := // 10n x
src := stream.range 1n 5n
left := [: 2n (?: &odd src)
right := :] 3n src
joined := +: left right
take : n -> stream[n] -> stream[n] := &[:
!^ =>
    ! print (stream.collect joined, stream.collect joined)
    ! print /: &+ 0n joined
    ! print stream.collect (\: &+ 0n joined)
    ! print stream.collect (@@ take (1n, joined))
    ! print stream.collect ([: 0n (@: &danger (stream.from [0n])))
    ! print stream.collect ([: 1n (+: (stream.repeat 1n) (@: &danger (stream.from [0n]))))
"#,
        Outcome::Ok("([1 3 4 5], [1 3 4 5])\n13\n[0 1 4 8 13]\n[1]\n[]\n[1]\n"),
        &[],
    );
}

#[test]
fn symbolic_stream_windows_are_lazy_and_retain_partial_final_batches() {
    equivalent_canonical(
        r#"
<< "stream"
sum : [n] -> n => +/
danger(xs:[n]):n := // 1n (+/ xs)
src := stream.range 1n 5n
!^ =>
    ! print stream.collect (@[] 3n &sum src)
    ! print @[] 1n &sum (@1 17n)
    ! print stream.collect (@][ 3n &sum src)
    ! print stream.collect (@[] 3n . (stream.range 1n 2n))
    ! print stream.collect (@][ 3n . (stream.range 1n 2n))
    ! print stream.collect ([: 0n (@[] 1n &danger (stream.from [0n])))
"#,
        Outcome::Ok("[6 9 12]\n[17]\n[6 9]\n[]\n[[1 2]]\n[]\n"),
        &[],
    );
}

#[test]
fn symbolic_stream_map_and_batch_kernels_admit_checked_hir_only() {
    let source = r#"
<< "stream"
batch : n -> ([n] -> [n]) -> stream[n] -> stream[[n]] := &@][
items := @[] 2n . (stream.range 1n 3n)
"#;
    let ast = parser::parse(source).unwrap();
    let prepared = prepare(&ast, Mode::Script, Policy::TypedOnly).unwrap();
    let hir = prepared.hir().unwrap();
    for kernel in [CoreOp::StreamWindowMap, CoreOp::StreamBatchMap] {
        let mut forged = hir.clone();
        let node = forged
            .arena
            .iter_mut()
            .find(|node| match &node.kind {
                ExprKind::Reference(Target::Builtin(op))
                | ExprKind::Call(Target::Builtin(op), _) => *op == kernel,
                _ => false,
            })
            .expect("typed lowering must select the stream kernel");
        node.ty = Type::stream(Type::Prim(Prim::B));
        assert!(hir_eval::run(&forged).unwrap_err().message.contains("HIR"));
    }
}

#[test]
fn symbolic_neighborhood_validates_width_even_without_demand() {
    equivalent_canonical(
        r#"
<< "stream"
never := [: 0n (@[] 0n . (stream.range 1n 3n))
!^ =>
    ! print stream.collect never
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["R0001", "stream window width must be positive"],
        },
        &[],
    );
}

#[test]
fn lazy_comprehension_reuses_exhausted_generator_cursors_and_charges_empty_pulls() {
    equivalent_canonical(
        r#"
<< "stream"
xs := stream[x ; x: stream.range 1n 6000n, = x 6000n]
!^ =>
    ! print (stream.collect xs)
"#,
        Outcome::Ok("[6000]\n"),
        &[],
    );
    equivalent_canonical(
        r#"
<< "stream"
xs := stream[x ; x: stream.repeat 1n, 0b]
!^ =>
    ! print (stream.collect (stream.take 1n xs))
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["R0001", "execution limit exhausted"],
        },
        &[("FLUX_MAX_WORK", "400")],
    );
}

#[test]
fn lazy_generator_signature_is_independently_validated_before_execution() {
    let source = r#"
<< "stream"
plan := stream[x ; x: stream.range 1n 3n]
!^ =>
    ! print (stream.collect plan)
"#;
    let ast = parser::parse_with_syntax(source, parser::SyntaxPolicy::Canonical).unwrap();
    let prepared = prepare(&ast, Mode::Script, Policy::TypedOnly).unwrap();
    let mut forged = prepared.hir().unwrap().clone();
    let node = forged
        .arena
        .iter_mut()
        .find(|node| {
            matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::StreamFlatMap), _)
            )
        })
        .expect("dependent generator call");
    node.ty = Type::stream(Type::Prim(Prim::B));
    let error = flux_lang::hir::validate(&forged).unwrap_err();
    assert!(error.message.contains("stream"), "{error}");
    let mut stdout = Vec::new();
    assert!(hir_eval::run_with_output(&forged, &mut stdout).is_err());
    assert!(stdout.is_empty());
}

#[test]
fn dependent_streams_count_every_stage_through_the_composed_cursor_route() {
    use std::fmt::Write;

    let mut source = String::from("<< \"stream\"\nid(x:z):z := x\ninside_0 := stream.from [7z]\n");
    for n in 1..=63 {
        writeln!(source, "inside_{n} := stream.map &id inside_{}", n - 1).unwrap();
    }
    source.push_str("outside_0 := stream[y ; x: stream.from [1z], y: inside_63]\n");
    for n in 1..=62 {
        writeln!(source, "outside_{n} := stream.map &id outside_{}", n - 1).unwrap();
    }
    // 63 inner maps + 62 outer maps + two generator edges + one concat edge.
    source.push_str("merged := stream.concat outside_62 (stream.from [8z])\n");
    equivalent_canonical(
        &format!("{source}!^ =>\n    ! print (stream.collect merged)\n"),
        Outcome::Ok("[7 8]\n"),
        &[],
    );
    equivalent_canonical(
        &format!("{source}!^ =>\n    ! print (stream.collect (stream.map &id merged))\n"),
        Outcome::Fault {
            stdout: "",
            diagnostic: &[
                "R0001",
                "stream plan stage limit exceeded by a dependent generator",
            ],
        },
        &[],
    );
}
