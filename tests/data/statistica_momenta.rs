use super::specialised_arrays::{equivalent, Outcome};

#[test]
fn momenta_checked_description_defines_empty_population_and_quantile_semantics() {
    equivalent(
        r#"
<< stat
empty:[q] := []
small := stat.describe [10z 10z 10z 10z]
ordinary := stat.describe [1q 2q 4q 5q]
!^ =>
    ! print stat.describe empty
    ! print (.count small, .mean small, .variance small, .sd small, .q1 small, .median small, .q3 small)
    ! print (.count ordinary, .mean ordinary, .variance ordinary, .min ordinary, .max ordinary, .q1 ordinary, .median ordinary, .q3 ordinary)
"#,
        Outcome::Ok(concat!(
            "{count := 0; mean := ?0; variance := ?0; sd := ?0; min := ?0; max := ?0; q1 := ?0; median := ?0; q3 := ?0}
",
            "(4, ?1 10, ?1 0, ?1 0, ?1 10, ?1 10, ?1 10)
",
            "(4, ?1 3, ?1 5/2, ?1 1, ?1 5, ?1 7/4, ?1 3, ?1 17/4)
",
        )),
        &[],
    );
}

#[test]
fn momenta_reals_keep_exact_binary64_moments_without_altering_existing_statistics() {
    equivalent(
        r#"
<< arr
<< stat
samples := [1e100r -1e100r 1e-300r]
strided := arr.diag (form [3n 3n] [1e100r 0r 0r 0r -1e100r 0r 0r 0r 1e-300r])
report := stat.describe strided
!^ =>
    ! print (== .mean report (stat.mean samples), == .variance report (stat.var samples), == .sd report (stat.sd samples), == .median report (stat.median samples))
"#,
        Outcome::Ok(
            "(1b, 1b, 1b, 1b)
",
        ),
        &[],
    );
}

#[test]
fn momenta_grouped_record_keeps_group_order_and_existing_layout() {
    equivalent(
        include_str!("../../tests/fixtures/statistics/grouped-summary.flx"),
        Outcome::Ok(
            "([B A], [?1 3 ?1 4], [?1 4 ?1 4], [?1 3 ?1 4])
",
        ),
        &[],
    );
}

#[test]
fn momenta_does_not_replace_guarded_exact_centering_with_raw_sums() {
    equivalent(
        r#"
<< stat
!^ =>
    ! print .mean (stat.describe [10z 10z 10z 10z])
"#,
        Outcome::Ok(
            "?1 10
",
        ),
        &[("FLUX_MAX_EXACT_BITS", "4")],
    );
}

#[test]
fn momenta_merges_full_and_partial_real_chunks_in_the_public_operation() {
    equivalent(
        r#"
<< stat
sample := :r (form [513n] (.. 1z 513z))
report := stat.describe sample
!^ =>
    ! print (.count report, .mean report, == .variance report (stat.var sample), == .sd report (stat.sd sample))
"#,
        Outcome::Ok("(513, ?1 257, 1b, 1b)\n"),
        &[],
    );
}
