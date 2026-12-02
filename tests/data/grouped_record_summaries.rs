use super::specialised_arrays::{equivalent_canonical as equivalent, Outcome};
use crate::support::{canonical_flux, reject_script, TempDir};

#[test]
fn flat_grouping_orders_authored_fields_and_retains_existing_nested_grouping() {
    equivalent(
        r#"
rows := #[.{account := "b", period := 2n, accrual := 1.20d}
    .{account := "a", period := 1n, accrual := 2.10d}
    .{account := "b", period := 2n, accrual := 3.40d}
    .{account := "b", period := 1n, accrual := -1.00d}]
flat := =:/[.account .period]{accrued := +/ .accrual, count := #} rows
rollup => =:/[.account .period]{accrued := +/ .accrual, count := #}
one := =:/[.account]{accrued := +/ .accrual} rows
nested := =:/ (.account, .period) (+/ .accrual) rows
!^ =>
    ! print (:# flat, == flat (rollup rows))
    ! print (.account one, .accrued one)
    ! print (.key nested, .summary nested)
"#,
        Outcome::Ok("([{account := b; period := 2; accrued := 4.60; count := 2} {account := a; period := 1; accrued := 2.10; count := 1} {account := b; period := 1; accrued := -1.00; count := 1}], 1b)\n([b a], [3.60 2.10])\n([(b, 2) (a, 1) (b, 1)], [4.60 2.10 -1.00])\n"),
        &[],
    );
}

#[test]
fn empty_grouping_keeps_closed_structure_and_skips_summaries() {
    equivalent(
        r#"
rows:#.{account:s, amount:z} := #[]
report: #.{account:s, count:n, danger:z} := =:/[.account]{count := #, danger := // 1z 0z} rows
!^ =>
    ! print (.account report, .count report, .danger report)
"#,
        Outcome::Ok("([], [], [])\n"),
        &[],
    );
}

#[test]
fn duplicate_labels_and_overlapping_summary_names_are_rejected() {
    for (text, diagnostic) in [
        (
            "=:/[.id .nested.id]{count := #} rows",
            "duplicate grouped key label `id`",
        ),
        (
            "=:/[.id]{id := #} rows",
            "conflicts with an existing key or summary",
        ),
        (
            "=:/[.id]{count := #, count := #} rows",
            "conflicts with an existing key or summary",
        ),
        ("=:/[.id]{} rows", "requires at least one summary"),
        (
            "=:/[]{count := #} rows",
            "requires one or more key selectors",
        ),
        ("=:/[.1]{count := #} rows", "needs a final named field"),
    ] {
        let source = format!(
            "rows := #[.{{id := 1z, nested := .{{id := 2z}}}}]\n!^ =>\n    ! print (# ({text}))\n"
        );
        let temp = TempDir::with_script("flat-group-reject", "test.flx", &source);
        reject_script(&temp, "test.flx", &[diagnostic]);
    }
}

#[test]
fn formatter_preserves_the_attached_grouped_record_shape() {
    let source = "rows := #[.{id:=1z}]\n!^ =>\n    ! print (=:/[.id]{count:=#} rows)\n";
    let fixture = TempDir::with_script("flat-group-format", "test.flx", source);
    let formatted = canonical_flux()
        .current_dir(fixture.path())
        .args(["fmt", "test.flx"])
        .output()
        .unwrap();
    assert!(formatted.status.success(), "{formatted:?}");
    let formatted = String::from_utf8(formatted.stdout).unwrap();
    assert!(formatted.contains("=:/[.id]{"), "{formatted}");
    fixture.write("formatted.flx", formatted);
    let checked = canonical_flux()
        .current_dir(fixture.path())
        .args(["run-hir", "formatted.flx"])
        .output()
        .unwrap();
    assert!(checked.status.success(), "{checked:?}");
}

#[test]
fn captures_are_constructed_even_when_no_group_is_summarized() {
    equivalent(
        r#"
rows:#.{id:z} := #[]
!^ =>
    ! print "before"
    ! print (=:/[.id]{captured := (@= // 1z 0z)} rows)
"#,
        Outcome::fault("before\n", &["division by zero"]),
        &[],
    );
}
