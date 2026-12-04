//! Observable contracts for raw and nominal action contexts: application,
//! traversal, recovery, replay, cancellation and typed failure boundaries.
use super::specialised_arrays::{equivalent_canonical, Outcome};
use flux_lang::{
    hir_eval,
    parser::parse,
    semantic::{prepare, Mode},
    CancellationToken, OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::io;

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

#[test]
fn optional_application_short_circuits_after_callable_effects_and_replays() {
    equivalent_canonical(
        r#"
<< "act" : effects

inc(x: z): z := + x 1z
none_fn : !(?(z -> z)) := ! =>
    mark := ! print "optional function"
    ?0
some_fn : !(?(z -> z)) := ! =>
    mark := ! print "optional callable"
    ?1 &inc
oarg : !(?z) := ! =>
    mark := ! print "optional argument"
    ?1 10z

absent := effects.ap_optional none_fn oarg
present := effects.ap_optional some_fn oarg

!^ =>
    ! print "constructed"
    ! print (! absent)
    ! print (! present)
    ! print (! absent)
"#,
        Outcome::Ok(concat!(
            "constructed\n",
            "optional function\n?0\noptional callable\noptional argument\n?1 11\noptional function\n?0\n",
        )),
        &[],
    );
}

#[test]
fn optional_application_preserves_an_action_returned_by_the_callback() {
    equivalent_canonical(
        r#"
<< "act"

later(x: z): !z := ! =>
    mark := ! print "deferred callback result"
    + x 1z
fn : !(?(z -> !z)) := act.pure (?1 &later)
arg : !(?z) := act.pure (?1 7z)
plan := act.ap_optional fn arg

!^ =>
    result := ! plan
    ! print "not forced"
    nested := ?! result
    ! print (! nested)
"#,
        Outcome::Ok("not forced\ndeferred callback result\n8\n"),
        &[],
    );
}

struct Host {
    paths: Vec<String>,
    cancel_at: Option<(&'static str, CancellationToken)>,
}
impl RuntimeInput for Host {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.paths.push(path.to_owned());
        if let Some((at, token)) = &self.cancel_at {
            if path == *at {
                token.cancel();
            }
        }
        if path == "missing" {
            return Err(io::Error::new(io::ErrorKind::NotFound, "test missing"));
        }
        Ok(OpenedInput {
            reader: Box::new(io::Cursor::new(path.as_bytes().to_vec())),
            byte_len: Some(path.len() as u64),
        })
    }
}

const COLLECT_DECLS: &str = r#"
<< "act"
<< "io"
<< "res"

lookup(path: s): !(?s) := ! =>
    got := ! io.read path
    res.optional got

result_plan := act.collect_result [io.read "left" io.read "missing" io.read "right"]
optional_plan := act.collect_optional [lookup "left" lookup "missing" lookup "right"]
"#;

#[test]
fn collecting_suspended_actions_replays_only_the_prefix_through_failure() {
    let source = format!(
        "{COLLECT_DECLS}\n!^ =>\n    r1 := ! result_plan\n    o1 := ! optional_plan\n    r2 := ! result_plan\n    o2 := ! optional_plan\n    ! print (^+ r1, ?+ o1, ^+ r2, ?+ o2)\n"
    );
    let parsed = parse(&source).unwrap();
    let ready = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let mut host = Host {
            paths: Vec::new(),
            cancel_at: None,
        };
        let mut output = Vec::new();
        hir_eval::run_with_host_options(
            ready.hir(),
            &mut host,
            &mut io::empty(),
            &[],
            &mut output,
            RuntimeOptions {
                optimize,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            host.paths,
            ["left", "missing", "left", "missing", "left", "missing", "left", "missing"]
        );
        assert_eq!(output, b"(0b, 0b, 0b, 0b)\n");
    }
}

#[test]
fn cancellation_during_composed_collection_cannot_be_converted_to_absence_or_typed_failure() {
    for plan in ["result_plan", "optional_plan"] {
        let source = format!(
            "{COLLECT_DECLS}\n!^ =>\n    ! print \"before\"\n    done := ! {plan}\n    ! print \"unreachable\"\n"
        );
        let parsed = parse(&source).unwrap();
        let ready = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let token = CancellationToken::new();
            let mut host = Host {
                paths: Vec::new(),
                cancel_at: Some(("left", token.clone())),
            };
            let mut output = Vec::new();
            let error = hir_eval::run_with_host_cancellation(
                ready.hir(),
                &mut host,
                &mut io::empty(),
                &[],
                &mut output,
                RuntimeOptions {
                    optimize,
                    ..Default::default()
                },
                &token,
            )
            .unwrap_err();
            assert_eq!(host.paths, ["left"], "{plan}");
            assert_eq!(output, b"before\n", "{plan}");
            assert_eq!(error.message, "R0001: execution cancelled");
        }
    }
}

#[test]
fn nominal_result_actions_use_checked_symbolic_dispatch_and_delayed_recovery() {
    equivalent_canonical(
        r#"
<< "actres" : effect

inc : z -> z => + . 1z
source(x:z): !(z^s) := ! =>
    before := ! print ("source", x)
    ? (> x 0z) (^1 x) (^0 "missing")
read(x:z): actres[s,z] := effect.wrap (source x)
twice(x:z): !z := ! =>
    before := ! print ("twice", x)
    * x 2z
step(x:z): actres[s,z] := effect.lift (twice x)
recover(x:s): actres[z,z] := effect.pure (:z (# x))
fixed: actres[s,z] := @1 4z
parts: actres[s,z->z] := @1 &inc
compose := @>. &step &read
map: (z->z) -> actres[s,z] -> actres[s,z] := &@:
bound := @>> &step fixed
mapped := @ (@ map &inc) (read 2z)
applied := @:: parts fixed
recovered := effect.recover &recover (read 0z)
recovered_success := effect.recover &recover (read 3z)

!^ =>
    ! print "constructed"
    ! print (! effect.unwrap (@ compose 0z))
    ! print (! effect.unwrap bound)
    ! print (! effect.unwrap mapped)
    ! print (! effect.unwrap applied)
    ! print (! effect.unwrap recovered)
    ! print (! effect.unwrap recovered_success)
"#,
        Outcome::Ok(concat!(
            "constructed\n(source, 0)\nerr missing\n",
            "(twice, 4)\nok 8\n(source, 2)\nok 3\nok 5\n",
            "(source, 0)\nok 7\n(source, 3)\nok 3\n",
        )),
        &[],
    );
}

#[test]
fn nominal_optional_traverse_collect_and_recovery_preserve_order_and_boundaries() {
    equivalent_canonical(
        r#"
<< "actopt" : maybe
<< "act"

step(x:z): actopt[z] := maybe.wrap (! =>
    before := ! print ("step", x)
    ? (> x 0z) (?1 x) ?0
)
default(u:()): actopt[z] := maybe.lift (! =>
    before := ! print "fallback"
    8z
)
raw : !?z := act.pure ?0
none : actopt[z] := maybe.from_optional ?0
planned := @>/ &step [2z 0z 9z]
collected := @// [step 4z none step 10z]
recovered := maybe.recover &default (step 0z)
ordinary := @>/ (&(maybe.unwrap step)) [2z 0z 9z]
wrapped: actopt[?z] := @1 (?1 7z)

!^ =>
    ! print "constructed"
    ! print (! maybe.unwrap planned)
    ! print (! maybe.unwrap collected)
    ! print (! maybe.unwrap recovered)
    ! print (! ordinary)
    ! print (! maybe.unwrap wrapped)
    ! print (! raw)
"#,
        Outcome::Ok(concat!(
            "constructed\n(step, 2)\n(step, 0)\n?0\n",
            "(step, 4)\n?0\n(step, 0)\nfallback\n?1 8\n",
            "(step, 2)\n(step, 0)\n(step, 9)\n[?1 2 ?0 ?1 9]\n",
            "?1 ?1 7\n?0\n",
        )),
        &[],
    );
}

#[test]
fn nominal_action_must_be_explicitly_unwrapped_before_forcing() {
    for source in [
        "<< \"actopt\"\nwrapped : actopt[z] := @1 1z\n!^ =>\n    ! wrapped\n",
        "<< \"actres\"\nwrapped : actres[s,z] := @1 1z\n!^ =>\n    ! wrapped\n",
        "<< \"actopt\"\n<< \"act\"\nraw : !(?z) := act.pure ?0\nx := actopt.unwrap raw\n",
        "<< \"actres\"\n<< \"actopt\"\nr : actres[s,z] := @1 1z\nx := actopt.unwrap r\n",
    ] {
        let parsed = parse(source).unwrap();
        assert!(prepare(&parsed, Mode::Script).is_err());
    }
}

#[test]
fn explicit_recovery_does_not_catch_fatal_errors() {
    for (module, wrap_type, raw_type, terminal, handler_input) in [
        ("actres", "actres[s,z]", "!(z^s)", "^1 (// 1z 0z)", "s"),
        ("actopt", "actopt[z]", "!(?z)", "?1 (// 1z 0z)", "()"),
    ] {
        let source = format!(
            r#"
<< "{module}" : effect

fallback(x: {handler_input}): {wrap_type} := effect.lift (! =>
    before := ! print "unreachable handler"
    8z
)
source : {raw_type} := ! =>
    before := ! print "source"
    {terminal}
recovered := effect.recover &fallback (effect.wrap source)
!^ =>
    ! print "constructed"
    ! print (! effect.unwrap recovered)
"#
        );
        equivalent_canonical(
            &source,
            Outcome::Fault {
                stdout: "constructed\nsource\n",
                diagnostic: &["division by zero", "R0001"],
            },
            &[],
        );
    }
}

#[test]
fn constructor_witnesses_select_composed_plans_without_changing_the_fixed_error() {
    equivalent_canonical(
        r#"
<< "actres" : result
<< "actopt" : optional

keep(x: ~m[~a]): ~m[~a] := x
through/2 : (~a->~b) -> ~m[~a] -> ~m[~b] | functor ~m => @:
follow/2 : (~a->~m[~b]) -> ~m[~a] -> ~m[~b] | monad ~m => @>>
inject(x: ~a): ~m[~a] | applicative ~m := @1 x
visit(f: ~a->~m[~b], xs: [~a]): ~m[[~b]] | traversal ~m := @>/ f xs

inc : z -> z => + . 1z
checked(x:z): actres[s,z] := result.pure (+ x 1z)
observe(x:z): actopt[z] := optional.wrap (! =>
    before := ! print ("checked", x)
    ? (> x 0z) (?1 x) ?0
)

exact : actres[s,z] := inject 5z
present : actopt[z] := inject 8z
apply_result : (z->z) -> actres[s,z] -> actres[s,z] := &through
sequence := visit &observe [4z 0z 9z]
yes := follow &checked (@ (@ apply_result &inc) exact)
value := through &inc (keep present)

!^ =>
    ! print "constructed"
    ! print (! result.unwrap yes)
    ! print (! optional.unwrap value)
    ! print (! optional.unwrap sequence)
"#,
        Outcome::Ok("constructed\nok 7\n?1 9\n(checked, 4)\n(checked, 0)\n?0\n"),
        &[],
    );
}

#[test]
fn a_constructor_witness_cannot_change_the_error_parameter_between_uses() {
    let parsed = parse(
        r#"
<< "actres"

choose(f: z->~m[z], x: ~m[z]): ~m[z] | monad ~m := @>> f x
start : actres[s,z] := actres.pure 1z
next(x:z): actres[n,z] := actres.pure x
wrong := choose &next start
"#,
    )
    .unwrap();
    assert!(prepare(&parsed, Mode::Script).is_err());
}

#[test]
fn abstract_traversal_preserves_single_payload_structures_for_nominal_actions() {
    equivalent_canonical(
        r#"
<< "actres" : result
<< "actopt" : optional

visit(f: ~a->~m[~b], xs: ?~a): ~m[?~b] | traversal ~m := @>/ f xs
sequence(x: (~m[~a])^~e): ~m[~a^~e] | traversal ~m := @// x

observe(x:z): actopt[z] := optional.wrap (! =>
    before := ! print ("observe", x)
    ? (> x 0z) (?1 x) ?0
)
absent : ?z := ?0
preserve := visit &observe absent
short := visit &observe (?1 0z)
present := visit &observe (?1 2z)
good : actres[s,z] := @1 3z
bad_value : z^s := ^0 "inner"
bad : actres[s,z] := result.from_result bad_value
source_missing : (actres[s,z])^z := ^0 5z
source_present : (actres[s,z])^z := ^1 good
effect_missing : (actres[s,z])^z := ^1 bad

!^ =>
    ! print "constructed"
    ! print (! optional.unwrap preserve)
    ! print (! optional.unwrap short)
    ! print (! optional.unwrap present)
    ! print (! result.unwrap (sequence source_missing))
    ! print (! result.unwrap (sequence source_present))
    ! print (! result.unwrap (sequence effect_missing))
"#,
        Outcome::Ok(concat!(
            "constructed\n?1 ?0\n(observe, 0)\n?0\n(observe, 2)\n?1 ?1 2\n",
            "ok err 5\nok ok 3\nerr inner\n",
        )),
        &[],
    );
}
