use super::script::Script;

#[test]
fn deferred_row_types_resolve_in_explicit_signatures_across_source_modules() {
    let fixture = Script::new(
        "flux-tabula-query-interface",
        "main.flx",
        r#"
<< "query";
<< "observations.flx" : source;
items:#source.observation := #[source.observation { valid := 1b; level := 7z; } source.observation { valid := 0b; level := 3z; }];
plan:query[source.observation] := source.filtered items;
!^{ ! print source.materialize plan; };
"#,
    );
    fixture.write(
        "observations.flx",
        r#"
<< "query" : q0
>> (observation, filtered, materialize)
observation :: { valid:b, level:z }
filtered(x:#observation):query[observation] := q0.filter &.valid (q0.from x)
materialize(x:query[observation]):#observation := q0.run x
"#,
    );
    fixture.accepts("#[{valid := 1b; level := 7}]\n");
}

#[test]
fn symbolic_query_filter_and_sorts_stay_deferred_with_stable_key_order() {
    use super::specialised_arrays::{equivalent_canonical, Outcome};

    equivalent_canonical(
        r#"
<< "query"
row ::
    slot : n
    valid : b
    label : s
rows:#row := #[
    row {slot := 2n, valid := 1b, label := "a"}
    row {slot := 1n, valid := 0b, label := "skip"}
    row {slot := 1n, valid := 1b, label := "b"}
    row {slot := 2n, valid := 1b, label := "c"}
]
plan := ?: &.valid (query.from rows)
asc : (row -> n) -> query[row] -> query[row] := &>:
unsafe(row:row):b := = (// 1n 0n) 0n
deferred := ?: &unsafe (query.from rows)
!^ =>
    ! print .label (query.run (@@ asc (&.slot, plan)))
    ! print .label (query.run (<: &.slot plan))
"#,
        Outcome::Ok("[b a c]\n[a c b]\n"),
        &[],
    );
}
