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
<< "query" : q0;
>> (observation, filtered, materialize);
observation :: { valid:b; level:z; };
filtered(x:#observation):query[observation] := q0.filter &.valid (q0.from x);
materialize(x:query[observation]):#observation := q0.run x;
"#,
    );
    fixture.accepts("#[{valid := 1b; level := 7}]\n");
}
