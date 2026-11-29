use super::specialised_arrays::{equivalent_canonical, Outcome};
use flux_lang::{
    parser::{parse_with_syntax, SyntaxPolicy},
    semantic::{prepare, Mode, Policy},
};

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
        let parsed = parse_with_syntax(source, SyntaxPolicy::Canonical).unwrap();
        assert!(prepare(&parsed, Mode::Script, Policy::TypedOnly).is_err());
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
visit(f: ~a->~m[~b], xs: [~a]): ~m[[~b]] | applicative ~m := @>/ f xs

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
    let parsed = parse_with_syntax(
        r#"
<< "actres"

choose(f: z->~m[z], x: ~m[z]): ~m[z] | monad ~m := @>> f x
start : actres[s,z] := actres.pure 1z
next(x:z): actres[n,z] := actres.pure x
wrong := choose &next start
"#,
        SyntaxPolicy::Canonical,
    )
    .unwrap();
    assert!(prepare(&parsed, Mode::Script, Policy::TypedOnly).is_err());
}

#[test]
fn abstract_traversal_preserves_single_payload_structures_for_nominal_actions() {
    equivalent_canonical(
        r#"
<< "actres" : result
<< "actopt" : optional

visit(f: ~a->~m[~b], xs: ?~a): ~m[?~b] | applicative ~m := @>/ f xs
sequence(x: (~m[~a])^~e): ~m[~a^~e] | applicative ~m := @// x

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
