use super::fixture::{rejects_canonical, Fixture};

#[test]
fn dense_projection_preserves_rank_and_exact_shape() {
    Fixture::canonical(
        r#"
a : [|z | 2 2] := [|[1z 2z] [3z 4z]]
b : [|z | 2 2] := [|+ . 1z ; a]
twice => [|* . 2z ; .]
s : [|z |] := #* [] [5z]
t : [|z |] := [|+ . 10z ; s]
!^ =>
    ! print (#. b, ,. b, ,. (twice b), #. t, ,. t)
"#,
    )
    .accepts("", "([2 2], [2 3 4 5], [4 6 8 10], [], [15])\n");
}

#[test]
fn independent_generators_build_rectangular_axes_in_order() {
    Fixture::canonical(
        r#"
x := 10z
matrix := [|+ x y ; x: [1z 2z], y: [x (+ x 20z) 30z]]
vector := [|* n n ; n: [2z 3z 4z]]
zeros : [z] := []
empty : [|z] := [|// x y ; x: [1z 2z], y: zeros]
!^ =>
    ! print (#. matrix, ,. matrix)
    ! print (#. vector, ,. vector, #. empty, ,. empty)
"#,
    )
    .accepts(
        "",
        "([2 3], [11 31 31 12 32 32])\n([3], [4 9 16], [2 0], [])\n",
    );
}

#[test]
fn dense_sources_evaluate_once_before_any_projection() {
    Fixture::canonical(
        r#"
values(label:s, xs:[z]): !([z] ^ ioerr) := !^ =>
    ^? ! print label
    xs
items : [z] := []
!^ =>
    empty := [|// x y ; x: ^? ! values "first" items, y: ^? ! values "second" [0z 0z]]
    ! print (#. empty)
"#,
    )
    .accepts("", "first\nsecond\n[0 2]\n");
}

#[test]
fn dense_comprehensions_reject_selection_ragged_sources_and_implicit_vector_conversion() {
    for (source, hint) in [
        ("bad := [|. ; [|1z 2z], > . 1z]\n", "filters or guards"),
        ("bad := [|. ; [|1z 2z] ; > . 1z]\n", "filters or guards"),
        (
            "bad := [|x ; x: [1z], > x 0z]\n",
            "guards and local bindings",
        ),
        (
            "bad := [|x ; x: [1z], y := 1z]\n",
            "guards and local bindings",
        ),
        ("bad := [|y ; x: [1z], y: [x]]\n", "unknown"),
        (
            "bad := [|x ; x: [1z], x: [2z]]\n",
            "duplicate comprehension binding",
        ),
        ("bad := [|. ; [1z 2z]]\n", "array"),
    ] {
        rejects_canonical(source, &[hint]);
    }
}

#[test]
fn dense_input_precedes_projection_capture_failures() {
    let fixture = Fixture::canonical(
        r#"load : !([|z] ^ ioerr) := !^ =>
    ^? ! print "source"
    [|1z]
!^ =>
    ! print [|(@= // 1z 0z) ; ^? ! load]
"#,
    );
    assert!(fixture.cli("check", "").status.success());
    for mode in ["", "run-hir"] {
        let output = fixture.cli(mode, "");
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"source\n");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("division by zero"),
            "{output:?}"
        );
    }
}

#[test]
fn dense_comprehension_formatting_retains_the_stage_and_rank_limit() {
    let source = "r:=[|+ x y;x:[1z 2z],y:[3z]]\n";
    let formatted = flux_lang::format_source(source).unwrap();
    assert!(formatted.contains(" ; "), "{formatted}");
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    flux_lang::check_source(&formatted).unwrap();

    let generators = (0..17)
        .map(|i| format!("x{i}: [1z]"))
        .collect::<Vec<_>>()
        .join(", ");
    let source = format!("bad := [|x0 ; {generators}]\n");
    rejects_canonical(&source, &["dense comprehension rank exceeds 16"]);
}
