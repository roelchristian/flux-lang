use crate::support::{canonical_flux, TempDir};

fn run(source: &str, expected: &str) {
    let script = TempDir::with_script("flux-comprehensio", "comprehensio.flx", source);
    for mode in [&["check"][..], &["run-hir"][..], &[][..]] {
        let out = canonical_flux()
            .current_dir(script.path())
            .args(mode)
            .arg("comprehensio.flx")
            .output()
            .expect("invoke Flux CLI");
        assert!(
            out.status.success(),
            "{mode:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            if mode == ["check"] { "" } else { expected },
            "{mode:?}"
        );
    }
}

#[test]
fn comprehension_expectation_reaches_empty_source_and_numeric_projection() {
    run(
        r#"
zero : [z] := [. ; []]
one : [n] := [1 ; [1z] ; == . 1n]
squares => [[(* . .)] ; .]
!^ =>
    ! print zero
    ! print one
    ! print squares [1z 3z]
"#,
        "[]\n[1]\n[[1] [9]]\n",
    );
}

#[test]
fn explicit_execution_and_failure_propagation_in_source_stay_in_the_lexical_action() {
    run(
        r#"
source : ![z] := ! =>
    [1z 2z 3z]
read : !([z]^s) := ! =>
    ^1 [4z 5z]
sequence : !([z]^s) := !^ =>
    [* . . ; ^? ! read]
!^ =>
    ! print [* . . ; ! source]
    ! print (! sequence)
"#,
        "[1 4 9]\nok [16 25]\n",
    );
}

#[test]
fn named_qualifiers_bind_in_written_order_without_capturing_outer_bindings() {
    run(
        r#"
x := 19z
y := 3z
pairs := [(x, y) ; x: [2z 4z], < x y, y: .. 1z x]
offset := [y ; x: [2z 4z], y := + x y]
!^ =>
    ! print (pairs, offset, x, y)
"#,
        "([(2, 1) (2, 2)], [5 7], 19, 3)\n",
    );
}

#[test]
fn attached_comprehension_openers_do_not_reserve_lexical_callable_names() {
    run(
        r#"
stream(xs:[z]):z := +/ xs
context(xs:[z]):z := +/ xs
left := stream[x ; x: [1z 2z]]
right := context[x ; x: [3z 4z]]
!^ =>
    ! print (left, right)
"#,
        "(3, 7)\n",
    );
}
