//! The qualified composed effects are explicit; symbolic action operations
//! continue to treat an Optional or Result payload as ordinary data.
use super::specialised_arrays::{equivalent_canonical, Outcome};

#[test]
fn apply_result_keeps_the_first_failure_and_replays_only_reached_effects() {
    equivalent_canonical(
        r#"
<< "act" : effects

inc => + . 1z
funcs(run:b): !((z->z)^s) := ! =>
    before := ! print "function"
    ? run (^1 &inc) (^0 "first")
argument(run:b): !(z^s) := ! =>
    before := ! print "argument"
    ? run (^1 4z) (^0 "second")

apply: !((z->z)^s) -> !(z^s) -> !(z^s) := &effects.ap_result
stopped := @ (@ apply (funcs 0b)) (argument 0b)
second := @@ apply (funcs 1b, argument 0b)
both := effects.ap_result (funcs 1b) (argument 1b)

!^ =>
    ! print "constructed"
    ! print (! stopped)
    ! print (! second)
    ! print (! both)
    ! print (! stopped)
"#,
        Outcome::Ok(concat!(
            "constructed\nfunction\nerr first\n",
            "function\nargument\nerr second\n",
            "function\nargument\nok 5\n",
            "function\nerr first\n",
        )),
        &[],
    );
}

#[test]
fn optional_actions_force_only_reached_work_and_do_not_unwrap_callback_payloads() {
    equivalent_canonical(
        r#"
<< "act" : effects

inc: z -> z => + . 1z
visit(x:z): !?z := ! =>
    before := ! print x
    ? (> x 0z) (?1 x) ?0
fallback(x:z): !?z := ! =>
    before := ! print "bound"
    ?1 (+ x 10z)
nested(x:z): !z := ! =>
    before := ! print "nested forced"
    x
seen(x:?z):z := ?? 99z x

mapped: !?(!z) := effects.map_optional &nested (visit 1z)
bind : (z->!?z) -> !?z -> !?z := &effects.bind_optional
bound := @ (@ bind &fallback) (visit 0z)
rows := effects.traverse_optional &visit [2z 0z 3z]
empty : [!?z] := []
callable : !?(z->z) := effects.pure (?1 &inc)
no_callable : !?(z->z) := effects.pure ?0
collect(xs:[!?z]): !?[z] := effects.collect_optional xs
tacit_map : !?z -> !?z => effects.map_optional inc

!^ =>
    ! print "constructed"
    m := ! mapped
    ! print (?+ m)
    ! print (! (?! m))
    ! print (! bound)
    ! print (! rows)
    ! print (! collect empty)
    ! print (! effects.ap_optional no_callable (visit 101z))
    ! print (! effects.ap_optional callable (visit 5z))
    ! print (! tacit_map (visit 8z))
    ! print (! (@: &seen (visit 0z)))
"#,
        Outcome::Ok(concat!(
            "constructed\n1\n1b\nnested forced\n1\n",
            "0\n?0\n2\n0\n?0\n?1 []\n",
            "?0\n5\n?1 6\n8\n?1 9\n0\n99\n",
        )),
        &[],
    );
}

#[test]
fn collect_preserves_failure_and_never_reaches_later_prebuilt_actions() {
    equivalent_canonical(
        r#"
<< "act"

visit(x:z): !(z^s) := ! =>
    before := ! print x
    ? (= x 0z) (^0 "missing") (^1 x)
optional(x:z): !?z := ! =>
    before := ! print x
    ? (= x 0z) ?0 (?1 x)

collect: [!(z^s)] -> !([z]^s) := &act.collect_result
optional_collect: [!?z] -> !?[z] := &act.collect_optional
plans := [visit 2z visit 0z visit 3z]
optional_plans := [optional 7z optional 0z optional 9z]
empty: [!(z^s)] := []

!^ =>
    ! print "constructed"
    ! print (! (@ collect plans))
    ! print (! (@ optional_collect optional_plans))
    ! print (! act.collect_result empty)
    ! print (! (@ collect plans))
"#,
        Outcome::Ok("constructed\n2\n0\nerr missing\n7\n0\n?0\nok []\n2\n0\nerr missing\n"),
        &[],
    );
}
