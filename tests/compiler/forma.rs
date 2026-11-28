use super::{run_script, script};
use crate::support::{flux, TempDir};
use flux_lang::{hir, infer, parser, resolve};

fn pass(source: &str, expected: &str) {
    let f = script("shape-contract", source);
    for (mode, stdout) in [
        (&["check"][..], ""),
        (&[][..], expected),
        (&["run-hir"][..], expected),
    ] {
        let out = run_script(&f, mode);
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{mode:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), stdout, "{mode:?}");
    }
    let out = run_script(&f, &["fmt", "--check"]);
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
matmul/2 : array[z; ~m ~k] -> array[z; ~k ~n] -> array[z; ~m ~n] => arr.mul $1 $2
transposed(m: array[z; ~r ~c]): array[z; ~c ~r] := |: m
contract(a: array[z; ~m ~k], b: array[z; ~k ~n]): array[z; ~m ~n] :=
    arr.contract [2] [1] a b
a : array[z; 2 3] := form [2 3] [1z 2z 3z 4z 5z 6z]
b := form [3 2] [7z 8z 9z 10z 11z 12z]
c : array[z; 2 2] := matmul a b
same : array[z; 2 2] := contract a b
sum : array[z; 2] := +/ same
!^ =>
    ! print (dim c, ,. c, dim (transposed a), ,. sum)
"#,
        "([2 2], [58 64 139 154], [3 2], [122 293])\n",
    );
}

#[test]
fn rank_zero_empty_arrays_and_broadcasting_have_different_shapes() {
    pass(
        r#"scalar : array[z;] := form [] [2z]
identity(x: array[z;]): array[z;] := + scalar x
rows : array[z; 0 4] := form [0 4] []
columns : array[z; 4] := form [4] [1z 2z 3z 4z]
empty : array[z; 0 4] := + rows columns
lift(x: array[z; _ 4]): array[z; _ 4] := + x 1z
!^ =>
    ! print (dim (identity scalar), dim (lift empty))
"#,
        "([], [0 4])\n",
    );
}

#[test]
fn unknown_shapes_are_guarded_even_through_partial_application() {
    let source = r#"erase(x: array[z]): array[z] := x
join(a: array[z; ~n], b: array[z; ~n]): array[z; ~n] := + a b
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
first(a: array[z; 1], b: array[z]): array[z; 1] := a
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
        r#"one(a: array[z; 1]): array[z; 1] := a
x := one (form [2] [1z 2z])
! => ()
"#,
        "array argument dimension mismatch: expected 1, got 2",
    );
    reject(
        r#"one(a: array[z; 1]): array[z; 1] := a
x := one (form [1 1] [1z])
! => ()
"#,
        "array argument rank mismatch: expected 1, got 2",
    );
    reject(
        r#"bad(a: array[z]): array[z; 1] := a
! => ()
"#,
        "array result shape is not established",
    );
    reject(
        r#"bad(a: array[z; ~n]): array[z; ~m] := a
! => ()
"#,
        "array result dimension ~m must occur in an input shape",
    );
    reject(
        r#"bad(a: ?array[z; 2]): ?array[z] := a
! => ()
"#,
        "shape annotations are only supported on the outer array type",
    );
}

#[test]
fn imported_shapes_are_visible_and_hir_validates_the_admitted_guards() {
    let f = TempDir::new("imported-array-contract");
    f.write(
        "matrix.flx",
        ">> (id)\nid(x: array[z; ~len]): array[z; ~len] := x\n",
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

    let p = parser::parse("id(x: array[z; 2]): array[z; 2] := x\n! => ()\n").unwrap();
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
id(x: array[z; ~n]): array[z; ~n] := x
both(a: array[z; ~n], b: array[z; ~m]): array[z; ~m ~n] :=
    id(x: array[z; ~n], y: array[z; ~m]): array[z; ~m ~n] :=
        arr.contract [] [] y x
    id a b
!^ =>
    ! print (dim (both (id (form [2] [1z 2z])) (form [3] [2z 3z 4z])))
"#,
        "[3 2]\n",
    );
}
