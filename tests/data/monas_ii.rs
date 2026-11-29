//! End-to-end contracts shared by the separately reviewed Monas II passes.
use crate::support::{canonical_flux, configure_execution, TempDir};
use std::process::Output;

fn run(fixture: &TempDir, mode: Option<&str>, generic: bool, limits: &[(&str, &str)]) -> Output {
    let mut command = canonical_flux();
    command
        .current_dir(fixture.path())
        .args(mode)
        .arg("main.flx");
    configure_execution(&mut command, generic, limits);
    command.output().expect("run Monas II conformance program")
}

fn accepted(source: &str, expected: &str) {
    let fixture = TempDir::with_script("monas-ii", "main.flx", source);
    for mode in [Some("check"), Some("hir"), None, Some("run-hir")] {
        for generic in [false, true] {
            let out = run(&fixture, mode, generic, &[]);
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success() && err.is_empty(),
                "{mode:?}, generic={generic}: {err}"
            );
            match mode {
                Some("check") => assert!(out.stdout.is_empty()),
                Some("hir") => assert!(String::from_utf8_lossy(&out.stdout).contains("HirProgram")),
                _ => assert_eq!(out.stdout, expected.as_bytes()),
            }
        }
    }
}

fn fatal(source: &str, before: &str, diagnostic: &str, limits: &[(&str, &str)]) {
    let fixture = TempDir::with_script("monas-ii-fatal", "main.flx", source);
    for mode in [None, Some("run-hir")] {
        for generic in [false, true] {
            let out = run(&fixture, mode, generic, limits);
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(1), "{mode:?}: {err}");
            assert_eq!(out.stdout, before.as_bytes(), "{mode:?}: {err}");
            assert!(err.contains(diagnostic), "{mode:?}: {err}");
        }
    }
}

#[test]
fn checked_introduction_and_derived_calculus_preserve_exact_contexts() {
    accepted(
        r#"
<< "act"
<< "opt"
<< "res"
<< "seq"

optional : ?q := @1 (/ 1z 3z)
outcome : q^s := @1 (/ 1z 3z)
suspension : !q := @1 (/ 1z 3z)
choices : [q] := @1 (/ 1z 3z)

into_optional : q -> ?q := &@1
into_result : q -> q^s => @1 .
nested_optional : ?(?q) := @1 optional
nested_result : (q^s)^s := @1 outcome
nested_action : !(!q) := @1 suspension
nested_sequence : [[q]] := @1 choices
left_error : q^s := ^0 "left"
right_error : q^s := ^0 "right"

!^ =>
    ! print (optional, outcome, ! suspension, choices)
    ! print (== optional (@ into_optional (/ 1z 3z)), == outcome (into_result (/ 1z 3z)))
    ! print (opt.join nested_optional, res.join nested_result, ! act.join nested_action, seq.join nested_sequence)
    ! print (opt.lift2 &+ optional optional, res.lift2 &- left_error right_error)
    ! print seq.lift2 &- [1z 2z] [3z 4z]
"#,
        concat!(
            "(?1 1/3, ok 1/3, 1/3, [1/3])\n",
            "(1b, 1b)\n",
            "(?1 1/3, ok 1/3, 1/3, [1/3])\n",
            "(?1 2/3, err left)\n",
            "[-2 -3 -1 -2]\n",
        ),
    );

    for source in ["x := @1 7z\n", "f := &@1\n"] {
        let fixture = TempDir::with_script("monas-ii-ambiguous", "main.flx", source);
        let out = run(&fixture, Some("check"), false, &[]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{source}: {err}");
        assert!(
            out.stdout.is_empty() && err.contains("@1") && !err.contains("unknown name"),
            "{source}: {err}"
        );
    }
}

#[test]
fn ordered_sequence_collection_and_traversal_agree_and_stop_at_empty() {
    accepted(
        r#"
<< "seq" : lists

branch(x: z): [z] := [x (+ x 10z)]
stop(x: z): [z] := ? =>
    = x 1z : [x]
    = x 2z : []
    _      : [// 1z 0z]

traverse : (z -> [z]) -> [z] -> [[z]] := &lists.traverse
from_callback : [[z]] := @@ traverse (&branch, [1z 2z])
from_choices : [[z]] := @// (@: &branch [1z 2z])
zero_inputs : [[z]] := @// []
early_stop : [[z]] := @>/ &stop [1z 2z 3z]
explain : [z] -> [[z]] => @>/ branch

!^ =>
    ! print (from_callback, from_choices, explain [1z 2z])
    ! print (zero_inputs, early_stop)
"#,
        concat!(
            "([[1 2] [1 12] [11 2] [11 12]], [[1 2] [1 12] [11 2] [11 12]], [[1 2] [1 12] [11 2] [11 12]])\n",
            "([[]], [])\n",
        ),
    );

    fatal(
        r#"
!^ =>
    ! print "before collection"
    result : [[z]] := @// [[] [// 1z 0z]]
    ! print result
"#,
        "before collection\n",
        "division by zero",
        &[],
    );

    fatal(
        r#"
branch(x: z): [z] := [x (+ x 1z)]
!^ =>
    ! print "before traversal"
    result : [[z]] := @>/ &branch [1z 2z 3z]
    ! print result
"#,
        "before traversal\n",
        "limit",
        &[("FLUX_MAX_ELEMENTS", "5")],
    );
}

#[test]
fn optional_branch_invocation_is_selective_but_construction_is_strict() {
    accepted(
        r#"
<< "opt" : maybe

fallback(u: ()): ?z := @1 99z
never_optional(u: ()): ?z := @1 (// 1z 0z)
on_none(u: ()): z := 30z
never_unit(u: ()): z := // 1z 0z
increase(x: z): z := + x 1z
never_payload(x: z): z := // x 0z
never_predicate(x: z): b := = (// x 0z) x
positive(x: z): b := > x 0z
present : ?z := @1 7z
absent : ?z := ?0
word : ?s := @1 "unit"

!^ =>
    ! print (maybe.or_else &never_optional present, maybe.or_else &fallback absent)
    ! print (maybe.fold &never_unit &increase present, maybe.fold &on_none &never_payload absent)
    ! print (maybe.filter &never_predicate absent, maybe.filter &positive present)
    ! print (maybe.zip present word, maybe.zip absent word, maybe.guard 1b, maybe.guard 0b)
"#,
        concat!(
            "(?1 7, ?1 99)\n",
            "(8, 30)\n",
            "(?0, ?1 7)\n",
            "(?1 (7, unit), ?0, ?1 (), ?0)\n",
        ),
    );

    fatal(
        r#"
<< "opt"
make(x: z): () -> ?z := \u -> ?1 x
!^ =>
    ! print "before construction"
    answer := opt.or_else (make (// 1z 0z)) (?1 3z)
    ! print answer
"#,
        "before construction\n",
        "division by zero",
        &[],
    );
}

#[test]
fn actions_construct_strictly_then_force_in_order_and_replay() {
    accepted(
        r#"
<< "act"

left : !z := ! =>
    notice := ! print "left"
    9z
right : !z := ! =>
    notice := ! print "right"
    4z
outer : !(!z) := ! =>
    notice := ! print "outer"
    left

joined := act.join outer
lifted := act.lift2 &- left right

!^ =>
    ! print "constructed"
    ! print (! joined)
    ! print (! lifted)
    ! print (! lifted)
"#,
        "constructed\nouter\nleft\n9\nleft\nright\n5\nleft\nright\n5\n",
    );

    fatal(
        r#"
<< "act"

fail_first(x: z): z -> z :=
    doomed := // x 0z
    \y -> + doomed y
left : !z := ! =>
    notice := ! print "left"
    9z
right : !z := ! =>
    notice := ! print "right must not run"
    4z
plan := act.lift2 &fail_first left right

!^ =>
    ! print "constructed"
    ! print (! plan)
"#,
        "constructed\nleft\n",
        "division by zero",
        &[],
    );

    fatal(
        r#"
!^ =>
    ! print "before introduction"
    cold : !z := @1 (// 1z 0z)
    ! print "not reached"
"#,
        "before introduction\n",
        "division by zero",
        &[],
    );
}

#[test]
fn traversal_preserves_source_shape_in_independent_effects() {
    accepted(
        r#"
<< "opt" : maybe
<< "res"
<< "act"

positive(x: z): ?z := ? (> x 0z) (?1 x) ?0
absent : ?z := ?0
rejected : z^s := ^0 "source"
present : ?z := ?1 5z
ok_input : z^s := ^1 5z
from_optional(x: z): q^z := ^1 (/ x 2z)
fail_effect(x: z): q^z := ^0 x
panic_if_called(x: z): ?z := ?1 (// x 0z)
choices(x: z): [z] := [x (+ x 10z)]
no_choices(x: z): [z] := []
traversal_ref : (z -> q^z) -> ?z -> (?q)^z := &@>/
collect_ref : ?(q^z) -> (?q)^z := &res.collect
tacit_traverse : ?z -> [?z] => @>/ choices

optional_in_optional := @>/ &positive present
legacy_shape := @>/ &positive (@1 4z)
explicit_shape : ?(?z) := @>/ &positive (@1 4z)
optional_skipped := maybe.traverse &panic_if_called absent
empty_structure := @>/ &panic_if_called rejected
shape_and_effect_error := @>/ &fail_effect ok_input
source_error_is_data := @>/ &from_optional rejected
no_alternatives := @>/ &no_choices ok_input
one_empty_alternative := @>/ &no_choices absent
optional_value : ?(q^z) := ?1 (^1 4q)
action(x: z): !z := ! =>
    notice := ! print "action"
    + x 1z
plan := @>/ &action present
cold := @>/ &action rejected
ready : ?(!z) := ?1 (act.pure 8z)
collect_action := @// ready

!^ =>
    ! print (optional_in_optional, optional_skipped, empty_structure)
    ! print (legacy_shape, explicit_shape)
    ! print (shape_and_effect_error, source_error_is_data)
    ! print (tacit_traverse present, no_alternatives, one_empty_alternative)
    ! print ((@@ traversal_ref (&from_optional, present)), (@ collect_ref optional_value))
    ! print "constructed"
    ! print (! cold)
    ! print (! plan)
    ! print (! plan)
    ! print (! collect_action)
"#,
        concat!(
            "(?1 ?1 5, ?1 ?0, ?1 err source)\n",
            "(?1 [4], ?1 ?1 4)\n",
            "(err 5, ok err source)\n",
            "([?1 5 ?1 15], [], [?0])\n",
            "(ok ?1 5/2, ok ?1 4)\n",
            "constructed\nerr source\naction\n?1 6\naction\n?1 6\n?1 8\n",
        ),
    );

    fatal(
        r#"
callback(x: z): z -> ?z := \y -> ?1 (+ x y)
absent : ?z := ?0
!^ =>
    ! print "before traversal"
    result := @>/ (callback (// 1z 0z)) absent
    ! print result
"#,
        "before traversal\n",
        "division by zero",
        &[],
    );

    fatal(
        r#"
choices(x: z): [z] := [x (+ x 10z)]
input : ?z := ?1 3z
!^ =>
    ! print "before traversal"
    result := @>/ &choices input
    ! print result
"#,
        "before traversal\n",
        "limit",
        &[("FLUX_MAX_ELEMENTS", "1")],
    );
}

#[test]
fn seeded_fold_visits_only_selected_payload_and_preserves_callback_order() {
    accepted(
        r#"
append(seed: s, value: z): s := $"{seed}:{value}"
never(seed: s, value: z): s := $"{// value 0z}"
present : ?z := ?1 4z
absent : ?z := ?0
success : z^s := ^1 6z
failure : z^s := ^0 "source"
fold : (s -> z -> s) -> s -> ?z -> s := &/:
seeded : ?z -> s := @ (@ fold &append) "retained"

!^ =>
    ! print (/: &append "seed" present, /: &never "seed" absent)
    ! print (/: &append "seed" success, /: &never "seed" failure)
    ! print (@ seeded present, @ seeded absent)
    ! print (/: &append "seed" [1z 2z], \: &append "seed" [1z 2z])
"#,
        concat!(
            "(seed:4, seed)\n",
            "(seed:6, seed)\n",
            "(retained:4, retained)\n",
            "(seed:1:2, [seed seed:1 seed:1:2])\n",
        ),
    );

    fatal(
        r#"
callback(x: z): z -> z -> z := \a -> \b -> + a (+ b x)
absent : ?z := ?0

!^ =>
    ! print "before fold"
    result := /: (callback (// 1z 0z)) 0z absent
    ! print result
"#,
        "before fold\n",
        "division by zero",
        &[],
    );
}
