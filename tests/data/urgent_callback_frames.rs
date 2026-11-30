//! Curried callbacks may temporarily capture their first argument, but a
//! scalar result must not retain those intermediate frames across iterations.
use super::{
    script::Script,
    specialised_arrays::{equivalent, Outcome},
};
use crate::support::configure_execution;

fn scalar_source(operation: &str, n: usize, curried: bool) -> String {
    let (declaration, callback) = if curried {
        (r"f := \a -> \b -> + a b", "f")
    } else {
        ("f(a:n,b:n):n := + a b", "&f")
    };
    let expression = match operation {
        "fold" => format!("/: {callback} 0n (.. 1n {n}n)"),
        "scan" => format!("?! (.: {}n (\\: {callback} 0n (.. 1n {n}n)))", n + 1),
        "reduce" => format!("?! (@/ {callback} (.. 1n {n}n))"),
        _ => unreachable!(),
    };
    format!("{declaration}\n!^ =>\n    ! print ({expression})\n")
}

fn profile(operation: &str, n: usize, curried: bool, optimize: bool) -> (usize, usize, usize) {
    let source = scalar_source(operation, n, curried);
    let fixture = Script::canonical("flux-callback-frames", "main.flx", &source);
    let mut command = fixture.command(Some("profile"));
    configure_execution(&mut command, !optimize, &[("FLUX_MAX_FRAMES", "16")]);
    let output = command.output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{source}\n{stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{}\n", n * (n + 1) / 2)
    );
    let metric = |name: &str| {
        stderr
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once('\t')?;
                (key == name).then(|| value.parse::<usize>().unwrap())
            })
            .unwrap_or_else(|| panic!("missing {name}: {stderr}"))
    };
    (
        metric("work_units"),
        metric("retained_frames"),
        metric("peak_frames"),
    )
}

#[test]
fn curried_scalar_collection_callbacks_keep_bounded_frames_and_preserve_work() {
    let (small, large) = (10, 1_000);
    for operation in ["fold", "scan", "reduce"] {
        for optimize in [false, true] {
            let curried_small = profile(operation, small, true, optimize);
            let curried_large = profile(operation, large, true, optimize);
            let nary_small = profile(operation, small, false, optimize);
            let nary_large = profile(operation, large, false, optimize);
            // Reclaiming physical frames must preserve the logical application
            // work. A curried lambda has one extra expression per input.
            assert_eq!(curried_large.0 - curried_small.0, (large - small) * 8);
            assert_eq!(nary_large.0 - nary_small.0, (large - small) * 7);
            assert_eq!(
                (curried_small.1, curried_small.2),
                (curried_large.1, curried_large.2)
            );
            assert_eq!((nary_small.1, nary_small.2), (nary_large.1, nary_large.2));
            assert!(
                curried_large.2 <= nary_large.2 + 1,
                "{operation}: {curried_large:?} versus {nary_large:?}"
            );
            assert!(curried_large.2 <= 5, "{operation}: {curried_large:?}");
            assert_eq!(curried_large, profile(operation, large, true, !optimize));
        }
    }
}

#[test]
fn a_hundred_thousand_curried_fold_steps_fit_the_default_work_budget() {
    equivalent(
        &scalar_source("fold", 100_000, true),
        Outcome::Ok("5000050000\n"),
        &[("FLUX_MAX_FRAMES", "16")],
    );
}

#[test]
fn callable_accumulators_and_reduction_results_keep_their_lexical_environments() {
    equivalent(
        r#"
step := \a -> \b -> \u -> + (@ a ()) b
zero(u:()):n := 0n
!^ =>
    folded := /: step &zero [1n 2n 3n]
    scanned := \: step &zero [1n 2n 3n]
    combine := \a -> \b -> \u -> + (@ a ()) (@ b ())
    reduced := ?! (@/ combine [folded (?! (.: 3n scanned)) folded])
    ! print (@ reduced ())
    ! print (@ folded (), @ (?! (.: 1n scanned)) (), @ (?! (.: 3n scanned)) (), @ (?! (.: 4n scanned)) ())
"#,
        Outcome::Ok("15\n(6, 0, 3, 6)\n"),
        &[],
    );
}

#[test]
fn optional_callable_accumulators_keep_their_lexical_environments() {
    equivalent(
        r#"
step := \a -> \b -> ?1 (\u -> + (@ (?! a) ()) b)
zero(u:()):n := 0n
!^ =>
    folded := /: step (?1 &zero) [1n 2n 3n]
    scanned := \: step (?1 &zero) [1n 2n 3n]
    ! print (@ (?! folded) (), @ (?! (?! (.: 3n scanned))) ())
"#,
        Outcome::Ok("(6, 3)\n"),
        &[],
    );
}

#[test]
fn record_accumulators_keep_nested_callable_environments() {
    equivalent(
        r#"
step := \a -> \b -> .{call := (\u -> + (@ (.call a) ()) b), count := + (.count a) 1n}
zero(u:()):n := 0n
seed := .{call := &zero, count := 0n}
!^ =>
    folded := /: step seed [1n 2n 3n]
    scanned := \: step seed [1n 2n 3n]
    ! print (@ (.call folded) (), .count folded, @ (.call (?! (.: 3n scanned))) ())
"#,
        Outcome::Ok("(6, 3, 3)\n"),
        &[],
    );
}

#[test]
fn lexical_raise_payloads_survive_curried_fold_and_scan_recovery() {
    equivalent(
        r#"
step(a:n^(() -> n)):n -> n^(() -> n) := \b -> ^ =>
    =>
        saved := + b 7n
        ^: (\u -> saved)
!^ =>
    folded := /: &step (^1 0n) [12n 13n]
    scanned := \: &step (^1 0n) [12n 13n]
    ! print ^= folded =>
        f : @ f ()
    ! print ^= (?! (.: 2n scanned)) =>
        f : @ f ()
"#,
        Outcome::Ok("20\n19\n"),
        &[],
    );
}

#[test]
fn generic_collection_wrappers_preserve_scalar_and_callable_instances() {
    equivalent(
        r#"
fold(f,seed,xs) := /: f seed xs
scan(f,seed,xs) := \: f seed xs
step := \a -> \b -> \u -> + (@ a ()) b
zero(u:()):n := 0n
!^ =>
    scalar := fold (\a -> \b -> + a b) 0n [1n 2n 3n]
    callable := fold step &zero [1n 2n 3n]
    scanned := scan step &zero [1n 2n 3n]
    ! print (scalar, @ callable (), @ (?! (.: 3n scanned)) ())
"#,
        Outcome::Ok("(6, 6, 3)\n"),
        &[],
    );
}

#[test]
fn nominal_accumulators_keep_opaque_callable_payloads() {
    equivalent(
        r#"
box[~a] ::
    | boxed ~a
unbox(input:box[~a]):~a := ?= input =>
    boxed x : x
step := \a -> \b -> boxed (\u -> + (@ (unbox a) ()) b)
zero(u:()):n := 0n
!^ =>
    folded := /: step (boxed &zero) [1n 2n 3n]
    scanned := \: step (boxed &zero) [1n 2n 3n]
    ! print (@ (unbox folded) (), @ (unbox (?! (.: 3n scanned))) ())
"#,
        Outcome::Ok("(6, 3)\n"),
        &[],
    );
}

#[test]
fn root_function_accumulators_keep_bound_local_closures() {
    equivalent(
        r#"
add(f:() -> n,b:n,u:()):n := + (@ f ()) b
step := \a -> \b -> @ (@ &add a) b
zero(u:()):n := 0n
!^ =>
    folded := /: step &zero [1n 2n 3n]
    scanned := \: step &zero [1n 2n 3n]
    ! print (@ folded (), @ (?! (.: 3n scanned)) ())
"#,
        Outcome::Ok("(6, 3)\n"),
        &[],
    );
}

#[test]
fn nested_callbacks_preserve_outer_and_sibling_argument_environments() {
    equivalent(
        r#"
make(x:n):() -> n := \u -> x
run(offset:n):n :=
    step := \a -> \b -> + (/: (\s -> \v -> + s v) a [offset]) (@ b ())
    /: step 0n [make 1n make 2n make 3n]
!^ =>
    ! print run 20n
"#,
        Outcome::Ok("66\n"),
        &[("FLUX_MAX_FRAMES", "16")],
    );
}
