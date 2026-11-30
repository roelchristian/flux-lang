use super::fixture::Fixture;

fn with_grouping(source: &str) -> Fixture {
    let fixture = Fixture::canonical(source);
    fixture.write(
        "aggregation.flx",
        include_str!("../../examples/modules/abstractiones/aggregation.flx"),
    );
    fixture.write(
        "grouping.flx",
        include_str!("../../examples/modules/abstractiones/grouping.flx"),
    );
    fixture
}

#[test]
fn grouping_preserves_first_key_appearance_and_row_order_for_both_inputs() {
    with_grouping(
        r#"
<< "aggregation.flx" : a
<< "grouping.flx" : g

append(acc: s, item: (s, z)): s := + acc $"{.2 item}"
finish(text: s): s := $"[{text}]"

w : a.aggregation[(s, z), s, s] := a.aggregation =>
    initial := ""
    step := &append
    finish := &finish

rows := [("b", 2z) ("a", 1z) ("b", 3z) ("c", 7z) ("a", 9z)]
table := #: rows

!^ =>
    ! print g.group w &.1 rows
    ! print g.group_table w &.1 table
    ! print g.group w &.1 []
"#,
    )
    .accepts(
        "",
        "#{b : [23]; a : [19]; c : [7]}\n#{b : [23]; a : [19]; c : [7]}\n#{}\n",
    );
}

#[test]
fn grouping_stages_keys_before_any_summary_steps() {
    let fixture = with_grouping(
        r#"
<< "aggregation.flx" : a
<< "grouping.flx" : g

key(item: z): q := / 1z item
fail(state: z, item: z): z := ?! ?0
w : a.aggregation[z, z, z] := a.aggregation =>
    initial := 0z
    step := &fail
    finish := &(.)

!^ =>
    ! print g.group w &key [1z 0z]
"#,
    );
    for mode in ["", "run-hir"] {
        let result = fixture.cli(mode, "");
        let message = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && result.stdout.is_empty());
        assert!(message.contains("division by zero"), "{mode}: {message}");
        assert!(!message.contains("absent"), "{mode}: {message}");
    }
}

#[test]
fn grouping_requires_hashable_keys() {
    let fixture = with_grouping(
        r#"
<< "aggregation.flx" : a
<< "grouping.flx" : g

make_key(item: z): z -> z := &(.)
w : a.aggregation[z, z, z] := a.aggregation =>
    initial := 0z
    step := &+
    finish := &(.)

not_a_key := g.group w &make_key [1z]
"#,
    );
    let out = fixture.cli("check", "");
    let message = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(message.contains("does not satisfy hash"), "{message}");
}
