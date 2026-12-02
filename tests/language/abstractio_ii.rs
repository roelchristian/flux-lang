use super::fixture::{rejects_canonical, Fixture};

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
    Fixture::new(source).accepts("", "(5, 15)\n");
}
