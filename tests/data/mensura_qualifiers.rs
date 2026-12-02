//! Attached shape and coordinate vectors do not bypass checked array admission.
use super::specialised_arrays::{equivalent_canonical as equivalent, Outcome};
use crate::support::{canonical_flux, reject_script, TempDir};

#[test]
fn qualified_shapes_and_positions_share_existing_checked_operations() {
    equivalent(
        r#"<< arr
shape_values := [2n 2n]
m : [|z | 2 2] := #*[2 2] [1z 2z 3z 4z]
same := #* shape_values [1z 2z 3z 4z]
t := |: m
scalar : [|z |] := #*[] [9z]
empty : [|z | 2 0] := #*[2 0] []
first(a: [|z | 2 2]): z := .:#[1 1] a
last : [|z | 2 2] -> z => .:#[2 2] .
!^ =>
    ! print (== m same, arr.shape m, arr.shape empty)
    ! print (.:#[1 2] t, arr.get [1n 2n] t, .:#[2 1] t)
    ! print (first m, last m, .:#[] scalar, .: [] scalar)
"#,
        Outcome::Ok("(1b, [2 2], [2 0])\n(3, 3, 2)\n(1, 4, 9, ?1 9)\n"),
        &[],
    );
}

#[test]
fn attached_coordinate_lookup_rejects_missing_proofs() {
    for (source, diagnostic) in [
        (
            "x := .:#[0] [|1z]",
            "coordinates in attached qualifiers are one-based",
        ),
        ("x := .:#[2] [|1z]", "arr.get requires statically in-bounds"),
        (
            "x := .:#[1 1] [|1z]",
            "arr.get requires statically in-bounds",
        ),
        (
            "pick(a: [|z]): z := .:#[1] a",
            "arr.get requires statically in-bounds",
        ),
        (
            "i := 1n\nx := .:#[i] [|1z]",
            "coordinate qualifiers require natural literals",
        ),
        (
            "n := 1n\nx := #*[n] [1z]",
            "shape qualifiers require natural literals",
        ),
    ] {
        let source = format!("{source}\n!^ =>\n    ! print \"unreachable\"\n");
        let fixture = TempDir::with_script("mensura-qualifier-rejection", "test.flx", &source);
        reject_script(&fixture, "test.flx", &[diagnostic]);
    }
}

#[test]
fn formatter_neither_breaks_nor_invents_attachment() {
    let source = r#"size := 1n
a := #*[1] [2z]
b := #* [size] [2z]
c := .:#[1] a
d := .: 1n [2z]
e := #[.{value := 6z}]
f := .: #[.{value := 6z}] a
"#;
    let fixture = TempDir::with_script("mensura-qualifier-format", "test.flx", source);
    let format = || {
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(["fmt", "test.flx"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let initial = format();
    for text in ["#*[1]", "#* [size]", ".:#[1]", ".: 1n", "#[.{", ".: #["] {
        assert!(initial.contains(text), "missing {text} in {initial}");
    }
    std::fs::write(fixture.path().join("test.flx"), &initial).unwrap();
    assert_eq!(format(), initial);
}
