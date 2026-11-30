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
