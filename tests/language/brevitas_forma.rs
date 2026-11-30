use crate::support::{canonical_flux, TempDir};

#[test]
fn rectangular_literals_lower_to_the_checked_dense_builder() {
    let source = r#"
v : [|z | 3] := [|1z 2z 3z]
m : [|z | 2 3] := [|
    [1z 2z 3z]
    [4z 5z 6z]
]
empty : [|z | 2 0] := [|[][]]
scalar : [|z |] := #* [] [7z]
cells : [|[z] | 2] := [|([1z]) ([2z 3z])]
dynamic : [|z] := m
pair => [|_ _]
!^ =>
    ! print (#. v, #. m, ,. m)
    ! print (#. empty, #. scalar, #. cells)
    ! print (#. dynamic, ,. (pair 9z 12z))
"#;
    let fixture = TempDir::with_script("brevitas-forma", "array.flx", source);
    for mode in [&["check"][..], &["run-hir"][..], &[][..]] {
        let out = canonical_flux()
            .current_dir(fixture.path())
            .args(mode)
            .arg("array.flx")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{mode:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        if mode != ["check"] {
            assert_eq!(
                out.stdout,
                b"([3], [2 3], [1 2 3 4 5 6])\n([2 0], [], [2])\n([2 3], [9 12])\n"
            );
        }
    }
    let formatted = flux_lang::format_source(source).unwrap();
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
}

#[test]
fn dense_literal_rectangularity_and_homogeneity_are_enforced() {
    for (source, expected) in [
        ("a := [|[1z] [2z 3z]]\n", "ragged"),
        ("a := [|[1z] 2z]\n", "mix rows and cells"),
        ("a := [|1z \"not an integer\"]\n", "cannot unify"),
    ] {
        let fixture = TempDir::with_script("brevitas-forma-invalid", "array.flx", source);
        let out = canonical_flux()
            .current_dir(fixture.path())
            .args(["check", "array.flx"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{source}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(expected),
            "{source}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn rectangular_opener_does_not_steal_existing_bar_headed_sequence_items() {
    let canonical_tokens = |source| {
        flux_lang::lexer::lex_canonical(source)
            .unwrap()
            .into_iter()
            .map(|token| token.text)
            .collect::<Vec<_>>()
    };
    for (source, head) in [("[|: a]", "|:"), ("[||/ a]", "||/"), ("[| =>", "|")] {
        assert_eq!(&canonical_tokens(source)[..2], ["[", head]);
    }
    assert_eq!(canonical_tokens("[|]"), ["[|", "]"]);
    assert_eq!(canonical_tokens("[| > 3z 2z]")[0], "[|");
}
