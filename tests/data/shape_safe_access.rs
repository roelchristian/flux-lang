use super::specialised_arrays::{equivalent_canonical as equivalent, Outcome};
use crate::support::{reject_script, TempDir};

#[test]
fn proved_access_observes_scalar_cells_and_logical_view_order() {
    equivalent(
        r#"<< arr
v := [|10z 20z]
m := [|[1z 2z 3z] [4z 5z 6z]]
coordinate := [2n 3n]
t := |: m
s := arr.sect [1n 2n] [2n 2n] m
scalar : [|z |] := #* [] [7z]
!^ =>
    ! print (arr.get [1n] v, arr.get [2n] v, arr.get coordinate m)
    ! print (arr.get [3n 2n] t, arr.get [2n 1n] t, arr.get [2n 1n] s)
    ! print (arr.get [] scalar, .: [] scalar)
"#,
        Outcome::Ok("(10, 20, 6)\n(6, 2, 5)\n(7, ?1 7)\n"),
        &[],
    );
}

#[test]
fn shaped_wrappers_keep_their_guards_when_reified_or_composed() {
    equivalent(
        r#"<< arr
erase(a: [|z]): [|z] := a
first(a: [|z | 2]): z := arr.get [1n] a
last(a: [|z | 2]): z := arr.get [2n] a
increment(x: z): z := + x 1z
getter := &first
composed := @. &increment &last
a := erase [|10z 20z]
!^ =>
    ! print (first a, @ getter a, @ composed a)
    ! print (@: first [[|3z 4z] [|5z 6z]])
"#,
        Outcome::Ok("(10, 10, 21)\n[3 5]\n"),
        &[],
    );
}

#[test]
fn erased_caller_shape_is_checked_before_entering_the_shaped_wrapper() {
    for call in ["first a", "@ getter a"] {
        equivalent(
            &format!(
                r#"<< arr
erase(a: [|z]): [|z] := a
first(a: [|z | 2]): z := arr.get [1n] a
getter := &first
a := erase [|10z]
!^ =>
    ! print "entered"
    ! print ({call})
"#,
            ),
            Outcome::Fault {
                stdout: "entered\n",
                diagnostic: &["array argument", "dimension mismatch"],
            },
            &[],
        );
    }
}

#[test]
fn unproved_access_is_rejected_without_executing_effects() {
    let diagnostic = "arr.get requires statically in-bounds coordinates and a known shape";
    for declaration in [
        "bad := arr.get [0n] [|1z 2z]",
        "bad := arr.get [3n] [|1z 2z]",
        "bad := arr.get [1n 1n] [|1z 2z]",
        "bad := arr.get [] [|1z 2z]",
        "bad := arr.get [1n] (#* [] [1z])",
        "empty: [|z | 2 0] := [|[] []]\nbad := arr.get [1n 1n] empty",
        "bad(i: n): z := arr.get [i] [|1z 2z]",
        "bad(a: [|z]): z := arr.get [1n] a",
        "bad(a: [|z | _]): z := arr.get [1n] a",
        "bad(a: [|z | ~n]): z := arr.get [1n] a",
        "erase(a: [|z]): [|z] := a\nbad := arr.get [1n] (erase [|1z 2z])",
        "getter := \\(x: [|z]) -> arr.get [1n] x\nbad := @ getter [|1z 2z]",
    ] {
        let source = format!("<< arr\n{declaration}\n!^ =>\n    ! print \"unreachable\"\n");
        let directory = TempDir::with_script("shape-safe-access-rejection", "test.flx", &source);
        reject_script(&directory, "test.flx", &[diagnostic]);
    }
}

#[test]
fn raw_accessor_reification_cannot_bypass_the_proof_requirement() {
    for declaration in [
        "getter : [n] -> [|z] -> z := &arr.get",
        "getter := @ &arr.get [1n]",
    ] {
        let source = format!("<< arr\n{declaration}\n!^ =>\n    ! print \"unreachable\"\n");
        let directory = TempDir::with_script("shape-safe-reference-rejection", "test.flx", &source);
        reject_script(
            &directory,
            "test.flx",
            &["arr.get requires a direct call; use a shaped wrapper for first-class access"],
        );
    }
}

#[test]
fn native_aliases_keep_the_direct_call_and_proof_requirements() {
    equivalent(
        r#"<< "arr" : native
a := [|10z 20z]
coordinate := [2n]
!^ =>
    ! print (native.get coordinate a)
"#,
        Outcome::Ok("20\n"),
        &[],
    );
    for (declaration, diagnostic) in [
        (
            "bad(a: [|z]): z := native.get [1n] a",
            "arr.get requires statically in-bounds coordinates and a known shape",
        ),
        (
            "getter : [n] -> [|z] -> z := &native.get",
            "arr.get requires a direct call; use a shaped wrapper for first-class access",
        ),
        (
            "lie(a: [|z]): [|z | 2] := a\nbad := native.get [1n] (lie [|1z])",
            "array result shape is not established",
        ),
    ] {
        let source =
            format!("<< \"arr\" : native\n{declaration}\n!^ =>\n    ! print \"unreachable\"\n");
        let directory = TempDir::with_script("shape-safe-alias-rejection", "test.flx", &source);
        reject_script(&directory, "test.flx", &[diagnostic]);
    }
}

#[test]
fn optional_shaped_inputs_keep_the_shape_after_unwrapping() {
    equivalent(
        r#"<< arr
first(a: ?[|z | 2]): z := arr.get [1n] (?! a)
getter := &first
!^ =>
    ! print (first (?1 [|10z 20z]), @ getter (?1 [|30z 40z]))
"#,
        Outcome::Ok("(10, 30)\n"),
        &[],
    );
}

#[test]
fn dynamic_lookup_keeps_typed_absence_for_arrays_and_sequences() {
    equivalent(
        r#"<< arr
lookup(i: n, a: [|z]): ?z := .: [i] a
v := [|10z 20z]
!^ =>
    ! print (lookup 0n v, lookup 2n v, lookup 3n v)
    ! print (arr.at [2n] v, arr.at [3n] v, .: [1n 1n] v)
    ! print (.: 1n [10z 20z], .: 0n [10z 20z], .: 3n [10z 20z])
"#,
        Outcome::Ok("(?0, ?1 20, ?0)\n(?1 20, ?0, ?0)\n(?1 10, ?0, ?0)\n"),
        &[],
    );
}

#[test]
fn calibration_retains_the_frozen_calculation_and_handled_rejections() {
    equivalent(
        include_str!("../fixtures/calibration/calibration.flx"),
        Outcome::Ok(include_str!("../fixtures/calibration/expected.stdout")),
        &[],
    );
}

#[test]
fn proved_access_and_dynamic_access_share_one_based_coordinates_not_admission() {
    equivalent(
        r#"<< arr
a := [|10z 20z]
empty: [|z | 2 0] := [|[] []]
!^ =>
    ! print (arr.get [1n] a, .: [1n] a, arr.get [2n] a, .: [2n] a)
    ! print (.: [0n] a, .: [3n] a, .: [] a, .: [1n 1n] empty)
"#,
        Outcome::Ok("(10, ?1 10, 20, ?1 20)\n(?0, ?0, ?0, ?0)\n"),
        &[],
    );
}
