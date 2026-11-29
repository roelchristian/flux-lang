//! Canonical contextual composition and collection.
use crate::support::{canonical_flux, TempDir};
use flux_lang::{hir_eval, lexer, parser, semantic, RuntimeOptions};

fn modes(source: &str, expected: &str) {
    let fixture = TempDir::with_script("flux-compositio", "main.flx", source);
    for args in [vec!["run-hir"], vec![]] {
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(args)
            .arg("main.flx")
            .output()
            .unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
    }
    let syntax = parser::SyntaxPolicy::Canonical;
    let formatted = flux_lang::format_source_with_syntax(source, syntax).unwrap();
    assert_eq!(
        flux_lang::format_source_with_syntax(&formatted, syntax).unwrap(),
        formatted
    );
    let parsed = parser::parse_with_syntax(&formatted, syntax).unwrap();
    let prepared = semantic::prepare(&parsed, semantic::Mode::Script, semantic::Policy::TypedOnly)
        .expect("typed HIR preparation");
    for optimize in [false, true] {
        assert_eq!(
            hir_eval::run_with_options(
                prepared.hir().unwrap(),
                RuntimeOptions {
                    optimize,
                    ..Default::default()
                },
            )
            .unwrap()
            .stdout,
            expected,
        );
    }
}

#[test]
fn kleisli_composition_resolves_all_existing_bind_contexts() {
    modes(
        r#"
option(x:z):?z := ? (> x 0z) (?1 (+ x 1z)) ?0
double(x:z):?z := ?1 (* x 2z)
invalid(x:z):?z := ?1 (// x 0z)
first(x:z):z^s := ^0 "first"
unused(x:z):z^s := ^1 (// x 0z)
expand(x:z):[z] := [x (+ x 1z)]
spread(x:z):[z] := [x (-: x)]
compose : (z -> ?z) -> (z -> ?z) -> z -> ?z := &@>.
named : z -> ?z => @>. double option
nested/2 : z -> z -> ?z => @>. double (option (+ $1 $2))
ordinary := @>. &double &option
declared/1 : z -> ?z := @>. &double &option
from_ref := @@ &@>. (&double, &option)
partial := @ &@>. &double
skips := @>. &invalid &option
throws := @>. &unused &first
seq := @>. &spread &expand
scope(x:z):?z :=
    pair := @>. &double &up
    up(y:z):?z := ?1 (+ y 9z)
    double(y:z):?z := ?1 (* y 3z)
    @ pair x
!^ =>
    ! print (@ ordinary 4z, named 4z, nested 2z 2z, @ from_ref 4z, declared 4z)
    ! print (@ (@ partial &option) 4z, @ (@ (@ compose &double) &option) 4z)
    ! print (@ skips 0z, @ throws 1z, @ seq 4z, scope 1z)
"#,
        "(?1 10, ?1 10, ?1 10, ?1 10, ?1 10)\n(?1 10, ?1 10)\n(?0, err first, [4 -4 5 -5], ?1 30)\n",
    );
}

#[test]
fn contextual_collection_selects_from_input_or_expected_output() {
    modes(
        r#"
wrapped : [z^s] := [^1 1z ^1 2z]
failures : [z^s] := [^0 "first" ^0 "second"]
optional_ref : [?z] -> ?[z] := &@//
collect : [z^s] -> [z]^s => @//
empty : ?[z] := @// []
!^ =>
    ! print (@// [?1 3z ?1 4z], @ optional_ref [?1 3z ?0], empty)
    ! print (collect wrapped, @// failures, @ &@// [?1 9z])
"#,
        "(?1 [3 4], ?0, ?1 [])\n(ok [1 2], err first, ?1 [9])\n",
    );
}

#[test]
fn construction_is_strict_and_action_payloads_are_never_implicitly_unwrapped() {
    modes(
        r#"
make_left(u:()) : !(z^s -> !z) := ! =>
    printed := ! print "left operand"
    &finish
make_right(u:()) : !(z -> !(z^s)) := ! =>
    printed := ! print "right operand"
    &start
start(x:z) : !(z^s) := ! =>
    printed := ! print "source"
    ^0 "kept"
finish(value:z^s) : !z := ! =>
    printed := ! print value
    12z
!^ =>
    saved := @>. (! make_left ()) (! make_right ())
    ! print "constructed"
    suspended := @ saved 7z
    stacked := @// [start 9z start 8z]
    ! print "suspended"
    ! print (! suspended)
    ! print (! suspended)
    ! print (! stacked)
"#,
        "left operand\nright operand\nconstructed\nsuspended\nsource\nerr kept\n12\nsource\nerr kept\n12\nsource\nsource\n[err kept err kept]\n",
    );
}

#[test]
fn ambiguity_effects_and_retired_tokens_do_not_change_semantics() {
    for (source, expected) in [
        ("x := @// []\n", "concrete supported context"),
        ("x := @// [[1z]]\n", "concrete supported context"),
        ("x := &@//\n", "concrete supported context"),
        ("x := &@>.\n", "concrete supported context"),
        (
            "a(x:z): z^s := ^1 x\nb(x:z): z^z := ^1 x\nx := @>. &a &b\n",
            "unify",
        ),
        (
            "a(x:z): !z := ! =>\n    x\nb(x:z): !(z^s) := ! =>\n    ^1 x\nc := @>. &a &b\n",
            "unify",
        ),
        ("x := @> 1z\n", "retired I/O operator"),
    ] {
        let fixture = TempDir::with_script("flux-compositio", "main.flx", source);
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(["check", "main.flx"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(expected),
            "{source}: {error}"
        );
    }
    let canonical: Vec<_> = lexer::lex_canonical("@>. @// @>")
        .unwrap()
        .into_iter()
        .map(|t| t.text)
        .collect();
    let historical: Vec<_> = lexer::lex("@>. @// @>")
        .unwrap()
        .into_iter()
        .map(|t| t.text)
        .collect();
    assert_eq!(canonical, ["@>.", "@//", "@>"]);
    assert_eq!(historical, ["@>", ".", "@", "//", "@>"]);
}
