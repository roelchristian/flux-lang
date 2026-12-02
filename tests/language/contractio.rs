use super::fixture::Fixture;

#[test]
fn paired_axis_contraction_distinguishes_intrinsic_identity_from_generic_optionals() {
    Fixture::canonical(
        r#"
subtract/2 : z -> z -> z => -
left := #* [2n 3n] [1z 2z 3z 4z 5z 6z]
right := #* [3n 2n] [7z 8z 9z 10z 11z 12z]
numeric := +/*[2 1] left right
generic := subtract/*[2 1] left right
empty_left : array[z] := #* [2n 0n] []
empty_right : array[z] := #* [0n 3n] []
empty_frame : array[z] := #* [0n 3n] []
broken(a:z,b:z):z := :z (/ 1z 0z)
zero := +/*[2 1] empty_left empty_right
absent := broken/broken[2 1] empty_left empty_right
empty := broken/broken[2 1] empty_frame right
!^ =>
    ! print (#. numeric, ,. numeric, #. generic, ,. generic)
    ! print (#. zero, ,. zero, #. absent, ,. absent, #. empty, ,. empty)
"#,
    )
    .accepts(
        "",
        "([2 2], [58 64 139 154], [2 2], [?1 -44 ?1 -48 ?1 -83 ?1 -90])\n([2 3], [0 0 0 0 0 0], [2 3], [?0 ?0 ?0 ?0 ?0 ?0], [0 2], [])\n",
    );
}

#[test]
fn generic_tensor_finishes_mapping_one_cell_before_reducing_that_cell() {
    let make = |last| {
        Fixture::canonical(&format!(
            r#"
none : ?z := ?0
pair(a:z,b:z):z := ? (= b 3z) (?! none) (* a b)
reduce(a:z,b:z):z := :z (/ 1z 0z)
x := reduce/pair[1 1] [|1z 1z 1z] [|1z 2z {last}z]
!^ =>
    ! print x
"#,
        ))
    };
    for mode in ["run-hir", ""] {
        let mapping = make(3).cli(mode, "");
        let reducing = make(4).cli(mode, "");
        assert!(!mapping.status.success() && mapping.stdout.is_empty());
        assert!(!reducing.status.success() && reducing.stdout.is_empty());
        let mapping = String::from_utf8_lossy(&mapping.stderr);
        let reducing = String::from_utf8_lossy(&reducing.stderr);
        assert!(mapping.contains("cannot unwrap ?0"), "{mapping}");
        assert!(reducing.contains("division by zero"), "{reducing}");
    }
}

#[test]
fn projection_contraction_and_strict_sequence_zip_keep_their_lexical_roles() {
    Fixture::canonical(
        r#"
rows := [.{amount := 2z} .{amount := 3z} .{amount := 7z}]
sum_amount => +/.amount
sum_ref := &+/.amount
!^ =>
    ! print (+/.amount rows, @ sum_ref rows, sum_amount rows)
    ! print (+/* [2z 3z] [4z 5z])
"#,
    )
    .accepts("", "(12, 12, 12)\n23\n");
    let mismatch = Fixture::canonical("x := +/* [2z 3z] [4z]\n!^ =>\n    ! print x\n");
    for mode in ["run-hir", ""] {
        let output = mismatch.cli(mode, "");
        assert!(!output.status.success() && output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("length"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn paired_sequence_map_matches_expanded_order_and_empty_reduction() {
    let fixture = Fixture::canonical(
        r#"
pair(a:z,b:z):z := - a b
sub(a:z,b:z):z := - a b
left := [10z 20z 30z]
right := [1z 2z 3z]
empty : [z] := []
normal => sub/pair
reified := &sub/pair
part := @ reified left
mapped := @: (&(pair .1 .2)) (*. left right)
!^ =>
    ! print (sub/pair left right, @/ sub mapped, normal left right, @ part right)
    ! print (+/* empty empty, */* empty empty, sub/pair empty empty)
"#,
    );
    super::fixture::canonical_execution_matrix(&fixture, &[], |out| {
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(
            out.stdout,
            b"(?1 -36, ?1 -36, ?1 -36, ?1 -36)\n(0, 1, ?0)\n"
        );
    });
}

#[test]
fn paired_sequence_map_validates_length_and_completes_before_reduction() {
    let make = |right| {
        format!(
            r#"
none : ?z := ?0
pair(a:z,b:z):z := ? (= b 3z) (?! none) (* a b)
reduce(a:z,b:z):z := :z (/ 1z 0z)
x := reduce/pair [1z 1z 1z] {right}
!^ =>
    ! print x
"#,
        )
    };
    use super::fixture::assert_canonical_runtime_fault;
    for (right, fault) in [
        ("[3z]", "zip requires equal lengths"),
        ("[1z 2z 3z]", "cannot unwrap ?0"),
        ("[1z 2z 4z]", "division by zero"),
    ] {
        assert_canonical_runtime_fault(&make(right), &[], b"", fault);
    }
}

#[test]
fn paired_sequence_map_does_not_retain_materialized_zip_tuples() {
    use flux_lang::{
        parser::parse,
        semantic::{prepare, Mode, Policy},
        FsInput, RuntimeOptions,
    };

    fn profile(expr: &str, optimize: bool) -> (usize, usize) {
        let ast = parse(&format!(
            "left := .. 1z 1000z\nright := .. 1z 1000z\nx := {expr}\n!^ =>\n    ! print x\n"
        ))
        .unwrap();
        let prepared = prepare(&ast, Mode::Inspection, Policy::TypedOnly).unwrap();
        let mut output = Vec::new();
        let result = prepared
            .view_timed_with_host_options(
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut output,
                RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                },
            )
            .unwrap();
        assert_eq!(output, b"333833500\n");
        (
            result.stats.tracked_peak_bytes.unwrap(),
            result.stats.work_used,
        )
    }

    let paired = profile("+/* left right", false);
    assert_eq!(profile("+/* left right", true), paired);
    for optimize in [false, true] {
        let expanded = profile("+/ (@: (&(* .1 .2)) (*. left right))", optimize);
        assert!(expanded.0 > paired.0, "{expanded:?} vs {paired:?}");
    }
}

#[test]
fn attached_axis_vectors_share_the_named_contraction_contract() {
    Fixture::canonical(
        r#"
<< arr
minus(a:z,b:z):z := - a b
times(a:z,b:z):z := * a b
matrix := [|[1z 2z] [3z 4z]]
generic := minus/times[[2 1] [2 1]] matrix matrix
intrinsic := +/*[[2 1] [2 1]] matrix matrix
named := arr.contract [2n 1n] [2n 1n] matrix matrix
!^ =>
    ! print (#. generic, ,. generic, ,. intrinsic, == intrinsic named)
"#,
    )
    .accepts("", "([], [?1 -28], [30], 1b)\n");
    let invalid = Fixture::canonical("bad := +/*[[1 2] [1]] [|1z] [|2z]");
    let out = invalid.cli("check", "");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("equal width"));
}
