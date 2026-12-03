use crate::fixture::Fixture;

#[test]
fn complex_methods_and_named_scalars_lift_over_one_level() {
    let fixture = Fixture::canonical(
        r#"
<< cx
sum(a:z,b:z,c:z):z := + a (+ b c)
point := cx.make [3 5] [4 12]
magnitude := cx.abs point
mixed := sum 1 [2 3] [4 5]
!^ =>
    ! print (cx.re point, magnitude, mixed, sum 1 2 3)
"#,
    );
    for mode in ["", "run-hir"] {
        fixture.accepts(mode, "([3 5], [5 13], [7 9], 6)\n");
    }
}

#[test]
fn dense_lifts_keep_shape_rank_zero_and_empty_outputs() {
    let fixture = Fixture::canonical(
        r#"
<< cx
<< arr
sum(a:z,b:z):z := + a b
dense : [|z | 2 3] := sum [|[10] [20]] [|1 2 3]
rank0 : [|cx |] := cx.make 2 (form [] [3r])
empty : [|cx | 0 2] := cx.make (#*[0n 2n] []) 0
first := arr.get [1n 2n] dense
!^ =>
    ! print (dim dense, ,. dense, dim rank0, ,. cx.im rank0, dim empty, first)
"#,
    );
    for mode in ["", "run-hir"] {
        fixture.accepts(mode, "([2 3], [11 12 13 21 22 23], [], [3], [0 2], 12)\n");
    }
}

#[test]
fn preserves_existing_generic_collection_and_first_class_calls() {
    let fixture = Fixture::canonical(
        r#"
<< cx
id => .
sum(xs:[z]):z := +/ xs
add(xs:[z], y:z):z := + (+/ xs) y
sq => * . .
points := sq [2z 3z]
squares : [|r | 2] := sq [|2r 3r]
point := cx.make 3 4
real : cx -> r := &cx.re
!^ =>
    ! print (id [2z 3z], sum [2z 3z], add [2z 3z] 5, @ real point, points, ,. squares)
"#,
    );
    for mode in ["", "run-hir"] {
        fixture.accepts(mode, "([2 3], 5, 10, 3, [4 9], [4 9])\n");
    }
}

#[test]
fn checks_alignment_before_a_callback_and_never_calls_it_for_empty_inputs() {
    let fixture = Fixture::canonical(
        "quot(a:z,b:z):z := // a b\nnone : [z] := quot [] 0z\n!^ =>\n    ! print none\n",
    );
    fixture.accepts("run-hir", "[]\n");
    let mismatch =
        Fixture::canonical("quot(a:z,b:z):z := // a b\n!^ =>\n    ! print quot [4z 8z] [0z]\n");
    for mode in ["", "run-hir"] {
        let result = mismatch.cli(mode, "");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && stderr.contains("equal sequence lengths"),
            "{stderr}"
        );
    }
}

#[test]
fn never_lifts_mixed_collections_or_non_scalar_callable_signatures() {
    for (source, message) in [
        ("<< cx\nvalue := cx.make [1r] [|2r]\n", "cannot mix"),
        ("<< cx\nvalue := cx.make [[1r]] 0r\n", "unify"),
        ("<< cx\nvalue := cx.make [1z] 0r\n", "unify"),
        (
            "add(xs:[z], y:z):z := + (+/ xs) y\nvalue := add [1z] [2z]\n",
            "unify",
        ),
        ("delayed(x:z):!z := @1 x\nvalue := delayed [1z]\n", "unify"),
    ] {
        let result = Fixture::canonical(source).cli("check", "");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && stderr.contains(message),
            "{source}: {stderr}"
        );
    }
}

#[test]
fn evaluates_lift_sources_once_before_visiting_cells() {
    let fixture = Fixture::canonical(
        r#"
add(a:z,b:z):z := + a b
left := !^ =>
    ! print "left"
    [4z 8z]
right := !^ =>
    ! print "right"
    1z
!^ =>
    ! print add (!^ left) (!^ right)
"#,
    );
    for mode in ["", "run-hir"] {
        fixture.accepts(mode, "left\nright\n[5 9]\n");
    }
}

#[test]
fn imports_preserve_checked_numeric_lifting_and_generic_identity() {
    let fixture = Fixture::canonical(
        r#"
<< "extension.flx" : ext
!^ =>
    ! print (ext.sq [2z 3z], ext.identity [2z 3z])
"#,
    );
    fixture.write(
        "extension.flx",
        "sq(x:~a):~a | num ~a := * x x\nidentity(x:~a):~a := x\n>> sq identity\n",
    );
    fixture.accepts("run-hir", "([4 9], [2 3])\n");
}

#[test]
fn computed_scalar_operands_keep_existing_numeric_context() {
    let fixture = Fixture::canonical(
        " << cx\nid(x:r):r := x\npoint := cx.make (/ 1 2) 0r\nvalue := id (/ 1 2)\n!^ =>\n    ! print (cx.re point, value)\n"
            .trim_start(),
    );
    fixture.accepts("run-hir", "(0.5, 0.5)\n");
}
