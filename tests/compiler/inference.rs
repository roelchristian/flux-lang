use super::{run_script, script};
use std::fs;

fn works(source: &str, expected: &str) {
    let fixture = script("inference", source);
    let checked = run_script(&fixture, &["check"]);
    assert!(
        checked.status.success() && checked.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    let outcome = run_script(&fixture, &["run-hir"]);
    assert!(
        outcome.status.success() && outcome.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&outcome.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&outcome.stdout), expected);
}

fn rejected(source: &str, fragment: &str) -> String {
    rejected_with_code(source, "E0200", fragment)
}

fn rejected_with_code(source: &str, code: &str, fragment: &str) -> String {
    let result = run_script(&script("inference", source), &["check"]);
    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    assert!(
        !result.status.success() && result.stdout.is_empty(),
        "{stderr}\n{source}"
    );
    assert!(
        stderr.contains(code) && stderr.contains(fragment),
        "{stderr}\n{source}"
    );
    stderr
}

#[test]
fn generalizes_nonexpansive_closures_and_tacit_values_independently() {
    works(
        r#"
identity:~a->~a := \x -> x
square := (& =>
    @* * . .
)
alias := square
! =>
    (^ =>
        ^? ! print (@ identity 1z,@ identity "s",@ alias 3n,@ alias 0.5q,@ alias 1.20d)
        ()
    )
"#,
        "(1, s, 9, 1/4, 1.4400)\n",
    );
}

#[test]
fn expansive_bindings_keep_weak_types_and_cannot_claim_universal_signatures() {
    rejected(
        r#"
id(x) := x
weak := @ &id &id
i := @ weak 1z
s := @ weak "s"
"#,
        "cannot unify",
    );
    let error = rejected(
        r#"
id(x) := x
claimed:~a->~a := @ &id &id
only_one := @ claimed 1z
"#,
        "value restriction",
    );
    assert!(error.contains("test.flx:3:"), "{error}");
    works(
        r#"
id(x) := x
specialized:z->z := @ &id &id
! =>
    (^ =>
        ^? ! print @ specialized 7z
        ()
    )
"#,
        "7\n",
    );
}

#[test]
fn declared_schemes_check_rigidity_and_captured_variables() {
    rejected("specialized(x:~a):~a := + x 1z", "annotated type variable");
    rejected(
        r#"
outer(f) := (=>
    pretend(x:~a):~a := @ f x
    pretend "s"
)
"#,
        "escapes",
    );
    rejected("missing(x:~a):~a := * x x", "lacks");
}

#[test]
fn recursive_headers_are_monomorphic_in_the_group_and_generalize_afterwards() {
    works(
        r#"
walk(k:n,x:~a):~a := (? =>
    = k 0n : x
    _ : walk (- k 1n) x
)
! =>
    (^ =>
        ^? ! print (walk 3n 7z,walk 2n "still s")
        ()
    )
"#,
        "(7, still s)\n",
    );
    rejected("infinite(x) := infinite [x]", "occurs check");
}

#[test]
fn named_higher_order_and_tacit_numeric_composition_share_domains() {
    works(
        r#"
square(x:~a):~a | num ~a := * x x
apply(f,x) := @ f x
tacit := (& =>
    @* * . .
)
! =>
    (^ =>
        ^? ! print (square 1.20d,apply &square 1.20d,@ tacit 1.20d)
        ()
    )
"#,
        "(1.4400, 1.4400, 1.4400)\n",
    );
}

#[test]
fn an_expansive_export_cannot_be_specialized_by_its_consumer() {
    let fixture = script(
        "inference",
        r#"<< "lib.flx" : lib
value := @ lib.claimed 7z
! =>
    ()
"#,
    );
    fs::write(
        fixture.join("lib.flx"),
        r#">> (claimed)
id(x) := x
claimed:~a->~a := @ &id &id
"#,
    )
    .unwrap();
    let out = run_script(&fixture, &["check"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success()
            && stderr.contains("lib.flx:3:")
            && stderr.contains("value restriction"),
        "{stderr}"
    );
}

#[test]
fn type_conflicts_show_the_expected_and_inferred_types_at_the_operand() {
    let stderr = rejected("ok := 0z\nwrong:s := 7z\n", "cannot unify");
    for detail in ["test.flx:2:12:", "expected: s", "actual: z"] {
        assert!(stderr.contains(detail), "{detail}: {stderr}");
    }
}

#[test]
fn fallible_action_operations_cannot_change_their_error_type() {
    rejected_with_code(
        r#"
<< "act"
old:!(z^s) := act.pure (^0 "first")
next(x:z):!(z^z) := act.pure (^1 x)
out := act.bind_result &next old
"#,
        "E0402",
        "incompatible error type",
    );
    rejected(
        r#"
<< "act"
next(x:z):!(z^s) := act.pure (^1 x)
out:!([z]^z) := act.traverse_result &next [1z]
"#,
        "cannot unify",
    );
    rejected_with_code(
        r#"
<< "act"
bind:(z->!(s^s))->!(z^z)->!(s^s) := &act.bind_result
"#,
        "E0402",
        "incompatible error type",
    );
    rejected(
        r#"
<< "act"
traverse:(z->!(s^s))->[z]->!([s]^z) := &act.traverse_result
"#,
        "cannot unify",
    );
}

#[test]
fn unannotated_fallible_action_references_generalize_payloads_and_error() {
    works(
        r#"
<< "act"
bind := &act.bind_result
traverse := &act.traverse_result
double(x:z):!(z^s) := act.pure (^1 (+ x x))
decode(x:s):!(s^z) := act.pure (^1 x)
bad:!(z^s) := act.pure (^0 "first")
good:!(s^z) := act.pure (^1 "good")
! =>
    a := ! print (! (@@ bind (&double, bad)))
    b := ! print (! (@@ bind (&decode, good)))
    c := ! print (! (@@ traverse (&double, [7z 8z])))
    d := ! print (! (@@ traverse (&decode, ["a" "b"])))
    ()
"#,
        "err first\nok good\nok [14 16]\nok [a b]\n",
    );
}
