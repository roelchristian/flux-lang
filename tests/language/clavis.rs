use super::fixture::{rejects_canonical, Fixture};

#[test]
fn attached_keys_keep_sort_group_and_first_representative_order() {
    Fixture::canonical(
        r#"
rows := [
    .{id := 2z, slot := 4z}
    .{id := 1z, slot := 3z}
    .{id := 2z, slot := 1z}
    .{id := 1z, slot := 3z}
]
sorted => >:[.id, .slot]
unique => =.[.id]
groups := =:[.id] rows
old := =.[1z 2z 1z]
table := #: rows
!^ =>
    ! print (@: .slot (sorted rows), @: .slot (unique rows))
    ! print (@: .slot (?! .: 2z groups), @: .slot (=.[.id .slot] rows), old)
    ! print .slot (=.[.id] table)
"#,
    )
    .accepts("", "([3 3 1 4], [4 3])\n([4 1], [4 3 1], [1 2])\n[4 3]\n");
}

#[test]
fn qualified_join_shares_a_projection_without_changing_two_key_form() {
    Fixture::canonical(
        r#"
a := #[.{id := 1z, day := 2z, text := "left"} .{id := 2z, day := 1z, text := "unmatched"}]
b := #[.{id := 1z, day := 2z, tag := "one"} .{id := 1z, day := 3z, tag := "another"}]
match_id => *=[.id] b
keyed := *=[.id .day] a b
!^ =>
    ! print (# (match_id a), # keyed, # (*= .id .id a b), # (*?[.id] a b))
"#,
    )
    .accepts("", "(2, 1, 2, 3)\n");
}

#[test]
fn attached_keys_format_without_displacing_the_qualifier() {
    let source = "items := [.{id:=2z} .{id:=1z}]\nsorted := >:[.id] items\n";
    let formatted = flux_lang::format_source(source).unwrap();
    assert!(formatted.contains(">:[.id]"));
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
}

#[test]
fn attached_distinct_infers_the_tacit_source_and_space_preserves_a_bracket_operand() {
    Fixture::canonical(
        r#"
singleton : .{id:z} -> [z] => =. [.id]
qualified : [.{id:z}] -> [.{id:z}] => =.[.id] .
with_hole => =.[.id] _
rows := [.{id := 2z} .{id := 2z} .{id := 1z}]
!^ =>
    ! print (singleton .{id := 42z}, @: .id (qualified rows), @: .id (with_hole rows))
"#,
    )
    .accepts("", "([42], [2 1], [2 1])\n");
}

#[test]
fn a_bare_qualified_unary_operator_cannot_share_a_binary_tacit_body() {
    rejects_canonical(
        "bad => ( =.[.id], $2 )\n",
        &["conflicting tacit arity evidence"],
    );
}

#[test]
fn each_tuple_branch_contributes_arity_evidence() {
    Fixture::canonical("pair => ($1, $2)\n!^ =>\n    ! print pair 3z 4z\n").accepts("", "(3, 4)\n");
}
