use flux_lang::run_source;

#[test]
fn projects_and_updates_without_changing_the_root_or_its_siblings() {
    let source = r#"
point ::
    value : z
    code : s
sample ::
    latest : point
original := sample {latest := point {value := 4z, code := "kept"}}
replaced := .= .latest.value 9z original
inc => + . 1z
updated := .@ .latest.value inc replaced
correct : sample -> sample => .@ .latest.value (+ _ 2z)
read : sample -> z := &.latest.value
tuple_path : (sample, z) -> z := &.1.latest.value
!^ =>
    ! print (.latest.value original, @ read replaced, .latest.value updated, .latest.code updated)
    ! print (.latest.value correct updated, @ tuple_path (original, 0z))
"#;
    assert_eq!(
        run_source(source).unwrap().stdout,
        "(4, 9, 10, kept)\n(12, 4)\n"
    );
}

#[test]
fn record_puns_and_field_projections_keep_source_order_and_labels() {
    let source = r#"
site := "north"
slot := 2z
point := .{site, slot}
first := .{site := "south", level := 3z}
second := .{site := "east", level := 4z}
result := #[.{.site, millimetres := .level} ; [first second]]
!^ =>
    ! print (.site point, .slot point, .site result, .millimetres result)
"#;
    assert_eq!(
        run_source(source).unwrap().stdout,
        "(north, 2, [south east], [3 4])\n"
    );
}

#[test]
fn structural_paths_do_not_implicitly_unwrap_or_change_field_types() {
    for invalid in [
        "v := .= .x \"no\" .{x := 1z}",
        "v := .= .x.missing 2z .{x := .{value := 1z}}",
        "v := .x.value .{x := ?1 .{value := 1z}}",
        "v := .{missing}",
        "x := 1z\nv := .{x, x}",
    ] {
        assert!(run_source(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn bundled_edits_preserve_independent_paths_and_tacit_callback_scopes() {
    let source = r#"
original := .{nested := .{a := 1z, b := 2z}, keep := "sibling"}
replacement := .={nested.a := 3z, nested.b := 4z} original
edit => .@{nested.a := (+ _ 2z), nested.b := (- 9z _)}
value_edit := &(.@{nested.a := (+ _ 6z)})
updated := edit replacement
!^ =>
    ! print (.nested.a original, .nested.b original, .keep updated)
    ! print (.nested.a updated, .nested.b updated)
    ! print (.nested.a (@ value_edit original))
"#;
    assert_eq!(
        run_source(source).unwrap().stdout,
        "(1, 2, sibling)\n(5, 5)\n7\n"
    );
}

#[test]
fn bundled_edits_reject_duplicate_and_ancestor_paths_in_both_orders() {
    for (bundle, diagnostic) in [
        (".={x.y := 3z, x.y := 4z}", "overlapping paths"),
        (".={x := .{y := 3z}, x.y := 4z}", "overlapping paths"),
        (".@{x.y := +, x := .}", "overlapping paths"),
        (".={}", "at least one field"),
    ] {
        let source = format!("v := {bundle} .{{x := .{{y := 1z}}}}\n");
        let error = run_source(&source).unwrap_err();
        assert!(error.to_string().contains(diagnostic), "{source}: {error}");
    }
    assert!(run_source("v := .={x := \"wrong\"} .{x := 1z}").is_err());
}

#[test]
fn tacit_products_share_input_but_preserve_explicit_function_values() {
    let source = r#"
summarize : [z] -> .{count:n, total:z, callback:[z] -> z} => .{count := #, total := +/, callback := &+/}
describe : [z] -> (n, z, [z] -> z) => (#, +/, &+/)
position => (.x, .y, .z)
value_record := summarize [1z 2z 3z]
value_pair := describe [4z 5z]
typed_sum(xs:[z]):z := +/ xs
mapped := @: (typed_sum, &typed_sum) [[1z 2z] [3z 4z]]
!^ =>
    ! print (.count value_record, .total value_record, @ (.callback value_record) [7z 8z])
    ! print (.1 value_pair, .2 value_pair, @ (.3 value_pair) [3z 4z])
    ! print (position .{x := 1z, y := 2z, z := 3z})
    ! print (@: .1 mapped)
"#;
    assert_eq!(
        run_source(source).unwrap().stdout,
        "(3, 6, 15)\n(2, 9, 7)\n(1, 2, 3)\n[3 7]\n"
    );
}

#[test]
fn nested_record_selection_keeps_structure_and_uses_no_lexical_puns() {
    let source = r#"
amount := 999z
select => .{amount, customer.{id, address.{city}}, date}
source := .{customer := .{id := 42z, address := .{city := "Manila", zip := 54z}}, amount := 3z, date := "today", unused := 9z}
selected := select source
!^ =>
    ! print (.amount selected, .customer.id selected, .customer.address.city selected, .date selected)
"#;
    assert_eq!(
        run_source(source).unwrap().stdout,
        "(3, 42, Manila, today)\n"
    );
}

#[test]
fn edit_operands_and_root_are_evaluated_once_in_authored_order() {
    let source = r#"
mark(message:s, value:~a): !~a := ! =>
    logged := ! print message
    value
!^ =>
    result := .={first := ! (mark "first" 7z), second := ! (mark "second" 8z)} (! (mark "root" .{first := 0z, second := 0z}))
    ! print (.first result, .second result)
"#;
    assert_eq!(
        run_source(source).unwrap().stdout,
        "first\nsecond\nroot\n(7, 8)\n"
    );
}

#[test]
fn formatting_preserves_attached_structural_punctuation() {
    let source = r#"
pick => .{nested.{a}, tail}
v := .={nested.a.value := 4z} .{nested := .{a := .{value := 1z}}, tail := 7z}
!^ =>
    ! print (.nested.a.value (pick v))
"#;
    let formatted = flux_lang::format_source(source).unwrap();
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    assert_eq!(run_source(&formatted).unwrap().stdout, "4\n");
}
