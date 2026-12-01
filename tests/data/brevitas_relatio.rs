use flux_lang::run_source;

#[test]
fn same_key_joins_reuse_one_key_across_schemas_and_preserve_multiplicity() {
    let source = r#"
lhs := #[.{id := 1z, debit := 3z} .{id := 2z, debit := 5z}]
rhs := #[.{id := 1z, credit := 7z} .{id := 1z, credit := 8z}]
inner := *=: .id lhs rhs
left := *?: .id lhs rhs
from_left => *?: .id rhs
compound := *=: (.id, .id) lhs rhs
!^ =>
    ! print (# inner, # left, .id .1 left, # from_left lhs, # compound)
"#;
    assert_eq!(
        run_source(source).unwrap().stdout,
        "(2, 3, [1 1 2], 3, 2)\n"
    );
}

#[test]
fn grouped_reduction_retains_keys_and_stable_group_order() {
    let source = r#"
rows := #[.{city := "b", amount := 1z} .{city := "a", amount := 2z} .{city := "b", amount := 3z}]
out := =:/ .city (+/ .amount) rows
sum_by_city => =:/ .city (+/ .amount)
report := =:/ .city .{total := +/ .amount, count := #} rows
!^ =>
    ! print (.key out, .summary out, .summary sum_by_city rows)
    ! print (.summary.total report, .summary.count report)
"#;
    assert_eq!(
        run_source(source).unwrap().stdout,
        "([b a], [4 2], [4 2])\n([4 2], [2 1])\n"
    );
}

#[test]
fn grouped_reduction_preserves_empty_typed_layout() {
    let source = r#"
rows:#.{city:s, amount:z} := #[]
out := =:/ .city (+/ .amount) rows
!^ =>
    ! print (.key out, .summary out)
"#;
    assert_eq!(run_source(source).unwrap().stdout, "([], [])\n");
}

#[test]
fn shared_projection_keys_have_independent_nominal_layouts() {
    let source = r#"
lr ::
    id : z
    debit : z
rr ::
    id : z
    credit : z
lhs := #[lr {id := 1z, debit := 3z}]
rhs := #[rr {id := 1z, credit := 7z}]
inner := *=: .id lhs rhs
compound := *=: (.id, .id) lhs rhs
!^ =>
    ! print (# inner, # compound)
"#;
    assert_eq!(run_source(source).unwrap().stdout, "(1, 1)\n");
}
