use super::specialised_arrays::{equivalent, Outcome};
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
        assert!(flux_lang::check_source(source).is_err(), "{source}");
    }
    for (source, reference) in [
        (
            r#"<< "stream"; values := stream.collect (stream.range 0n 1n);"#,
            false,
        ),
        (
            r#"<< "stream"; collect : stream[n] -> [n] := &stream.collect;"#,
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
