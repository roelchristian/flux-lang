use crate::fixture::Fixture;

#[test]
fn counted_products_keep_flat_tuples_and_order_across_all_call_surfaces() {
    let source = r#"
zip_three => *.3
cross := &*:3
left := [1z 2z]
middle := ["a" "b"]
right := [1b 0b]
paired := *.3 left middle right
tacit := zip_three left middle right
crossed := @@ cross (left, middle, [1b])
empty : [(z,s,b)] := *:3 left [] right
!^ =>
    ! print (paired, tacit)
    ! print (crossed, empty)
"#;
    let expected = "([(1, a, 1b) (2, b, 0b)], [(1, a, 1b) (2, b, 0b)])\n([(1, a, 1b) (1, b, 1b) (2, a, 1b) (2, b, 1b)], [])\n";
    let fixture = Fixture::canonical(source);
    for mode in ["", "run-hir"] {
        fixture.accepts(mode, expected);
    }
    let formatted = flux_lang::format_source(source).unwrap();
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    Fixture::canonical(&formatted).accepts("run-hir", expected);
}

#[test]
fn counted_products_check_arity_shape_and_cardinality_without_truncation() {
    for (source, wanted, mode) in [
        (
            "!^ =>\n    ! print *.3 [1z] [2z] [3z 4z]\n",
            "equal lengths",
            "run-hir",
        ),
        (
            "!^ =>\n    ! print *:3 (.. 1z 100z) (.. 1z 100z) (.. 1z 100z)\n",
            "element limit",
            "run-hir",
        ),
        ("bad := *.1 [1z]\n", "unsuffixed width", "check"),
        ("bad := *:3z [1z] [2z] [3z]\n", "unsuffixed width", "check"),
        ("bad := *:3 [1z] 2z [3z]\n", "cannot unify", "check"),
    ] {
        let output = Fixture::canonical(source).cli(mode, "");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(wanted),
            "{source}: {error}"
        );
    }
}

#[test]
fn dictionary_entries_keep_insertion_order_and_dependent_stages() {
    let source = r#"
counts := #{"second": 4z, "first": 2z, "third": 1z}
ordered := [(key, value) ; (key, value): counts]
mapped := [(key, multiplied) ; (key, value): counts, multiplied := * value 3z, > value 1z]
nested := [(key, value) ; unused: [()], (key, value): counts]
rowset := #[.{key, value} ; (key, value): counts]
again := #{key : value ; (key, value): counts}
!^ =>
    ! print (ordered, mapped, nested)
    ! print (.key rowset, .value rowset, again)
"#;
    let expected = "([(second, 4) (first, 2) (third, 1)], [(second, 12) (first, 6)], [(second, 4) (first, 2) (third, 1)])\n([second first third], [4 2 1], #{second : 4; first : 2; third : 1})\n";
    let fixture = Fixture::canonical(source);
    for mode in ["", "run-hir"] {
        fixture.accepts(mode, expected);
    }
}

#[test]
fn counted_product_operands_execute_once_in_written_order() {
    let source = r#"
source(label: s, item: z): !([z]^ioerr) := !^ =>
    ! print label
    [item]
!^ =>
    product := *.3 (^? ! (source "left" 1z)) (^? ! (source "middle" 2z)) (^? ! (source "right" 3z))
    ! print product
"#;
    let expected = "left\nmiddle\nright\n[(1, 2, 3)]\n";
    let fixture = Fixture::canonical(source);
    for mode in ["", "run-hir"] {
        fixture.accepts(mode, expected);
    }
}
