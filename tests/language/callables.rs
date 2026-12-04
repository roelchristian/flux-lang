//! Callable declaration, direct application, tuple application and source order.
use super::fixture::{rejects, rejects_canonical, Fixture};
use crate::support::flux;

#[test]
fn calls_tacit_reference_and_lambda_declarations_directly_or_as_values() {
    Fixture::new(
        r#"
square/1 := (& =>
    @* * . .
)
sum/2:z->z->z := &+
shift/2:z->z->z := (\x -> \y -> + (* 2z x) y)
same/2:z->z->z := &sum
ordinary(x,y:z):z := + (* 2z x) y
! =>
    (^ =>
        ^? ! print (square 6z,@ &square 7z,sum 2z 3z,@@ &sum (4z,5z),/ 12z 3z)
        ^? ! print (shift 4z 3z,ordinary 4z 3z,same 1z 5z)
        ()
    )
"#,
    )
    .accepts("", "(36, 49, 5, 9, 4)\n(11, 11, 6)\n");
}

#[test]
fn full_signature_resolves_declared_arity_and_keeps_residual_arrows() {
    Fixture::new(
        r#"
increment/1:z->z->z := &+
combine/2:s->z->z->(s,z) := \label -> \a -> \b -> (label,+ a b)
! =>
    (^ =>
        ^? ! print (@ (increment 2z) 3z, @ (combine "sum" 4z) 5z)
        ()
    )
"#,
    )
    .accepts("", "(5, (sum, 9))\n");
}

#[test]
fn calls_forward_and_recursive_declarations_in_lexical_scopes() {
    Fixture::new(
        r#"
first := later 3z 4z
later/2:z->z->z := &+
tree[~a] ::
    | leaf ~a
    | branch tree[~a] tree[~a]
total/1:tree[z]->z := \t -> (?= t =>
    leaf x : x
    branch l r : + (total l) (total r)
)
local(x:z):z := (=>
    advance/1:z->z := \y -> later x y
    before := advance 1z
    advance before
)
! =>
    (^ =>
        ^? ! print (first,total (branch (leaf 2z) (leaf 3z)),local 8z)
        ()
    )
"#,
    )
    .accepts("", "(7, 5, 17)\n");
}

#[test]
fn numeric_qualifiers_and_open_rows_reinstantiate_per_call() {
    Fixture::new(
        r#"
square/1:~a->~a | num ~a := (& =>
    @* * . .
)
get/1:.{ value:~a, | ~r }->~a := &.value
! =>
    (^ =>
        ^? ! print (square 3n,square 0.5q,square 1.20d,
            get .{value:=7n,label:="one"},get .{flag:=1b,value:="two"})
        ()
    )
"#,
    )
    .accepts("", "(9, 1/4, 1.4400, 7, two)\n");
}

#[test]
fn qualified_export_keeps_arity_in_direct_and_first_class_calls() {
    let fixture = Fixture::new(
        r#"
<< "ops.flx" : m
! =>
    (^ =>
        ^? ! print (m.add 3z 4z,@ (m.curried 5z) 6z,@@ &m.add (2z,9z))
        ()
    )
"#,
    );
    fixture.write(
        "ops.flx",
        r#"
>> (add,curried)
add/2:z->z->z := &+
curried/1:z->z->z := &+
"#,
    );
    fixture.accepts("", "(7, 11, 11)\n");
    let out = flux()
        .current_dir(fixture.path())
        .args(["interface", "ops.flx"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let interface = String::from_utf8_lossy(&out.stdout);
    assert!(
        interface.contains("callable/2 add") && interface.contains("callable/1 curried"),
        "{interface}"
    );
}

#[test]
fn effects_in_call_operands_run_once_and_in_source_order() {
    Fixture::new(
        r#"
<< "io"
pair/2:?s->?s->(?s,?s) := \a -> \b -> (a,b)
! =>
    (^ =>
        p := pair (^? ! io.readln) (^? ! io.readln)
        rest := ^? ! io.readln
        ^? ! print (p,rest)
        ()
    )
"#,
    )
    .accepts("left\nright\nafter\n", "((?1 left, ?1 right), ?1 after)\n");
}

#[test]
fn cannot_infer_an_exported_signature() {
    let fixture = Fixture::new("<< \"ops.flx\" : m\n! =>\n    ()\n");
    fixture.write("ops.flx", ">> (add)\nadd/2 := &+");
    let out = fixture.cli("check", "");
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && error.contains("signature"),
        "{error}"
    );
}

#[test]
fn validates_adjacency_arity_and_signature_boundary() {
    for source in [
        "f /1 := &+",
        "f/ 1 := &+;",
        "f/0 := &+",
        "f/9999999999999999999999999 := &+",
        "f/1n := &+;",
    ] {
        rejects(source, &["main.flx:1:"]);
    }
    rejects("f/2:z->z := &+", &["argument domains"]);
    rejects("f/3 := &+", &["main.flx:1:"]);
    rejects("f/2:z->z->z := &+\nx := f 1z", &["operand"]);
}

#[test]
fn diagnostic_uses_the_real_file_and_rhs_span() {
    let fixture = Fixture::new(
        r#"
<< "ops.flx" : m
! =>
    ()
"#,
    );
    fixture.write("ops.flx", ">> (bad)\n\nbad/1:z->s := &-:\n");
    let out = fixture.cli("check", "");
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success()
            && error.contains("ops.flx:3:")
            && error.contains("&-:")
            && error.contains('^'),
        "{error}"
    );
}

#[test]
fn formatting_preserves_adjacent_callable_headers_and_execution() {
    let fixture = Fixture::new(
        "plus/2:z->z->z:=&+\n! =>\n    (^ =>\n        ^? ! print plus 3z 4z\n        ()\n    )\n",
    );
    let formatted = fixture.cli("fmt", "");
    assert!(
        formatted.status.success(),
        "{}",
        String::from_utf8_lossy(&formatted.stderr)
    );
    let source = String::from_utf8(formatted.stdout).unwrap();
    assert!(source.starts_with("plus/2"), "{source}");
    Fixture::new(&source).accepts("", "7\n");
}

#[test]
fn all_direct_operands_finish_before_the_rhs_is_applied() {
    let fixture = Fixture::new(
        r#"
force/2:z->()->z := \a -> (=>
    absent:?z := ?0
    bad := ?! absent
    \b -> + a bad
)
! =>
    (^ =>
        unused := force 1z (^? ! print "second operand ran")
        ()
    )
"#,
    );
    assert!(fixture.cli("check", "").status.success());
    for mode in ["run-hir", ""] {
        let out = fixture.cli(mode, "");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && error.contains("unwrap ?0"),
            "{error}"
        );
        assert_eq!(out.stdout, b"second operand ran\n", "{mode}");
    }
}

#[test]
fn registered_callbacks_reify_lexical_callables_sections_and_selectors() {
    let f = Fixture::canonical(
        r#"
<< "opt" : optional
<< "./lib.flx" : lib
sq => * . .
ns := [1z 2z 3z]
!^ =>
    ! print (@: sq ns)
    ! print (@: (* _ 2z) ns)
    ! print (?: (> . 1z) ns)
    ! print (@/ + ns)
    ! print (@: .amount [.{amount := 7z} .{amount := 3z}])
    ! print (optional.map lib.inc (?1 4z))
    ! print (@: (.a, .b) [.{a := 1z, b := 2z}])
"#,
    );
    f.write("lib.flx", ">> (inc)\ninc : z -> z => + . 1z\n");
    f.accepts("", "[1 4 9]\n[2 4 6]\n[2 3]\n?1 6\n[7 3]\n?1 5\n[(1, 2)]\n");
}

#[test]
fn shadowed_value_and_grouped_function_computations_keep_their_meaning() {
    Fixture::canonical(
        r#"
inc => + . 1z
make(k:z) := &(+ . (@= k))
!^ =>
    inc := &(+ . 9z)
    ! print (@: inc [1z])
    ! print (@: (make 3z) [4z])
    ! print (@: (\ x -> + x 2z) [4z])
"#,
    )
    .accepts("", "[10]\n[7]\n[6]\n");
}

#[test]
fn counted_application_is_lexical_and_preserves_tuple_spread_order() {
    Fixture::canonical(
        r#"
f(x:z,y:z,z:z):z := + x (* y z)
through_holes => @@2 - _ _
!^ =>
    callee := &f
    ! print (@@3 callee 1z 2z 3z)
    ! print (== (@@2 (- _ _) 6z 1z) (@@ &- (6z, 1z)))
    ! print through_holes 10z 3z
"#,
    )
    .accepts("", "7\n1b\n7\n");
}

#[test]
fn counted_application_rejects_invalid_arity_and_missing_operands() {
    rejects_canonical("bad := @@0 &+\n", &["arity from 2 to 64"]);
    rejects_canonical("bad := @@2n &+ 1z 2z\n", &["unsuffixed arity"]);
    rejects_canonical("bad := @@2 &+ 1z\n", &["missing operand 3 of 3", "@@2"]);
}

#[test]
fn counted_application_and_sections_survive_formatting() {
    let source = "value := @@2 (+ _ _) 2z 3z\nmapped := @: (* _ 2z) [1z 2z]\n";
    let formatted = flux_lang::format_source(source).expect("format Brevitas expressions");
    assert!(formatted.contains("@@2"));
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    Fixture::canonical(&format!("{formatted}!^ =>\n    ! print (value, mapped)\n"))
        .accepts("", "(5, [2 4])\n");
}

#[test]
fn counted_application_evaluates_all_operands_before_invocation_in_source_order() {
    Fixture::canonical(
        r#"
return_after(x: (), y: ()): z := 7z
!^ =>
    ! print (@@2 return_after (^? ! print "left") (^? ! print "right"))
"#,
    )
    .accepts("", "left\nright\n7\n");
}

#[test]
fn ordinary_apply_and_tuple_apply_admit_grouped_computed_callees() {
    let source = r#"
make(k:z): z -> z := \x -> + x k
make_pair(k:z): z -> z -> z := \x -> \y -> + k (+ x y)
!^ =>
    ! print (@ (make 2z) 3z, @@ (make_pair 4z) (5z, 6z))
"#;
    Fixture::canonical(source).accepts("", "(5, 15)\n");
}
