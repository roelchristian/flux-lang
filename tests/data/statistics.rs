//! Statistical semantics: exact summaries, dense representations and probability.
//! Numerical and resource witnesses stay beside the public operations they guard.

use super::specialised_arrays::{equivalent, Outcome};

mod descriptive {
    use super::{equivalent, Outcome};

    #[test]
    fn checked_statistics_preserve_exactness_and_accept_rank_one_views() {
        equivalent(
        r#"
<< "stat" : s0
m:[z]->?q := &s0.mean
v:array[q]->?q := &s0.var
xs := [1z 2z 6z]
arr := form [3n] [1q 2q 6q]
!^ =>
    ! print (@ m xs, @ v arr, s0.vars xs, s0.quantile (/ 1q 4q) xs)
    ! print (s0.cov xs xs, s0.rank [2z 1z 2z 4z], s0.wmean [1z 0z 2z] xs)
    ! print (s0.rollsum 2n arr, s0.lag 1n xs, s0.ewma (/ 1q 2q) xs)
"#,
        Outcome::Ok("(?1 3, ?1 14/3, ?1 7, ?1 3/2)\n(?1 14/3, [5/2 1 5/2 4], ?1 13/3)\n([3 8], [?0 ?1 1 ?1 2], [1 3/2 15/4])\n"),
        &[],
    );
    }

    #[test]
    fn prelude_and_legacy_namespace_statistics_keep_their_checked_contracts() {
        equivalent(
            r#"
<< "stat"
<< "stats" : old
<< "statistics" : older
exact := [1.20d 2.40d 3.60d]
reals := [10000000000000000r 10000000000000002r]
median : ?q := med exact
variance : ?q := var exact
older_sd : ?r := old.sd reals
modern_sd : ?r := stat.sd reals
modern_mean : ?r := stat.mean (form [3n] [1r 2r 6r])
!^ =>
    ! print (avg exact, stat.avg exact, old.mean exact, older.avg exact, stat.mean exact, modern_mean)
    ! print (median, stat.median exact, variance, stat.var exact)
    ! print (pct 25n exact, stat.pct 25n exact, older.pct 25n exact, stat.percentile (:q 25n) exact)
    ! print (older_sd, modern_sd, stat.cor [1z 2z] [2z 4z])
"#,
            Outcome::Ok(concat!(
                "(?1 12/5, ?1 12/5, ?1 12/5, ?1 12/5, ?1 12/5, ?1 3)\n",
                "(?1 12/5, ?1 12/5, ?1 24/25, ?1 24/25)\n",
                "(?1 9/5, ?1 9/5, ?1 9/5, ?1 9/5)\n",
                "(?1 1.4142135623730951, ?1 1, ?1 1)\n"
            )),
            &[],
        );
    }

    #[test]
    fn categorical_frequency_is_stable_and_modes_preserve_values() {
        equivalent(
            r#"
<< "stat"
freq:[s]->[(s,n)] := &stat.freq
tags := ["fen" "dune" "fen" "dune" "park"]
!^ =>
    ! print (@ freq tags, stat.mode tags)
"#,
            Outcome::Ok("([(fen, 2) (dune, 2) (park, 1)], [fen dune])\n"),
            &[],
        );
    }

    #[test]
    fn description_defines_empty_population_and_quantile_semantics() {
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
            "{count := 0; mean := ?0; variance := ?0; sd := ?0; min := ?0; max := ?0; q1 := ?0; median := ?0; q3 := ?0}\n",
            "(4, ?1 10, ?1 0, ?1 0, ?1 10, ?1 10, ?1 10)\n",
            "(4, ?1 3, ?1 5/2, ?1 1, ?1 5, ?1 7/4, ?1 3, ?1 17/4)\n",
        )),
        &[],
    );
    }

    #[test]
    fn grouped_description_preserves_group_order_and_record_layout() {
        equivalent(
            include_str!("../../benchmarks/momenta/grouped.flx"),
            Outcome::Ok("([B A], [?1 3 ?1 4], [?1 4 ?1 4], [?1 3 ?1 4])\n"),
            &[],
        );
    }

    #[test]
    fn description_centers_exact_inputs_within_the_admitted_bit_limit() {
        equivalent(
            r#"
<< stat
!^ =>
    ! print .mean (stat.describe [10z 10z 10z 10z])
"#,
            Outcome::Ok("?1 10\n"),
            &[("FLUX_MAX_EXACT_BITS", "4")],
        );
    }

    #[test]
    fn description_merges_full_and_partial_real_chunks() {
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
}

mod dense_layouts {
    use super::{equivalent, Outcome};

    #[test]
    fn incorrect_dense_rank_is_not_flattened_silently() {
        equivalent(
            r#"
<< "stat"
a := form [1n 2n] [1r 2r]
!^ =>
    ! print stat.mean a
"#,
            Outcome::Fault {
                stdout: "",
                diagnostic: &["rank-one"],
            },
            &[],
        );
    }

    #[test]
    fn dense_statistics_read_contiguous_offset_and_strided_values_without_flattening() {
        equivalent(
            r#"
<< arr
<< stat
numbers := [4r 1r 4r 3r]
contiguous := form [4n] numbers
offset := arr.sect [2n] [4n] (form [6n] [99r 4r 1r 4r 3r 99r])
strided := arr.diag (form [4n 4n] [4r 99r 99r 99r 99r 1r 99r 99r 99r 99r 4r 99r 99r 99r 99r 3r])
summary(a:array[r]) := (stat.mean a, stat.var a, stat.median a, stat.rank a, stat.rollmin 2n a, stat.lag 1n a, stat.diff 1n a)
reference := summary contiguous
!^ =>
    ! print reference
    ! print (== (summary offset) reference, == (summary strided) reference)
    ! print (stat.cov strided numbers, stat.wmean [1r 0r 3r 0r] offset)
"#,
            Outcome::Ok(concat!(
                "(?1 3, ?1 1.5, ?1 3.5, [7/2 1 7/2 2], [1 1 3], [?0 ?1 4 ?1 1 ?1 4], [-3 3 -1])\n",
                "(1b, 1b)\n",
                "(?1 1.5, ?1 4)\n",
            )),
            &[],
        );
    }

    #[test]
    fn dense_statistical_ties_return_the_original_representation() {
        equivalent(
        r#"
<< arr
<< stat
d := arr.diag (form [3n 3n] [2.00d 99d 99d 99d 2.0d 99d 99d 99d 3.500d])
!^ =>
    ! print (stat.mode d, stat.freq d, stat.cummin d, stat.rollmin 2n d, stat.lead 1n d)
"#,
        Outcome::Ok(
            "([2.00], [(2.00, 2) (3.500, 1)], [2.00 2.00 2.00], [2.00 2.0], [?1 2.0 ?1 3.500 ?0])\n",
        ),
        &[],
    );
    }

    #[test]
    fn dense_rank_validation_still_precedes_probability_and_pair_length() {
        let script = |matrix| {
            format!(
                r#"
<< stat
a := form [2n] [1q 2q]
b := {matrix}
!^ =>
    ! print "began"
    ! print stat.wquantile -1q a b
"#
            )
        };
        equivalent(
            &script("form [1n 1n] [1q]"),
            Outcome::fault("began\n", &["rank-one dense array"]),
            &[],
        );
        equivalent(
            &script("form [1n] [1q]"),
            Outcome::fault(
                "began\n",
                &["statistical probability must be between 0 and 1"],
            ),
            &[],
        );
    }

    #[test]
    fn covariance_of_one_dense_alias_does_not_admit_two_boxed_input_buffers() {
        equivalent(
            include_str!("../../benchmarks/statistica_ii/dense-covariance.flx"),
            Outcome::Ok("?1 5333333/4\n"),
            &[("FLUX_MAX_MEMORY", "300000")],
        );
    }

    #[test]
    fn description_preserves_exact_binary64_moments_across_dense_layouts() {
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
            Outcome::Ok("(1b, 1b, 1b, 1b)\n"),
            &[],
        );
    }
}

mod probability_and_randomness {
    use super::{equivalent, Outcome};

    #[test]
    fn distributions_and_rng_keep_typed_failures_and_versioned_reproducibility() {
        equivalent(
        r#"
<< "stat"
<< "dist"
<< "rng"
!^ =>
    ! print dist.normal 0r 0r
    ! print (^ =>
        g := ^? dist.normal 0r 1r
        s := ^? rng.seed 12n
        p := ^? rng.perm s 7n
        q := ^? rng.perm s 7n
        picks := ^? rng.pick s 2n 0b ["a" "b"]
        (dist.pdf g 1r, dist.cdf g 0r, dist.sf g 0r, dist.quantile g 0r, .1 p, == .1 p .1 q, # .1 picks)
    )
"#,
        Outcome::Ok("err badparams\nok (ok 0.24197072451914337, ok 0.5, ok 0.5, err range, [2 5 6 1 3 4 7], 1b, 2)\n"),
        &[],
    );
    }

    #[test]
    fn rng_preflights_output_work_even_when_no_random_words_are_needed() {
        equivalent(
            r#"
<< "rng"
!^ =>
    ! print "began"
    ! print (^ =>
        s := ^? rng.seed 2n
        draws := ^? rng.indices s 1n 256n 1b
        # .1 draws
    )
"#,
            Outcome::Fault {
                stdout: "began\n",
                diagnostic: &["execution limit"],
            },
            &[("FLUX_MAX_WORK", "100")],
        );
    }

    #[test]
    fn opaque_probability_and_rng_types_cross_exported_module_interfaces() {
        let fixture = crate::script::Script::new(
            "flux-statistica-interface",
            "main.flx",
            r#"
<< "model.flx" : model
<< "dist"
<< "rng"
!^ =>
    ! print (^ =>
        g := ^? model.gaussian 0r 1r
        s := ^? model.seeded 7n
        (dist.cdf g 0r, # .1 (^? rng.perm s 4n))
    )
"#,
        );
        fixture.write(
            "model.flx",
            r#"
<< "dist"
<< "rng"
>> (gaussian,seeded)
gaussian/2: r->r->distribution^staterr := &dist.normal
seeded(n0:n):rngstate^staterr := rng.seed n0
"#,
        );
        fixture.accepts("ok (ok 0.5, 4)\n");
    }

    #[test]
    fn probability_iteration_limit_remains_a_host_diagnostic() {
        equivalent(
            r#"
<< "dist"
!^ =>
    ! print "began"
    ! print (^ =>
        gamma0 := ^? dist.gamma 250r 1r
        ^? dist.cdf gamma0 250r
    )
"#,
            Outcome::Fault {
                stdout: "began\n",
                diagnostic: &["numeric iteration limit"],
            },
            &[("FLUX_MAX_NUMERIC_ITERATIONS", "1")],
        );
    }
}
