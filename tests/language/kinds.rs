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
