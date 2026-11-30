use super::fixture::{rejects_canonical, Fixture};
use crate::support::{configure_execution, script_command};

fn all_execution_modes(source: &str, expected: &str) {
    all_fixture_modes(&Fixture::canonical(source), expected);
}

fn all_fixture_modes(fixture: &Fixture, expected: &str) {
    let check = fixture.cli("check", "");
    assert!(check.status.success(), "{check:?}");
    for mode in [
        &["--canonical-syntax"][..],
        &["--canonical-syntax", "run-hir"][..],
    ] {
        for generic in [false, true] {
            let mut cmd = script_command(fixture.path(), mode.iter().copied(), "main.flx");
            configure_execution(&mut cmd, generic, &[]);
            let output = cmd.output().unwrap();
            assert!(
                output.status.success() && output.stderr.is_empty(),
                "{output:?}"
            );
            assert_eq!(
                output.stdout,
                expected.as_bytes(),
                "{mode:?}, generic={generic}"
            );
        }
    }
}

#[test]
fn binds_and_pure_locals_see_earlier_names_and_agree_with_expanded_forms() {
    all_execution_modes(
        r#"
x := 70z
optional := context[z ; x: ?1 2z, y: ?1 (+ x 3z), z := + x y]
expanded : ?z := @>> (\x -> @>> (\y -> @1 (+ x y)) (?1 (+ x 3z))) (?1 2z)
sequences := context[(x, z) ; x: [2z 3z], y := + x 1z, z: .. 1z y]
uses_outer := context[x ; x: ?1 (+ x 1z)]
!^ =>
    ! print (optional, expanded, x)
    ! print sequences
    ! print uses_outer
"#,
        "(?1 7, ?1 7, 70)\n[(2, 1) (2, 2) (2, 3) (3, 1) (3, 2) (3, 3) (3, 4)]\n?1 71\n",
    );
}

#[test]
fn absence_and_result_failure_skip_later_generators_and_projection() {
    all_execution_modes(
        r#"
none : ?z := ?0
first : z^s := ^0 "first"
some(x:z):z^s := ^1 (+ x 5z)
bomb(x:z):z := // x 0z
optional := context[bomb y ; x: none, y: ?1 (bomb x)]
failed := context[bomb y ; x: first, y: some (bomb x)]
okay := context[+ x y ; x: some 2z, y: some x]
!^ =>
    ! print (optional, failed, okay)
"#,
        "(?0, err first, ok 19)\n",
    );
}

#[test]
fn action_construction_is_suspended_repeatable_and_does_not_unwrap_inner_results() {
    all_execution_modes(
        r#"
initial : !z := ! =>
    notice := ! print "first"
    2z

step(x:z):!z := ! =>
    notice := ! print x
    + x 3z

wrong : !(z^s) := ! =>
    ^0 "payload"

continue_with(payload:z^s):!z := ! =>
    notice := ! print payload
    8z

planned := context[(x, y) ; x: initial, y: step x]
payload := context[(x, y) ; x: wrong, y: continue_with x]
!^ =>
    ! print "constructed"
    ! print (! planned)
    ! print (! planned)
    ! print (! payload)
"#,
        "constructed\nfirst\n2\n(2, 5)\nfirst\n2\n(2, 5)\nerr payload\n(err payload, 8)\n",
    );
}

#[test]
fn context_constructor_evidence_remains_checked_and_polymorphic() {
    all_execution_modes(
        r#"
pair(source:~m[~a], next:~a -> ~m[~b]):~m[(~a,~b)] | monad ~m :=
    context[(x, y) ; x: source, y: @ next x]

option_step(x:z):?z := ?1 (+ x 1z)
result_step(x:z):z^s := ^1 (+ x 2z)
!^ =>
    ! print (pair (?1 3z) &option_step, pair (result_step 3z) &result_step)
"#,
        "(?1 (3, 4), ok (5, 7))\n",
    );
}

#[test]
fn nominal_transformer_contexts_and_formatter_keep_the_same_meaning() {
    let fixture = Fixture::canonical(
        r#"
<< "./optional-t.flx" : ot
<< "./result-t.flx" : rt

from : ot.optional_t[[_], z] := ot.wrap [?1 2z ?0 ?1 6z]
pairs := context[(x,y) ; x: from, y: ot.wrap [?1 (+ x 1z)]]

acquire : !(z^s) := ! =>
    notice := ! print "acquired"
    ^0 "missing"

cannot_continue(x: z): rt.result_t[!_, s, z] := rt.pure (// x 0z)
stopped := context[+ x y ; x: rt.wrap acquire, y: cannot_continue x]

!^ =>
    ! print (ot.unwrap pairs)
    ! print "constructed"
    ! print (! (rt.unwrap stopped))
"#,
    );
    for (file, source) in [
        (
            "optional-t.flx",
            include_str!("../../examples/modules/effects/optional-t.flx"),
        ),
        (
            "optional-transformer.flx",
            include_str!("../../examples/modules/effects/optional-transformer.flx"),
        ),
        (
            "result-t.flx",
            include_str!("../../examples/modules/effects/result-t.flx"),
        ),
        (
            "result-transformer.flx",
            include_str!("../../examples/modules/effects/result-transformer.flx"),
        ),
    ] {
        fixture.write(file, source);
    }
    let expected = "[?1 (2, 3) ?0 ?1 (6, 7)]\nconstructed\nacquired\nerr missing\n";
    all_fixture_modes(&fixture, expected);
    let formatted = fixture.cli("fmt", "");
    assert!(formatted.status.success(), "{formatted:?}");
    let formatted = String::from_utf8(formatted.stdout).unwrap();
    assert_eq!(formatted.matches("context[").count(), 2);
    fixture.write("main.flx", &formatted);
    assert_eq!(fixture.cli("fmt", "").stdout, formatted.as_bytes());
    all_fixture_modes(&fixture, expected);
}

#[test]
fn a_lexically_bound_context_name_still_calls_a_normal_comprehension_operand() {
    all_execution_modes(
        r#"
context(xs:[z]):z := +/ xs
ordinary := context[x ; x: [1z 2z 3z]]
!^ =>
    ! print ordinary
"#,
        "6\n",
    );
}

#[test]
fn an_embedded_tacit_comprehension_consumes_only_its_own_operand_span() {
    all_execution_modes(
        r#"
pair : () -> ?z -> z -> (?z,z) => @, context[x ; x: $2] $3
through_capture => @, @= context[+ x 1z ; x: ?1 7z] _
!^ =>
    ! print (pair () (?1 2z) 9z, through_capture 10z)
"#,
        "((?1 2, 9), (?1 8, 10))\n",
    );
}

#[test]
fn missing_named_or_compatible_context_evidence_and_implicit_guards_are_rejected() {
    for (source, error) in [
        ("bad := context[x ; ?1 1z]\n", "requires a named generator"),
        ("bad := context[x ; x: ?1 1z, 1b]\n", "do not admit guards"),
        (
            "bad := context[x ; x: ?1 1z ; 1b]\n",
            "do not admit postselection",
        ),
        (
            "bad := context[x ; x: ?1 1z, x := 2z]\n",
            "duplicate comprehension binding",
        ),
        (
            "bad := context[x ; x: 1z]\n",
            "needs a concrete supported context",
        ),
        ("bad := context[(x,y) ; x: ?1 1z, y: [x]]\n", "E0200"),
        (
            "one : z^s := ^1 1z\ntwo : z^n := ^1 2z\nbad := context[(x,y) ; x: one, y: two]\n",
            "incompatible error type",
        ),
    ] {
        rejects_canonical(source, &[error]);
    }
}
