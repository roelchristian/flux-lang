use crate::support::{canonical_flux, TempDir};

#[test]
fn axis_qualifiers_share_checked_array_contracts() {
    let source = r#"
a := #* [2n 3n] [1z 2z 3z 4z 5z 6z]
empty : array[z] := #* [2n 0n] []
cols : array[z | 3] := +/[1] a
zero := +/[2] empty
tacit_cols => +/[1]
tacit_rows => @:[1] #
captured => + @= # /:[1] + 0z a (+ _ _)
!^ =>
    ! print (,. cols, ,. zero, ,. (tacit_cols a), ,. (tacit_rows a))
    ! print (,. (|:[2 1] a), ,. (/:[1] + 0z a), ,. (\:[1] &+ 0z a))
    ! print (#. (@/[1 2] - a), #. (@:[1 1] (+ (# $1) (# $2)) a a))
    ! print captured 4n 5n
    ! print (#. (@[][2] [2n] # a), ?+ (.:[1] [1n] a), ?+ (.=[1] [1n] (#* [1n 3n] [9z 9z 9z]) a))
"#;
    let fixture = TempDir::with_script("brevitas-axes", "axes.flx", source);
    for mode in [&["check"][..], &["run-hir"][..], &[][..]] {
        let result = canonical_flux()
            .current_dir(fixture.path())
            .args(mode)
            .arg("axes.flx")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{mode:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        if mode != ["check"] {
            assert_eq!(
                String::from_utf8_lossy(&result.stdout),
                "([5 7 9], [0 0], [5 7 9], [3 3])\n([1 4 2 5 3 6], [5 7 9], [0 0 0 1 2 3 5 7 9])\n([], [2])\n12\n([2 2], 1b, 1b)\n",
            );
        }
    }
    let formatted = flux_lang::format_source(source).unwrap();
    assert!(formatted.contains("+/[1]"));
    assert!(formatted.contains("@:[1 1]"));
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
}

#[test]
fn attached_qualifiers_are_static_and_separated_brackets_stay_operands() {
    let source = "sum := +/ [1z 2z]\nvalue := .: [1n] (#* [1n] [7z])\n";
    flux_lang::check_source(source).unwrap();
    for (source, expected) in [
        ("x := +/[0] (#* [1n] [1z])\n", "one-based"),
        ("n := 1n\nx := +/[n] (#* [1n] [1z])\n", "natural literals"),
        ("x := @:[1 2 3] &# (#* [1n] [1z])\n", "wrong number"),
        ("x := +/[1] (#* [1n] [\"x\"])\n", "num"),
    ] {
        let error = flux_lang::check_source(source).unwrap_err();
        assert!(error.to_string().contains(expected), "{source}: {error}");
    }
}
