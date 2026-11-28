use super::specialised_arrays::{equivalent, Outcome};

#[test]
fn checked_statistics_preserve_exactness_and_accept_rank_one_views() {
    equivalent(
        r#"
<< "stat" : s0;
m:[z]->?q := &s0.mean;
v:array[q]->?q := &s0.var;
xs := [1z 2z 6z];
arr := form [3n] [1q 2q 6q];
!^{
    ! print (@ m xs, @ v arr, s0.vars xs, s0.quantile (/ 1q 4q) xs);
    ! print (s0.cov xs xs, s0.rank [2z 1z 2z 4z], s0.wmean [1z 0z 2z] xs);
    ! print (s0.rollsum 2n arr, s0.lag 1n xs, s0.ewma (/ 1q 2q) xs);
};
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
fn distributions_and_rng_keep_typed_failures_and_versioned_reproducibility() {
    equivalent(
        r#"
<< "stat";
<< "dist";
<< "rng";
!^{
    ! print dist.normal 0r 0r;
    ! print ^{
        g := ^? dist.normal 0r 1r;
        s := ^? rng.seed 12n;
        p := ^? rng.perm s 7n;
        q := ^? rng.perm s 7n;
        picks := ^? rng.pick s 2n 0b ["a" "b"];
        (dist.pdf g 1r, dist.cdf g 0r, dist.sf g 0r, dist.quantile g 0r, .1 p, == .1 p .1 q, # .1 picks)
    };
};
"#,
        Outcome::Ok("err badparams\nok (ok 0.24197072451914337, ok 0.5, ok 0.5, err range, [2 5 6 1 3 4 7], 1b, 2)\n"),
        &[],
    );
}

#[test]
fn rng_preflights_output_work_even_when_no_random_words_are_needed() {
    equivalent(
        r#"
<< "rng";
!^{
    ! print "began";
    ! print ^{
        s := ^? rng.seed 2n;
        draws := ^? rng.indices s 1n 256n 1b;
        # .1 draws
    };
};
"#,
        Outcome::Fault {
            stdout: "began\n",
            diagnostic: &["execution limit"],
        },
        &[("FLUX_MAX_WORK", "100")],
    );
}

#[test]
fn incorrect_dense_rank_is_not_flattened_silently() {
    equivalent(
        r#"
<< "stat";
a := form [1n 2n] [1r 2r];
!^{ ! print stat.mean a; };
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["rank-one"],
        },
        &[],
    );
}

#[test]
fn categorical_frequency_is_stable_and_modes_preserve_values() {
    equivalent(
        r#"
<< "stat";
freq:[s]->[(s,n)] := &stat.freq;
tags := ["fen" "dune" "fen" "dune" "park"];
!^{ ! print (@ freq tags, stat.mode tags); };
"#,
        Outcome::Ok("([(fen, 2) (dune, 2) (park, 1)], [fen dune])\n"),
        &[],
    );
}

#[test]
fn opaque_probability_and_rng_types_cross_exported_module_interfaces() {
    let fixture = super::script::Script::new(
        "flux-statistica-interface",
        "main.flx",
        r#"
<< "model.flx" : model;
<< "dist";
<< "rng";
!^{
    ! print ^{
        g := ^? model.gaussian 0r 1r;
        s := ^? model.seeded 7n;
        (dist.cdf g 0r, # .1 (^? rng.perm s 4n))
    };
};
"#,
    );
    fixture.write(
        "model.flx",
        r#"
<< "dist";
<< "rng";
>> (gaussian,seeded);
gaussian/2: r->r->distribution^staterr := &dist.normal;
seeded(n0:n):rngstate^staterr := rng.seed n0;
"#,
    );
    fixture.accepts("ok (ok 0.5, 4)\n");
}

#[test]
fn probability_iteration_limit_remains_a_host_diagnostic() {
    equivalent(
        r#"
<< "dist";
!^{
    ! print "began";
    ! print ^{
        gamma0 := ^? dist.gamma 250r 1r;
        ^? dist.cdf gamma0 250r
    };
};
"#,
        Outcome::Fault {
            stdout: "began\n",
            diagnostic: &["numeric iteration limit"],
        },
        &[("FLUX_MAX_NUMERIC_ITERATIONS", "1")],
    );
}
