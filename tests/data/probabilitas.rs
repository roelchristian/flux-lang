use super::specialised_arrays::{equivalent_canonical as equivalent, Outcome};

#[test]
fn checked_distribution_grids_preserve_type_shape_and_logical_order() {
    equivalent(
        r#"
<< dist
unbox(x) := ^= x =>
    _ : ?! ?0
coin := unbox dist.bernoulli 0.25r
grid := |: (form [2n 3n] [-1r 0r 1r 1r -1r 0r])
blank:[r] := []
dense_blank := form [2n 0n 3n] blank
cdf:distribution->[r]->[r]^staterr := &dist.cdf
!^ =>
    ! print (dist.cdf coin 0r, dist.pdf coin [0r 1r 2r], dist.sf coin [0r 1r])
    ! print @@2 cdf coin [-1r 0r 1r]
    ! print dist.cdf coin grid
    ! print dist.quantile coin [0r 0.75r 1r]
    ! print dist.cdf coin blank
    ! print dist.sf coin dense_blank
    ! print dist.pdf coin (form [] [0r])
"#,
        Outcome::Ok(concat!(
            "(ok 0.75, ok [0.75 0.25 0], ok [0.25 0])\n",
            "ok [0 0.75 1]\nok array [3 2] [0 1 0.75 0 1 0.75]\n",
            "ok [0 0 1]\nok []\nok array [2 0 3] []\nok array [] [0.75]\n",
        )),
        &[],
    );
}

#[test]
fn distribution_batch_returns_first_ordered_error_not_partial_results() {
    equivalent(
        r#"
<< dist
unbox(x) := ^= x =>
    _ : ?! ?0
bell := unbox dist.normal 0r 1r
by_row := form [2n 2n] [0.5r 0r -0.5r 0.5r]
!^ =>
    ! print dist.quantile bell [0.5r 0r -0.5r]
    ! print dist.quantile bell [0.5r -0.5r 0r]
    ! print dist.quantile bell by_row
    ! print dist.quantile bell (|: by_row)
    ! print dist.cdf bell 0r
"#,
        Outcome::Ok("err range\nerr badparams\nerr range\nerr badparams\nok 0.5\n"),
        &[],
    );
}

#[test]
fn packed_samples_reproduce_scalar_draws_and_successor_without_advancing_input() {
    equivalent(
        r#"
<< dist
<< rng
same(a: rngstate, b: rngstate): b :=
    x := rng.real a
    y := rng.real b
    && (= .1 x .1 y) (= .1 (rng.real .2 x) .1 (rng.real .2 y))
report := ^ =>
    original := ^? rng.seed 2026n
    bell := ^? dist.normal 0r 1r
    packed := ^? rng.samples original bell [2n 2n]
    replay := ^? rng.samples original bell [4n]
    empty := ^? rng.samples original bell [2n 0n 3n]
    single := ^? rng.samples original bell []
    a := ^? rng.sample original bell
    bb := ^? rng.sample .2 a bell
    c := ^? rng.sample .2 bb bell
    d := ^? rng.sample .2 c bell
    (
        dim .1 packed, == (,. .1 packed) [.1 a .1 bb .1 c .1 d],
        dim .1 replay, == (,. .1 replay) (,. .1 packed),
        same .2 packed .2 d, same .2 replay .2 d,
        dim .1 empty, same .2 empty original,
        dim .1 single, == (,. .1 single) [.1 a], same .2 single .2 a,
        (.2 packed, .2 replay, .2 empty, .2 single)
    )
!^ =>
    ! print report
"#,
        Outcome::Ok(concat!(
            "ok ([2 2], 1b, [4], 1b, 1b, 1b, [2 0 3], 1b, [], 1b, 1b, ",
            "(rngstate 1 8709371129873692734, rngstate 1 8709371129873692734, ",
            "rngstate 1 2026, rngstate 1 11400714819323200511))\n",
        )),
        &[],
    );
}

#[test]
fn batch_resources_fail_fatally_before_draws_or_result_publication() {
    equivalent(
        r#"
<< dist
<< rng
unbox(x) := ^= x =>
    _ : ?! ?0
d := unbox dist.beta 10000r 10001r
s := unbox rng.seed 0n
!^ =>
    ! print "before"
    ! print rng.samples s d [8n 8n]
    ! print "after"
"#,
        Outcome::fault("before\n", &["R0001", "collection limit", "test.flx:10:"]),
        &[
            ("FLUX_MAX_ELEMENTS", "16"),
            ("FLUX_MAX_NUMERIC_ITERATIONS", "4"),
        ],
    );
    equivalent(
        r#"
<< dist
unbox(x) := ^= x =>
    _ : ?! ?0
d := unbox dist.beta 10000r 10001r
!^ =>
    ! print "before"
    ! print dist.cdf d [0.499r 0.5r]
    ! print "after"
"#,
        Outcome::fault("before\n", &["R0001", "numeric iteration limit"]),
        &[("FLUX_MAX_NUMERIC_ITERATIONS", "4")],
    );
}

#[test]
fn distribution_points_do_not_gain_implicit_exact_or_nested_conversion() {
    use super::script::Script;
    for argument in [
        "[1z 2z]",
        "[[1r] [2r]]",
        "form [2n] [1z 2z]",
        "-: 0z",
        "/ 0q 1q",
        "id [1z 2z]",
        "id (form [2n] [1z 2z])",
    ] {
        let source = format!(
            "<< dist\nunbox(x) := ^= x =>\n    _ : ?! ?0\nid(x) := x\nd := unbox dist.bernoulli 0.5r\n!^ =>\n    ! print dist.cdf d ({argument})\n"
        );
        let script = Script::canonical("flux-probabilitas-type", "test.flx", &source);
        let output = script.run(Some("check"));
        assert!(
            !output.status.success(),
            "{argument} unexpectedly type checked"
        );
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn failed_batch_has_no_successor_and_the_original_state_remains_replayable() {
    equivalent(
        r#"
<< dist
<< rng
unbox(x) := ^= x =>
    _ : ?! ?0
state := unbox rng.seed 2026n
stress := unbox dist.normal 1.7e308r 1.7e308r
!^ =>
    ! print (rng.samples state stress [4n], rng.real state)
    ! print (rng.sample state stress, rng.real state)
"#,
        Outcome::Ok(concat!(
            "(err range, (0.8578542230112182, rngstate 1 11400714819323200511))\n",
            "(err range, (0.8578542230112182, rngstate 1 11400714819323200511))\n",
        )),
        &[],
    );
}

#[test]
fn distribution_observations_keep_legacy_scalar_context_and_computed_grids() {
    equivalent(
        r#"
<< dist
unbox(x) := ^= x =>
    _ : ?! ?0
bell := unbox dist.normal 0r 1r
coin := unbox dist.bernoulli 0.5r
id(x) := x
!^ =>
    ! print (dist.cdf bell (-: 0), dist.cdf bell (/ 0 1), dist.cdf bell (id (-: 0)))
    ! print dist.cdf bell (id [0r])
    ! print dist.cdf bell (id (form [1n] [0r]))
    ! print dist.cdf bell (?! ?1 [0r])
    ! print dist.cdf coin (unbox (dist.cdf coin (id [-1r 1r])))
    ! print dist.cdf coin (unbox (dist.cdf coin (id (form [2n] [-1r 1r]))))
    ! print dist.cdf coin (unbox (dist.cdf coin (id (-: 0))))
"#,
        Outcome::Ok("(ok 0.5, ok 0.5, ok 0.5)\nok [0.5]\nok array [1] [0.5]\nok [0.5]\nok [0.5 1]\nok array [2] [0.5 1]\nok 0.5\n"),
        &[],
    );
}
