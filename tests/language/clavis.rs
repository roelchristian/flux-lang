use super::fixture::{rejects_canonical, Fixture};

#[test]
fn attached_keys_keep_sort_group_and_first_representative_order() {
    Fixture::canonical(include_str!(
        "../fixtures/consummatio/attached-keyed-pipeline.flx"
    ))
    .accepts(
        "",
        include_str!("../fixtures/consummatio/attached-keyed-pipeline.stdout"),
    );
}

#[test]
fn qualified_join_shares_a_projection_without_changing_two_key_form() {
    Fixture::canonical(include_str!(
        "../fixtures/consummatio/attached-keyed-join.flx"
    ))
    .accepts(
        "",
        include_str!("../fixtures/consummatio/attached-keyed-join.stdout"),
    );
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
    Fixture::canonical(include_str!(
        "../fixtures/consummatio/attached-keyed-hole.flx"
    ))
    .accepts(
        "",
        include_str!("../fixtures/consummatio/attached-keyed-hole.stdout"),
    );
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
