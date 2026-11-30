//! Constructor heads are quantified without conflating them with value types or row tails.
use super::fixture::Fixture;
use crate::support::canonical_flux;

#[test]
fn unary_constructor_arguments_are_reinstantiated_across_contexts() {
    let fixture = Fixture::canonical(
        r#"
<< "act"
<< "res"

keep(x: ~m[~a]): ~m[~a] := x
nest(x: ~m[~m[~a]]): ~m[~m[~a]] := x
link(f: ~m[~a] -> ~m[~b], g: ~m[~b] -> ~m[~c], x: ~m[~a]): ~m[~c] :=
    @ g (@ f x)

first(x: ?z): ?[z] := ?1 [?! x]
second(x: ?[z]): ?n := ?1 (# (?! x))
reference : [z] -> [z] := &keep
action : !z := act.pure 9z
outcome : z^s := ^0 "preserved"
nested : ?(?z) := ?1 (?1 3z)

!^ =>
    ! print (keep (?1 7z), @ reference [2z 5z], keep outcome)
    ! print (nest nested, link &first &second (?1 1z))
    ! print (! (keep action))
"#,
    );
    fixture.accepts("", "(?1 7, [2 5], err preserved)\n(?1 ?1 3, ?1 1)\n9\n");
}

#[test]
fn unary_nominal_heads_and_exported_schemes_keep_their_own_identity() {
    let fixture = Fixture::canonical(
        r#"
<< "shapes.flx" : shapes
<< "identity.flx" : poly

typed : shapes.box[z] -> shapes.box[z] := &poly.keep
input := shapes.wrap 11z

!^ =>
    ! print (shapes.get (poly.keep input), shapes.get (@ typed input))
    ! print (poly.keep (?1 "other context"))
"#,
    );
    fixture.write(
        "shapes.flx",
        r#"
>> (box, wrap, get)

box[~a] ::
    | boxed ~a

wrap(x: ~a): box[~a] := boxed x
get(x: box[~a]): ~a := ?= x =>
    boxed item : item
"#,
    );
    fixture.write("identity.flx", ">> (keep)\nkeep(x: ~m[~a]): ~m[~a] := x\n");
    fixture.accepts("", "(11, 11)\n?1 other context\n");
    let out = canonical_flux()
        .current_dir(fixture.path())
        .args(["interface", "identity.flx"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let interface = String::from_utf8(out.stdout).unwrap();
    assert!(interface.contains("callable/1 keep"), "{interface}");
    assert!(
        interface.contains("[~") && interface.contains("->"),
        "{interface}"
    );
}

#[test]
fn constructor_kinds_and_head_equality_are_checked_not_guessed() {
    for source in [
        "bad(x: ~m[~a, ~b]): ~m[~a, ~b] := x\n",
        "bad(x: ~m): ~m[z] := x\n",
        "bad(x: .{value:z, | ~m}): ~m[z] := x\n",
        "bad/1 : ~m[z] -> ~m[z] | eq ~m := &.\n",
        "keep(x: ~m[~a]): ~m[~a] := x\ny := keep 7z\n",
        "keep(x: ~m[~a]): ~m[~a] := x\ny := keep (7z, 7z)\n",
        concat!(
            "pair(x: ~m[~a], y: ~m[~b]): (~m[~a], ~m[~b]) := (x, y)\n",
            "bad := pair (?1 7z) [7z]\n",
        ),
        concat!(
            "pair(x: ~m[~a], y: ~m[~b]): (~m[~a], ~m[~b]) := (x, y)\n",
            "first : z^s := ^1 7z\n",
            "second : z^z := ^0 8z\n",
            "bad := pair first second\n",
        ),
        concat!(
            "pair(x: ~m[~a], y: ~m[~b]): (~m[~a], ~m[~b]) := (x, y)\n",
            "cyclic(x: ~m[z]): (z^~m[z], ~m[z]) :=\n",
            "    f : z^~m[z] := ^1 7z\n",
            "    pair f x\n",
        ),
    ] {
        let output = Fixture::canonical(source).cli("check", "");
        assert!(!output.status.success(), "accepted {source}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!error.is_empty() && !error.contains("panicked"), "{error}");
    }
}

const KIND_MODULE: &str = r#">> (optional_t, pack, unpack, carrier, suspend, value_of)
<< "act"

optional_t[~m/1, ~a] ::
    value : ~m[?~a]

carrier[~m/1, ~a] ::
    | held ~m[~a]

pack(x: ~m[?~a]): optional_t[~m, ~a] := optional_t =>
    value := x

unpack(x: optional_t[~m, ~a]): ~m[?~a] := .value x

suspend(x: ~m[~a]): carrier[~m, ~a] := held x

value_of(x: z): optional_t[!_, z] := pack (act.pure (?1 x))
"#;

#[test]
fn explicitly_kinded_nominals_round_trip_through_aliased_modules() {
    let fixture = Fixture::canonical(
        r#"<< "act"
<< "./types.flx" : first
<< "./types.flx" : second

effect : !?z := act.pure (?1 11z)
bag : first.optional_t[!_, z] := first.pack effect
read : second.optional_t[!_, z] -> !?z := &second.unpack

many : first.optional_t[[_], z] := first.pack [?1 3z ?1 4z]
deferred : second.carrier[!_, ?z] := first.suspend effect
open(x: first.carrier[~m, ~a]): ~m[~a] := ?= x =>
    first.held value : value
replay(x: ~a^~e): ~a^~e := open (first.suspend x)
failure : z^s := ^0 "kept"

!^ =>
    ^? ! print (! (@ read bag), second.unpack many, ! (open deferred))
    ^? ! print (replay failure)
    ^? ! print (! (first.unpack (second.value_of 13z)))
"#,
    );
    fixture.write("types.flx", KIND_MODULE);
    fixture.accepts("", "(?1 11, [?1 3 ?1 4], ?1 11)\nerr kept\n?1 13\n");
}

#[test]
fn formatting_preserves_constructor_parameter_adjacency() {
    let formatted = flux_lang::format_source(KIND_MODULE).unwrap();
    assert!(formatted.contains("optional_t[~m/1, ~a]"));
    assert_eq!(formatted, flux_lang::format_source(&formatted).unwrap());
}

#[test]
fn two_nominal_head_slots_compose_without_synthesizing_a_type_lambda() {
    let fixture = Fixture::canonical(
        r#"<< "act"

compose[~f/1, ~g/1, ~a] ::
    value : ~f[~g[~a]]

wrap(x: ~f[~g[~a]]): compose[~f, ~g, ~a] := compose =>
    value := x

unwrap(x: compose[~f, ~g, ~a]): ~f[~g[~a]] := .value x
inner : !?z := act.pure (?1 8z)
value : compose[!_, ?_, z] := wrap inner

! =>
    ! print (! (unwrap value))
"#,
    );
    fixture.accepts("", "?1 8\n");
}

#[test]
fn nominal_constructor_slots_reject_wrong_arity_kind_and_head_reuse() {
    let fixture_prefix = "wrapper[~f/1, ~a] ::\n    value : ~f[~a]\n";
    for (source, diagnostic) in [
        (
            "bad[~f/2] ::\n    value : z\n".to_owned(),
            "only an adjacent /1",
        ),
        (
            "bad[~f/1] ::\n    value : ~f\n".to_owned(),
            "unary constructor kind, not an ordinary type",
        ),
        (
            "bad[~a] ::\n    value : ~a[z]\n".to_owned(),
            "cannot be a unary constructor",
        ),
        (
            format!("{fixture_prefix}bad(x: wrapper[z, z]): z := 1z\n"),
            "a unary constructor slot expects",
        ),
        (
            format!("{fixture_prefix}bad(x: ~f): wrapper[~f, z] := x\n"),
            "not a unary constructor variable",
        ),
        (
            concat!(
                "slot[~f/1] ::\n    value : ~f[z]\n",
                "keep(x: ~m[~a]): ~m[~a] := x\n",
                "bad(x: slot[?_]): slot[?_] := keep x\n",
            )
            .to_owned(),
            "cannot unify unary constructor application",
        ),
        (
            format!("{fixture_prefix}bad(x: wrapper[?_, z]): wrapper[[_], z] := x\n"),
            "distinct unary constructor heads",
        ),
    ] {
        let output = Fixture::canonical(&source).cli("check", "");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && stderr.contains(diagnostic),
            "{source}\n{stderr}"
        );
    }
}
