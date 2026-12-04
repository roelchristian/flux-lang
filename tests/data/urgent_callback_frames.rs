//! Curried callbacks may temporarily capture their first argument, but a
//! scalar result must not retain those intermediate frames across iterations.
use crate::support::semantic::{equivalent, Outcome};
use crate::support::with_semantic_stack;
use flux_lang::{
    parser::parse,
    semantic::{prepare, Mode},
    ExecutionBackend, FrameLimit, FsInput, RuntimeOptions,
};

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

fn profiles(operation: &str, n: usize, curried: bool) -> [(usize, usize, usize); 2] {
    let source = scalar_source(operation, n, curried);
    with_semantic_stack(|| {
        let program = parse(&source).unwrap();
        let prepared = prepare(&program, Mode::Script).unwrap();
        [false, true].map(|optimize| {
            let mut stdout = Vec::new();
            let (output, metrics) = FrameLimit::new(16)
                .unwrap()
                .during(|| {
                    ExecutionBackend::Default.during(|| {
                        prepared.run_with_host_resource_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut stdout,
                            RuntimeOptions {
                                optimize,
                                ..Default::default()
                            },
                        )
                    })
                })
                .unwrap_or_else(|error| panic!("{source}\n{error}"));
            assert_eq!(output.status, 0, "{source}");
            assert_eq!(
                stdout,
                format!("{}\n", n * (n + 1) / 2).as_bytes(),
                "{source}"
            );
            (
                metrics.work_units,
                metrics.retained_frames,
                metrics.peak_frames,
            )
        })
    })
}

#[test]
fn curried_scalar_collection_callbacks_keep_bounded_frames_and_preserve_work() {
    let (small, large) = (10, 1_000);
    for operation in ["fold", "scan", "reduce"] {
        let curried_small = profiles(operation, small, true);
        let curried_large = profiles(operation, large, true);
        let nary_small = profiles(operation, small, false);
        let nary_large = profiles(operation, large, false);
        for policy in 0..2 {
            let (curried_small, curried_large) = (curried_small[policy], curried_large[policy]);
            let (nary_small, nary_large) = (nary_small[policy], nary_large[policy]);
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
        }
        assert_eq!(curried_large[0], curried_large[1], "{operation}");
    }
}

#[test]
#[ignore = "scale qualification: Tier II and release validation"]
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
