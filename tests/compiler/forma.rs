use super::{run_script, script};
use crate::support::{canonical_flux, flux, TempDir};
use flux_lang::{hir, infer, resolve};

fn pass(source: &str, expected: &str) {
    pass_modes(source, expected, flux);
}

fn pass_canonical(source: &str, expected: &str) {
    pass_modes(source, expected, canonical_flux);
}

fn pass_modes(source: &str, expected: &str, command: fn() -> std::process::Command) {
    let f = script("shape-contract", source);
    let run = |args: &[&str]| {
        command()
            .current_dir(f.path())
            .args(args)
            .arg("test.flx")
            .output()
            .unwrap()
    };
    for (mode, stdout) in [
        (&["check"][..], ""),
        (&[][..], expected),
        (&["run-hir"][..], expected),
    ] {
        let out = run(mode);
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{mode:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), stdout, "{mode:?}");
    }
    let out = run(&["fmt", "--check"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn reject(source: &str, expected: &str) {
    let f = script("shape-contract-error", source);
    for mode in [&["check"][..], &[][..], &["run-hir"][..]] {
        let out = run_script(&f, mode);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{mode:?}: {out:?}"
        );
        assert!(stderr.contains(expected), "{mode:?}: {stderr}");
    }
}

#[test]
fn symbolic_products_contractions_and_axis_permutations() {
    pass(
        r#"<< "arr"
matmul/2 : array[z | ~m ~k] -> array[z | ~k ~n] -> array[z | ~m ~n] => arr.mul $1 $2
transposed(m: array[z | ~r ~c]): array[z | ~c ~r] := |: m
contract(a: array[z | ~m ~k], b: array[z | ~k ~n]): array[z | ~m ~n] :=
    arr.contract [2] [1] a b
a : array[z | 2 3] := form [2 3] [1z 2z 3z 4z 5z 6z]
b := form [3 2] [7z 8z 9z 10z 11z 12z]
c : array[z | 2 2] := matmul a b
same : array[z | 2 2] := contract a b
sum : array[z | 2] := +/ same
!^ =>
    ! print (dim c, ,. c, dim (transposed a), ,. sum)
"#,
        "([2 2], [58 64 139 154], [3 2], [122 293])\n",
    );
}

#[test]
fn rank_zero_empty_arrays_and_broadcasting_have_different_shapes() {
    pass(
        r#"scalar : array[z |] := form [] [2z]
identity(x: array[z |]): array[z |] := + scalar x
rows : array[z | 0 4] := form [0 4] []
columns : array[z | 4] := form [4] [1z 2z 3z 4z]
empty : array[z | 0 4] := + rows columns
lift(x: array[z | _ 4]): array[z | _ 4] := + x 1z
!^ =>
    ! print (dim (identity scalar), dim (lift empty))
"#,
        "([], [0 4])\n",
    );
}

#[test]
fn unknown_shapes_are_guarded_even_through_partial_application() {
    let source = r#"erase(x: array[z]): array[z] := x
join(a: array[z | ~n], b: array[z | ~n]): array[z | ~n] := + a b
a := erase (form [2] [1z 2z])
b := erase (form [3] [3z 4z 5z])
later := @ &join a
!^ =>
    ! print (dim (@ later b))
"#;
    let f = script("unknown-array-contract", source);
    let checked = run_script(&f, &["check"]);
    assert!(checked.status.success(), "{checked:?}");
    for mode in [&[][..], &["run-hir"][..]] {
        let out = run_script(&f, mode);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{mode:?}: {out:?}"
        );
        assert!(
            stderr.contains("array argument 2 axis 1 dimension mismatch: expected 2, got 3"),
            "{stderr}"
        );
        assert!(stderr.contains("test.flx:7:"), "{stderr}");
    }
    pass(
        &source.replace("form [3] [3z 4z 5z]", "form [2] [3z 4z]"),
        "[2]\n",
    );
}

#[test]
fn later_argument_errors_precede_the_contract_guard() {
    let f = script(
        "shape-order",
        r#"erase(x: array[z]): array[z] := x
first(a: array[z |  1], b: array[z]): array[z |  1] := a
a := erase (form [2] [1z 2z])
!^ =>
    ! print (dim (first a (form [2] [1z])))
"#,
    );
    let out = run_script(&f, &["run-hir"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{out:?}");
    assert!(!stderr.contains("array argument"), "{stderr}");
    assert!(stderr.contains("shape"), "{stderr}");
}

#[test]
fn known_mismatches_and_unproved_results_are_compile_errors() {
    reject(
        r#"one(a: array[z | 1]): array[z | 1] := a
x := one (form [2] [1z 2z])
! =>
    ()
"#,
        "array argument dimension mismatch: expected 1, got 2",
    );
    reject(
        r#"one(a: array[z | 1]): array[z | 1] := a
x := one (form [1 1] [1z])
! =>
    ()
"#,
        "array argument rank mismatch: expected 1, got 2",
    );
    reject(
        r#"bad(a: array[z]): array[z | 1] := a
! =>
    ()
"#,
        "array result shape is not established",
    );
    reject(
        r#"bad(a: array[z | ~n]): array[z | ~m] := a
! =>
    ()
"#,
        "array result dimension ~m must occur in an input shape",
    );
    reject(
        r#"bad(a: [array[z | 2]]): [array[z]] := a
! =>
    ()
"#,
        "shape annotations require a named declaration input or result array",
    );
}

#[test]
fn imported_shapes_are_visible_and_hir_validates_the_admitted_guards() {
    let f = TempDir::new("imported-array-contract");
    f.write(
        "matrix.flx",
        ">> (id)\nid(x: array[z | ~len]): array[z | ~len] := x\n",
    );
    f.write(
        "test.flx",
        "<< \"matrix.flx\" : matrix\n!^ =>\n    ! print (dim (matrix.id (form [2] [3z 4z])))\n",
    );
    let out = run_script(&f, &["run-hir"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"[2]\n");
    let out = flux()
        .args(["interface", f.join("matrix.flx").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("array[z | ~len]->array[z | ~len]"));

    let p =
        flux_lang::parser::parse("id(x: array[z | 2]): array[z | 2] := x\n! =>\n    ()\n").unwrap();
    let n = resolve::resolve(&p).unwrap();
    let i = infer::infer(&p, &n).unwrap();
    let mut h = hir::lower(&p, &i, &n).unwrap();
    hir::validate(&h).unwrap();
    h.groups
        .iter_mut()
        .flatten()
        .next()
        .unwrap()
        .formals
        .clear();
    assert!(
        hir::validate(&h).is_err(),
        "stale shape signature must not be admitted"
    );
}

#[test]
fn guarded_locals_shadow_without_sharing_dimension_bindings() {
    pass(
        r#"<< "arr"
id(x: array[z | ~n]): array[z | ~n] := x
both(a: array[z | ~n], b: array[z | ~m]): array[z | ~m ~n] :=
    id(x: array[z | ~n], y: array[z | ~m]): array[z | ~m ~n] :=
        arr.contract [] [] y x
    id a b
!^ =>
    ! print (dim (both (id (form [2] [1z 2z])) (form [3] [2z 3z 4z])))
"#,
        "[3 2]\n",
    );
}

#[test]
fn solve_success_preserves_rhs_shape_and_failure_remains_typed() {
    pass_canonical(
        r#"<< "lin"
solve/2 : array[q | ~n ~n] -> array[q | ~n] -> array[q | ~n] ^ linerr =>
    lin.solve $1 $2
solve_matrix(a: array[r | ~n ~n], b: array[r | ~n ~k]): array[r | ~n ~k] ^ linerr :=
    lin.solve a b
identity := form [2 2] [1q 0q 0q 1q]
singular := form [2 2] [1q 1q 1q 1q]
rhs := form [2] [3q 4q]
solved := solve identity rhs
solved_matrix := solve_matrix (form [2 2] [1r 0r 0r 1r]) (form [2 1] [8r 9r])
verified : ([q], [n]) ^ linerr := ^ =>
    result : array[q | 2] := ^? solved
    matrix : array[r | 2 1] := ^? solved_matrix
    (,. result, dim matrix)
!^ =>
    ! print (verified, solve singular rhs)
"#,
        "(ok ([3 4], [2 1]), err singular)\n",
    );
    reject(
        r#"<< "lin"
wrong(a: array[q | 2 2], b: array[q | 2]): array[q | 3]^linerr := lin.solve a b
! =>
    ()
"#,
        "array result shape is not established",
    );
}

#[test]
fn optional_and_result_refinements_follow_the_active_payload() {
    pass_canonical(
        r#"opt(a: ?array[z | ~n]): ?(array[z | ~n] ^ s) := ?= a =>
    ?0 : ?0
    ?1 value : ?1 (^1 value)
either(take_ok: b): array[z | 1] ^ array[z | 2] :=
    ? take_ok (^1 (form [1] [7z])) (^0 (form [2] [8z 9z]))
none : ?array[z | 99] := ?0
extract(x: array[z | 2] ^ array[z | 2]): array[z | 2] := ^= x =>
    payload : payload
xy := opt (?1 (form [2] [3z 4z]))
verified : [n] ^ s := ^ =>
    success : array[z | 2] := ^? (?! xy)
    dim success
!^ =>
    ! print (verified, opt none, either 1b, either 0b, dim (extract (^0 (form [2] [7z 8z]))))
"#,
        "(ok [2], ?0, ok array [1] [7], err array [2] [8 9], [2])\n",
    );
    reject(
        r#"bad(x: array[z]): ?array[z | 2] := ?1 x
! =>
    ()
"#,
        "array result shape is not established",
    );
    reject(
        r#"bad(x: array[z]): z^array[z | 2] := ^0 x
! =>
    ()
"#,
        "array result shape is not established",
    );
}

#[test]
fn nested_dynamic_guards_check_only_the_selected_branch_at_saturation() {
    let source = r#"erase(x: ?array[z]): ?array[z] := x
check(x: ?array[z | ~n], y: z^array[z | ~n]): z := 7z
x := erase (?1 (form [2] [1z 2z]))
late := @ &check x
!^ =>
    ! print (@ late (^1 3z))
    ! print (@ late (^0 (form [3] [1z 2z 3z])))
"#;
    let f = script("active-shape-guard", source);
    let checked = run_script(&f, &["check"]);
    assert!(checked.status.success(), "{checked:?}");
    for mode in [&[][..], &["run-hir"][..]] {
        let out = run_script(&f, mode);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"7\n");
        assert!(
            stderr.contains("array argument 2 axis 1 dimension mismatch: expected 2, got 3"),
            "{stderr}"
        );
    }
}

#[test]
fn references_literal_tuple_partial_calls_and_composition_preserve_shape_evidence() {
    pass_canonical(
        r#"first(a: array[z | ~n], b: z): array[z | ~n] := a
transposed(m: array[z | ~r ~c]): array[z | ~c ~r] := |: m
m := form [2 3] [1z 2z 3z 4z 5z 6z]
seed := @ &first (form [2] [7z 8z])
a : array[z | 2] := @ seed 0z
b : array[z | 2] := @@ &first (form [2] [9z 10z], 0z)
twice := @. &transposed &transposed
c : array[z | 2 3] := @ twice m
mapped : ?array[z | 3 2] := @: &transposed (?1 m)
row_total : array[z] -> z => +/ ,.
row_totals := @# 1n &row_total
rows : array[z | 2] := @ row_totals m
!^ =>
    ! print (dim a, dim b, dim c, dim (?! mapped), ,. rows)
"#,
        "([2], [2], [2 3], [3 2], [6 15])\n",
    );
}

#[test]
fn exported_result_shape_applies_through_a_reference() {
    let f = TempDir::new("imported-result-shape");
    f.write(
        "matrix.flx",
        ">> (ok)\nok(x: array[z | ~len]): array[z | ~len] ^ s := ^1 x\n",
    );
    f.write(
        "test.flx",
        r#"<< "matrix.flx" : matrix
f := &matrix.ok
y : array[z | 2]^s := @ f (form [2] [3z 4z])
!^ =>
    ! print y
"#,
    );
    let out = run_script(&f, &["run-hir"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"ok array [2] [3 4]\n");
    let out = flux()
        .args(["interface", f.join("matrix.flx").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("array[z | ~len]->array[z | ~len]^s"));
}

#[test]
fn computed_dimensions_check_scan_join_and_flatten() {
    pass_canonical(
        r#"scan(x: array[z | ~n]): array[z | (+ ~n 1)] := \: &+ 0z x
join(a: array[z | ~m], b: array[z | ~n]): array[z | (+ ~m ~n)] :=
    xs := +: (,. a) (,. b)
    form [# xs] xs
flatten(x: array[z | ~rows ~cols]): array[z | (* ~rows ~cols)] :=
    form [# x] (,. x)
a := form [2n] [1z 2z]
b := form [1n] [3z]
empty := form [0n 4n] []
partial := @ &join a
!^ =>
    ! print (dim (scan a), dim (join a b), dim (@ partial b), dim (@@ &join (a, b)))
    ! print (dim (flatten empty), dim (flatten (form [2n 2n] [1z 2z 3z 4z])))
"#,
        "([3], [3], [3], [3])\n([0], [4])\n",
    );
}

#[test]
fn computed_output_checks_a_dynamic_result_and_keeps_failure_order() {
    let source = r#"erase(x: array[z]): array[z] := x
wrong(a: array[z | ~n]): array[z | (+ ~n 1)] := erase a
x := form [1n] [7z]
via := &wrong
!^ =>
    ! print (dim (@ via x))
"#;
    let fixture = script("computed-shape-mismatch", source);
    for mode in [&[][..], &["run-hir"][..]] {
        let run = |vm| {
            canonical_flux()
                .env("FLUX_REGISTRUM", vm)
                .current_dir(fixture.path())
                .args(mode)
                .arg("test.flx")
                .output()
                .unwrap()
        };
        let reference = run("0");
        let output = run("1");
        assert_eq!(reference.status, output.status);
        assert_eq!(reference.stdout, output.stdout);
        assert_eq!(reference.stderr, output.stderr);
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("array result axis 1 dimension mismatch: expected 2, got 1"),
            "{output:?}"
        );
    }
}

#[test]
fn computed_dimensions_reject_unbound_slots_constants_and_input_expressions() {
    for (source, hint) in [
        (
            "f(x: array[z | (+ ~n 1)]): array[z] := x",
            "only in callable results",
        ),
        (
            "f(x: ?array[z | ~n]): array[z | (+ ~n 1)] := form [0n] []",
            "unconditional shaped array input",
        ),
        (
            "f(x: array[z | ~n]): array[z | (+ ~n ~bad)] := x",
            "unconditional shaped array input",
        ),
        (
            "f(x: array[z | ~n]): array[z | (+ 18446744073709551615 1)] := x",
            "native array size",
        ),
        (
            "f(x: array[z | ~n]): array[z | (+ 1 1)] := form [1n] [0z]",
            "array result shape is not established",
        ),
        (
            "f(x: array[z | ~n]): array[z | (+ (- ~n 1) 1)] := x",
            "computed dimensions require `+` or `*`",
        ),
    ] {
        let fixture = script("computed-shape-rejected", source);
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(["check", "test.flx"])
            .output()
            .unwrap();
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(hint),
            "{output:?}"
        );
    }
}

#[test]
fn computed_result_overflow_is_checked_only_on_the_active_return_branch() {
    let fixture = script(
        "computed-shape-overflow",
        &format!(
            r#"wide(x: array[z | ~n]): array[z | (+ ~n {limit})] := x
none(x: array[z | ~n]): ?array[z | (+ ~n {limit})] := ?0
fail(x: array[z | ~n]): array[z | (+ ~n {limit})] ^ s := ^0 "kept"
x := form [1n] [7z]
!^ =>
    ! print (none x, fail x)
    ! print (dim (wide x))
"#,
            limit = usize::MAX,
        ),
    );
    for mode in [&[][..], &["run-hir"][..]] {
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(mode)
            .arg("test.flx")
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"(?0, err kept)\n");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("array result axis 1 computed dimension overflows native array size"),
            "{output:?}"
        );
    }
}

#[test]
fn variadic_frames_share_an_exact_leading_shape_and_preserve_known_results() {
    pass_canonical(
        r#"carry(x: array[z | ~fr... ~n]): array[z | ~fr... ~n] := x
use(a: array[z | ~fr... 2], b: array[z | ~fr... 3]): array[z | ~fr... 2] := a
bare(x: array[z | ~fr...]): array[z | ~fr...] := x
scan(x: array[z | ~fr... ~n]): array[z | ~fr... (+ ~n 1)] := \: &+ 0z x
keep(x: array[z | ~fr... 2]): array[z | ~fr... 2] ^ ioerr := ^1 x
v := form [2n] [7z 8z]
a := form [2n 2n] [1z 2z 3z 4z]
b := form [2n 3n] [1z 2z 3z 4z 5z 6z]
c : array[z | 2 2] := @ (@ &use a) b
d : array[z | 2] := carry v
scalar : array[z |] := bare (form [] [9z])
grown : array[z | 2 3] := scan a
!^ =>
    ! print (dim c, dim d, dim scalar, dim (@@ &use (a, b)), dim grown)
    ! print (dim (^? keep a))
"#,
        "([2 2], [2], [], [2 2], [2 3])\n[2 2]\n",
    );
}

#[test]
fn variadic_frame_mismatch_is_static_when_known_and_guarded_when_erased() {
    let source = r#"erase(x: array[z]): array[z] := x
use(a: array[z | ~fr... 2], b: array[z | ~fr... 3]): array[z | ~fr... 2] := a
a := form [1n 2n] [1z 2z]
b := form [2n 3n] [1z 2z 3z 4z 5z 6z]
!^ =>
    ! print (dim (use a b))
"#;
    let known = script("known-frame", source);
    let output = canonical_flux()
        .current_dir(known.path())
        .args(["check", "test.flx"])
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("array argument frame axis 1 dimension mismatch"));

    let unknown = script(
        "dynamic-frame",
        &source.replace("use a b", "@ (@ &use a) (erase b)"),
    );
    let out = canonical_flux()
        .current_dir(unknown.path())
        .args(["check", "test.flx"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    for mode in [&[][..], &["run-hir"][..]] {
        let out = canonical_flux()
            .current_dir(unknown.path())
            .args(mode)
            .arg("test.flx")
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr)
            .contains("array argument 2 frame axis 1 dimension mismatch"));
    }
}

#[test]
fn variadic_result_is_checked_and_frame_syntax_remains_restricted() {
    let wrong = script(
        "wrong-result-frame",
        r#"wrong(a: array[z | ~fr... 2]): array[z | ~fr... 2] := form [2n] [0z 0z]
x := form [1n 2n] [3z 4z]
! =>
    ! print (dim (wrong x))
"#,
    );
    let output = canonical_flux()
        .current_dir(wrong.path())
        .args(["run-hir", "test.flx"])
        .output()
        .unwrap();
    assert!(
        !output.status.success() && output.stdout.is_empty(),
        "{output:?}"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("array result frame rank mismatch"));
    for (source, hint) in [
        (
            "f(x: array[z | 2 ~fr...]): array[z] := x",
            "must be the first",
        ),
        (
            "f(x: array[z | ~fr...], y: array[z | ~other...]): array[z | ~missing...] := x",
            "needs a direct framed array input",
        ),
        (
            "f(x: ?array[z | ~fr...]): z := 0z",
            "direct shaped array parameter",
        ),
        (
            "f(x: array[z]): array[z | ~fr...] := x",
            "direct framed array input",
        ),
        (
            "f(x: array[z | ~fr... ~fr]): array[z] := x",
            "also be used as a scalar",
        ),
        (
            "f(x: array[z | ~fr ...]): array[z] := x",
            "natural dimension or dimension variable",
        ),
    ] {
        let f = script("restricted-frame", source);
        let output = canonical_flux()
            .current_dir(f.path())
            .args(["check", "test.flx"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(hint),
            "{output:?}"
        );
    }
}

#[test]
fn bounded_nested_dimensions_preserve_shape_facts_after_substitution() {
    pass_canonical(
        r#"grow(x: [|z | ~n]): [|z | (+ (+ ~n 1) 1)] :=
    \: &+ 0z (\: &+ 0z x)
same(x: [|z | ~n]): [|z | (+ 0 (* 1 (+ ~n 0)))] := x
prove_same(x: [|z | ~n]): [|z | ~n] := same x
twice(x: [|z | ~n]): [|z | (+ ~n 4)] := grow (grow x)
x := [|1z 2z]
result : [|z | 6] := twice x
!^ =>
    ! print (#. result, #. (prove_same x))
"#,
        "([6], [2])\n",
    );
}

#[test]
fn nested_shape_arithmetic_preserves_active_branch_and_authored_overflow() {
    let source = format!(
        r#"wide(x: array[z | ~n 0]): array[z | (* (* ~n {limit}) 0) 0] := x
none(x: array[z | ~n 0]): ?array[z | (* (* ~n {limit}) 0) 0] := ?0
fail(x: array[z | ~n 0]): array[z | (* (* ~n {limit}) 0) 0] ^ s := ^0 "kept"
x : [|z | 2 0] := [| [] [] ]
!^ =>
    ! print (none x, fail x)
    ! print (#. (wide x))
"#,
        limit = usize::MAX,
    );
    let fixture = script("nested-shape-overflow", &source);
    for mode in [&[][..], &["run-hir"][..]] {
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(mode)
            .arg("test.flx")
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"(?0, err kept)\n");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("array result axis 1 computed dimension overflows native array size"),
            "{output:?}"
        );
    }
}

#[test]
fn dimension_admission_bounds_depth_and_total_nodes_before_checking_types() {
    let chain = (0..16).fold("~n".to_owned(), |inner, _| format!("(+ {inner} 0)"));
    let tree = (0..7).fold("~n".to_owned(), |inner, _| format!("(+ {inner} {inner})"));
    for expr in [chain, tree] {
        let source = format!("f(x: [|z | ~n]): [|z | {expr}] := x\n");
        let e = flux_lang::parser::parse(&source).unwrap_err();
        assert!(e.to_string().contains("16 levels or 127 nodes"), "{e}");
    }

    let cases = [
        (
            "f(x: [|z | ~n]): [|z | (+ 0 (* ~missing 1))] := x".to_owned(),
            "needs an unconditional shaped array input",
        ),
        (
            "f(x: ?[|z | ~n]): [|z | (+ 0 (* ~n 1))] := ?! x".to_owned(),
            "needs an unconditional shaped array input",
        ),
        (
            format!("f(x: [|z | ~n]): [|z | (+ ~n (* {} 2))] := x", usize::MAX),
            "computed dimension overflows native array size",
        ),
    ];
    for (source, hint) in cases {
        let e = flux_lang::check_source(&source).unwrap_err();
        assert!(e.to_string().contains(hint), "{e}");
    }
}

#[test]
fn distinct_frame_names_bind_independent_shapes_and_output_uses_its_named_frame() {
    pass_canonical(
        r#"erase(x: [|z]): [|z] := x
first(a: [|z | ~left... 2], b: [|z | ~right... 3]): [|z | ~left... 2] := a
second(a: [|z | ~left... 2], b: [|z | ~right... 3]): [|z | ~right... 3] := b
fail(a: [|z | ~left... 2], b: [|z | ~right... 3]): [|z | ~left... 2] ^ [|z | ~right... 3] := ^0 b
a := [|[1z 2z] [3z 4z]]
b := [|[5z 6z 7z]]
c := [|8z 9z 10z]
known_a : [|z | 2 2] := first a b
known_b : [|z | 1 3] := @@2 second a b
!^ =>
    ! print (#. known_a, #. known_b)
    ! print (#. (@ (@ &second (erase a)) (erase b)), #. (second a c))
    ! print (fail a b)
"#,
        "([2 2], [1 3])\n([1 3], [3])\nerr array [1 3] [5 6 7]\n",
    );
}

#[test]
fn distinct_result_frame_is_not_a_broadcast_or_another_input_frame() {
    let source = r#"wrong(a: [|z | ~a... 2], b: [|z | ~b... 2]): [|z | ~a... 2] := b
a := [|[1z 2z] [3z 4z]]
b := [| [5z 6z] ]
!^ =>
    ! print (#. (wrong a b))
"#;
    let fixture = script("wrong-frame-identity", source);
    for mode in [&[][..], &["run-hir"][..]] {
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(mode)
            .arg("test.flx")
            .output()
            .unwrap();
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("array result frame axis 1 dimension mismatch: expected 2, got 1"),
            "{output:?}"
        );
    }
}

#[test]
fn callable_frame_slot_count_is_bounded() {
    let inputs = (0..9)
        .map(|i| format!("x{i}: [|z | ~frame{i}...]"))
        .collect::<Vec<_>>()
        .join(", ");
    let source = format!("f({inputs}): z := 0z\n");
    let error = flux_lang::check_source(&source).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("at most 8 distinct named variadic array frames"),
        "{error}"
    );
}

#[test]
fn exported_frame_names_and_identity_survive_aliasing_and_reification() {
    let fixture = TempDir::new("exported-frame-identity");
    fixture.write(
        "matrix.flx",
        ">> last\nlast(a: [|z | ~left... 2], b: [|z | ~right... 2]): [|z | ~right... 2] := b\n",
    );
    fixture.write(
        "test.flx",
        r#"<< "./matrix.flx" : m
a := [|[1z 2z] [3z 4z]]
b := [|[5z 6z]]
r : [|z | 1 2] := @ (@ &m.last a) b
!^ =>
    ! print (#. r)
"#,
    );
    let interface = canonical_flux()
        .current_dir(fixture.path())
        .args(["interface", "matrix.flx"])
        .output()
        .unwrap();
    assert!(interface.status.success(), "{interface:?}");
    assert!(
        String::from_utf8_lossy(&interface.stdout)
            .contains("array[z | ~left... 2]->array[z | ~right... 2]->array[z | ~right... 2]"),
        "{interface:?}"
    );

    for mode in [&[][..], &["run-hir"][..]] {
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(mode)
            .arg("test.flx")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"[1 2]\n");
    }
}

#[test]
fn literal_axis_and_rank_callable_summaries_compose_through_result_mapping() {
    pass_canonical(
        r#"<< arr
permute => |:[2 1]
sum => +/[1]
paired_sizes => @:[1 1] (&(+ (# $1) (# $2))) $1 $2
a := [|[1z 2z 3z] [4z 5z 6z]]
via_named := @. &sum &permute
via_sections := @. &(+/[1]) &(|:[2 1])
via_native := @. (@ (@ (@ &arr.fold 1n) &+) 0z) (@ &arr.axes [2n 1n])
named : [|z | 2] := @ via_named a
sections : [|z | 2] := @ via_sections a
native : [|z | 2] := @ via_native a
source : [|z | 2 3] ^ ioerr := ^1 a
wrapped : [|z | 2] ^ ioerr := @: via_sections source
ranked : [|n | 2] := @@2 paired_sizes a a
!^ =>
    ! print (,. named, ,. sections, ,. native, ,. ranked)
    ! print (,. (^? wrapped))
"#,
        "([6 15], [6 15], [6 15], [6 6])\n[6 15]\n",
    );
}

#[test]
fn dynamic_or_invalid_axis_arguments_keep_existing_runtime_failure_order() {
    let source = r#"<< arr
opaque(x: [n]): [n] := x
bad := @ &arr.axes (opaque [3n 1n])
read : !([|z] ^ ioerr) := !^ =>
    ^? ! print "operand"
    [|[1z 2z] [3z 4z]]
!^ =>
    ! print (,. (@ bad (^? ! read)))
"#;
    let fixture = script("higher-order-axis-guard", source);
    let checked = canonical_flux()
        .current_dir(fixture.path())
        .args(["check", "test.flx"])
        .output()
        .unwrap();
    assert!(checked.status.success(), "{checked:?}");
    for mode in [&[][..], &["run-hir"][..]] {
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(mode)
            .arg("test.flx")
            .output()
            .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"operand\n");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("arr.axes requires a complete one-based axis permutation"),
            "{output:?}"
        );
    }
}

#[test]
fn explicit_broadcast_frame_derives_exact_output_and_preserves_rank_zero_and_empty() {
    pass_canonical(
        r#"merge(a: [|z | ~left... 2], b: [|z | ~right... 2]): [|z | ~out... 2] | broadcast ~left ~right ~out := + a b
whole(a: [|z | ~left...], b: [|z | ~right...]): [|z | ~out...] | broadcast ~left ~right ~out := + a b
a := [|[[1z 2z]] [[3z 4z]]]
b := [|[[10z 20z] [30z 40z] [50z 60z]]]
c : [|z | 2 3 2] := merge a b
scalar : [|z |] := #* [] [7z]
two : [|z | 2] := @@2 whole scalar [|1z 2z]
empty : [|z | 0 2] := #* [0n 2n] []
empty_result : [|z | 0 2] := @ (@ &merge empty) [|[8z 9z]]
!^ =>
    ! print (#. c, ,. c)
    ! print (#. two, ,. two, #. empty_result)
"#,
        "([2 3 2], [11 22 31 42 51 62 13 24 33 44 53 64])\n([2], [8 9], [0 2])\n",
    );
}

#[test]
fn declared_broadcast_guard_distinguishes_static_and_dynamic_incompatibility() {
    let known = r#"merge(a: [|z | ~left... 2], b: [|z | ~right... 2]): [|z | ~out... 2] | broadcast ~left ~right ~out := + a b
a := [|[1z 2z] [3z 4z]]
b := [|[5z 6z] [7z 8z] [9z 10z]]
bad := merge a b
"#;
    let error = flux_lang::check_source(known).unwrap_err();
    let hint = "incompatible trailing axes for array broadcasting";
    assert!(error.to_string().contains(hint), "{error}");

    let dynamic = r#"merge(a: [|z | ~left... 2], b: [|z | ~right... 2]): [|z | ~out... 2] | broadcast ~left ~right ~out := =>
    body_must_not_run := // 1z 0z
    + (+ a body_must_not_run) b
a := [|[1z 2z] [3z 4z]]
source : !([|z] ^ ioerr) := !^ =>
    ^? ! print "right operand evaluated"
    [|[5z 6z] [7z 8z] [9z 10z]]
!^ =>
    ! print (#. (@ (@ &merge a) (^? ! source)))
"#;
    let fixture = script("broadcast-guard", dynamic);
    let output = canonical_flux()
        .current_dir(fixture.path())
        .args(["check", "test.flx"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    for mode in [&[][..], &["run-hir"][..]] {
        let out = canonical_flux()
            .current_dir(fixture.path())
            .args(mode)
            .arg("test.flx")
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"right operand evaluated\n");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(hint),
            "{out:?}"
        );
    }
}

#[test]
fn declared_broadcast_result_must_match_the_derived_frame() {
    let source = r#"wrong(a: [|z | ~left... 2], b: [|z | ~right... 2]): [|z | ~out... 2] | broadcast ~left ~right ~out := a
a := [|[1z 2z]]
b := [|[3z 4z] [5z 6z]]
!^ =>
    ! print (#. (wrong a b))
"#;
    let fixture = script("broadcast-output", source);
    for mode in [&[][..], &["run-hir"][..]] {
        let out = canonical_flux()
            .current_dir(fixture.path())
            .args(mode)
            .arg("test.flx")
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .contains("array result frame axis 1 dimension mismatch: expected 2, got 1"),
            "{out:?}"
        );
    }
}

#[test]
fn explicit_broadcast_relation_rejects_unbound_or_aliased_slots() {
    let base = r#"merge(a: [|z | ~left... 2], b: [|z | ~right... 2]): [|z | ~out... 2] | broadcast ~left ~right ~out := + a b
"#;
    for (from, to, hint) in [
        (
            "broadcast ~left ~right ~out",
            "broadcast ~left ~missing ~out",
            "source frame needs",
        ),
        (
            "broadcast ~left ~right ~out",
            "broadcast ~left ~left ~out",
            "two distinct",
        ),
        (
            "broadcast ~left ~right ~out",
            "broadcast ~left ~right ~left",
            "fresh frame name",
        ),
        (": [|z | ~out... 2]", ": [|z | ~left... 2]", "must appear"),
        (
            "broadcast ~left ~right ~out",
            "broadcast ~left ~right ~out, broadcast ~right ~left ~other",
            "at most one",
        ),
    ] {
        let source = base.replace(from, to);
        let error = flux_lang::check_source(&source).unwrap_err();
        assert!(error.to_string().contains(hint), "{error}");
    }
}

#[test]
fn exported_broadcast_qualifier_is_preserved_in_checked_interfaces() {
    let fixture = TempDir::new("exported-broadcast-relation");
    fixture.write(
        "frames.flx",
        r#">> combine
combine(a: [|z | ~a... 2], b: [|z | ~b... 2]): [|z | ~out... 2] | broadcast ~a ~b ~out := + a b
"#,
    );
    fixture.write(
        "test.flx",
        r#"<< "./frames.flx" : f
x := [|[1z 2z]]
y := [|[3z 4z] [5z 6z]]
r : [|z | 2 2] := @ (@ &f.combine x) y
!^ =>
    ! print (,. r)
"#,
    );
    let interface = canonical_flux()
        .current_dir(fixture.path())
        .args(["interface", "frames.flx"])
        .output()
        .unwrap();
    assert!(interface.status.success(), "{interface:?}");
    assert!(
        String::from_utf8_lossy(&interface.stdout)
            .contains("array[z | ~out... 2] | broadcast ~a ~b ~out"),
        "{interface:?}"
    );
    let out = canonical_flux()
        .current_dir(fixture.path())
        .args(["run-hir", "test.flx"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"[4 6 6 8]\n");
}
