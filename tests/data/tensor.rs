use crate::support::flux;

use super::script::{self, Script};
use super::specialised_arrays::{equivalent, Outcome};

fn run(source: &str, result: Outcome<'_>, limits: &[(&str, &str)]) {
    equivalent(&format!("<< \"arr\"\n{source}"), result, limits);
}

#[test]
fn rank2_broadcasts_frames_not_heterogeneous_strided_cells() {
    run(
        r#"
a := form [2n 1n 3n] [1z 2z 3z 4z 5z 6z]
b := form [1n 4n 2n] ["a" "b" "c" "d" "e" "f" "g" "h"]
cell(x:array[z], y:array[s]):(z,s) := (+/ (,. x), ?! .: [2n] y)
ranker:[n]->(array[z]->array[s]->(z,s))->array[z]->array[s]->array[(z,s)] := &arr.rank2
pairs := @@ ranker ([1n 1n], &cell, a, b)
strided := |: form [2n 3n] [1z 2z 3z 4z 5z 6z]
scalar := form [] [10z]
add_cells(a,b:array[z]):z := + (?! .: [] a) (?! .: [] b)
sums := arr.rank2 [0n 0n] &add_cells strided scalar
!^ =>
    ! print (dim pairs, ,. pairs)
    ! print (dim sums, ,. sums)
"#,
        Outcome::Ok(concat!(
            "([2 4], [(6, b) (6, d) (6, f) (6, h) (15, b) (15, d) (15, f) (15, h)])\n",
            "([3 2], [11 14 12 15 13 16])\n",
        )),
        &[],
    );
}

#[test]
fn rank_and_stack_distinguish_empty_frames_empty_cells_and_rank_zero() {
    run(
        r#"
empty:[z] := []
no_rows := form [0n 3n] empty
two_empty := form [2n 0n] empty
right := form [1n 2n] [10z 20z]
strided := |: form [2n 3n] [1z 2z 3z 4z 5z 6z]
fail(x,y:array[z]):z := :z (/ 1z 0z)
size(x,y:array[z]):n := + (# x) (# y)
keep(x:array[z]):array[z] := x
nested := arr.rank 1n &keep strided
legacy := arr.rankmap 1n &keep strided
flat := arr.stack [2n] nested
flat_empty := arr.stack [3n] (arr.rank 1n &keep no_rows)
scalar_cells := form [2n] [form [] [4z] form [] [5z]]
!^ =>
    ! print (== nested legacy, dim nested, ?! .: [2n] nested)
    ! print (dim flat, ,. flat, dim flat_empty, ,. flat_empty)
    ! print (,. (arr.rank2 [1n 1n] &size two_empty right), ,. (arr.rank2 [1n 1n] &fail no_rows right))
    ! print (dim (arr.stack [] scalar_cells), ,. (arr.stack [] scalar_cells))
"#,
        Outcome::Ok(concat!(
            "(1b, [3], array [2] [2 5])\n",
            "([3 2], [1 4 2 5 3 6], [0 3], [])\n",
            "([2 2], [])\n",
            "([2], [4 5])\n",
        )),
        &[],
    );
}

#[test]
fn immutable_indexing_preserves_logical_view_order_and_last_replacement_wins() {
    run(
        r#"
a := |: form [2n 3n] [1z 2z 3z 4z 5z 6z]
old := arr.gather 1n [3n 1n 3n] a
r := form [2n 2n] [9z 8z 7z 6z]
updated := arr.scatter 1n [2n 2n] r a
empty:[z] := []
unchanged := arr.scatter 1n [] (form [0n 2n] empty) a
leading := arr.gather 1n [] a
!^ =>
    ! print (,. (?! old), ,. (?! updated), ,. a)
    ! print (== a (?! unchanged), dim (?! leading), arr.gather 1n [0n] a)
    ! print (arr.scatter 1n [4n 2n] r a, arr.gather 2n [1361129467683753853853498429727072845824n] a)
"#,
        Outcome::Ok(concat!(
            "([3 6 1 4 3 6], [1 4 7 6 3 6], [1 4 2 5 3 6])\n",
            "(1b, [0 2], ?0)\n",
            "(?0, ?0)\n",
        )),
        &[],
    );
}

#[test]
fn out_of_bounds_gather_does_not_admit_unreachable_result_shape() {
    run(
        "empty : [z] := []\na := form [0n 100000n 100000n] empty\n!^ =>\n    ! print arr.gather 1n [1n] a\n",
        Outcome::Ok("?0\n"),
        &[],
    );
}

#[test]
fn reductions_remember_axis_order_and_distinguish_empty_lanes() {
    run(
        r#"
a := form [2n 2n] [1z 2z 3z 4z]
digits/2:z->z->z => + (* 10z $1) $2
even_flip(flag:b,x:z):b := /= flag (= (% x 2z) 0z)
keep_first(a,b:z):z := :z (/ 1z 0z)
empty:[z] := []
no_cols := form [2n 0n] empty
no_rows := form [0n 2n] empty
!^ =>
    ! print (dim (arr.reds [2n 1n] &digits a), ,. (arr.reds [2n 1n] &digits a))
    ! print (,. (arr.folds [1n 2n] &digits 0z a), ,. (arr.folds [2n] &even_flip 0b a))
    ! print (,. (arr.reds [] &keep_first a), ,. (arr.reds [2n] &keep_first no_cols))
    ! print (,. (arr.folds [2n] &keep_first 7z no_cols), dim (arr.reds [2n] &keep_first no_rows))
"#,
        Outcome::Ok(concat!(
            "([], [?1 1324])\n",
            "([1234], [1b 1b])\n",
            "([?1 1 ?1 2 ?1 3 ?1 4], [?0 ?0])\n",
            "([7 7], [0])\n",
        )),
        &[],
    );
}

#[test]
fn permutation_contraction_and_valid_convolution_use_ordered_numeric_domains() {
    run(
        r#"
a := form [2n 2n] [1.0e16r 1r -1.0e16r 1r]
b := form [2n 2n] [1r 1r 1r 1r]
row_major := arr.contract [1n 2n] [1n 2n] a b
col_major := arr.contract [2n 1n] [2n 1n] a b
p := arr.contract [] [] (form [] [-0.0r]) (form [2n] [1r 2r])
xs := |: form [2n 3n] [1z 2z 3z 4z 5z 6z]
weights := form [2n] [0.5d 2d]
ordinary := arr.conv [1n] weights xs
conv:[n]->array[d]->array[z]->array[d] := &arr.conv
w := arr.window [1n] [2n] xs
oversize := arr.window [2n] [3n] xs
empty:[z] := []
zero := arr.contract [2n] [1n] (form [2n 0n] empty) (form [0n 3n] empty)
!^ =>
    ! print (dim row_major, ,. row_major, ,. col_major, ,. p)
    ! print (dim ordinary, ,. ordinary, == ordinary (@@ conv ([1n], weights, xs)))
    ! print (dim w, ,. w, dim oversize, # oversize)
    ! print (dim zero, ,. zero)
"#,
        Outcome::Ok(concat!(
            "([], [1], [2], [-0 -0])\n",
            "([2 2], [3.0 10.5 5.5 13.0], 1b)\n",
            "([2 2 2], [1 2 4 5 2 3 5 6], [3 0 3], 0)\n",
            "([2 3], [0 0 0 0 0 0])\n",
        )),
        &[],
    );
}

#[test]
fn tensor_callbacks_can_return_actions_but_do_not_execute_them() {
    run(
        r#"
a := form [2n 1n] [1z 2z]
later(x,y:array[z]):!(()^ioerr) := print (+ (+/ (,. x)) (+/ (,. y)))
hold := arr.rank2 [1n 1n] &later a a
!^ =>
    ! print "held"
    ! (?! .: [2n] hold)
"#,
        Outcome::Ok("held\n4\n"),
        &[],
    );
}

#[test]
fn qualified_references_keep_partial_contraction_types_and_nonadjacent_axes() {
    equivalent(
        r#"
<< "arr" : tensor
a := form [2n 3n 2n] (.. 1z 12z)
b := form [2n 2n 3n] (.. 1z 12z)
contract:[n]->[n]->array[z]->array[z]->array[z] := &tensor.contract
part := @ contract [3n 2n]
out := @@ part ([2n 3n], a, b)
!^ =>
    ! print (dim out, ,. out, == out (tensor.contract [3n 2n] [2n 3n] a b))
"#,
        // The first cell visits a=[1,3,5,2,4,6], b=[1,2,3,4,5,6].
        // Moving to either next frame adds six to every element of its cell.
        Outcome::Ok("([2 2], [86 212 212 554], 1b)\n"),
        &[],
    );
}

#[test]
fn first_failure_follows_broadcast_frame_order() {
    run(
        r#"
a := form [2n 1n 1n] [1z 2z]
b := form [1n 2n 1n] [10z 20z]
competing(x,y:array[z]):z :=
    ? (= (?! .: [1n] x) 1z)
        (? (= (?! .: [1n] y) 10z) 0z (:z (/ 1z 0z)))
        (:z (- 0n 1n))
!^ =>
    ! print "before"
    ! print ,. (arr.rank2 [1n 1n] &competing a b)
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["division by zero"],
        },
        &[],
    );
}

#[test]
fn tensor_rejects_inconsistent_checked_element_and_callback_types() {
    for decl in [
        "x := arr.rank2 [1n 1n] &dim a a",
        "x := arr.stack [2n] a",
        "x := arr.gather 1n [1z] a",
        "x := arr.scatter 1n [1n] (form [1n] [1r]) a",
        "x := arr.reds [1n] &~ a",
        "x := arr.folds [1n] &+ 0b a",
        "x := arr.contract [1n] [1n] a (form [2n] [1r 2r])",
        "x := arr.window [1n] [2d] a",
        "f:[n]->array[z]->array[r]->array[r] := &arr.conv",
    ] {
        let source = format!("<< \"arr\"\na := form [2n] [1z 2z]\n{decl}\n");
        let fixture = Script::new("flux-tensor-types", "main.flx", &source);
        script::rejects(&fixture, &source, &["E0200"]);
    }
    let out = flux().args(["doc", "arr.rank2"]).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Arity: 4"));
}

#[test]
fn shape_checks_precede_callbacks_and_index_lookup() {
    for (def, expression, expected) in [
        (
            "b := form [3n 2n] [1z 2z 3z 4z 5z 6z]",
            "arr.rank2 [1n 1n] &fail a b",
            "broadcast",
        ),
        ("", "arr.rank2 [3n 1n] &fail a a", "cell rank"),
        ("", "arr.rank2 [1n] &fail a a", "exactly two"),
        ("", "arr.reds [1n 1n] &+ a", "distinct"),
        ("", "arr.reds [0n] &+ a", "one-based rank"),
        ("", "arr.gather 0n [] a", "one-based rank"),
        ("", "arr.contract [2n] [] a a", "matching dimensions"),
        ("", "arr.scatter 1n [0n] a a", "replacement shape"),
        ("", "arr.window [1n 2n] [2n] a", "one width"),
        ("", "arr.window [1n] [0n] a", "positive"),
        (
            "b := form [1n 2n] [1z 2z]",
            "arr.contract [1n] [1n] a b",
            "matching dimensions",
        ),
        (
            "b := form [1n 2n] [1z 2z]",
            "arr.conv [1n] b a",
            "kernel rank",
        ),
        (
            "empty:[z] := []\ncells := form [2n] [form [0n 1n] empty form [1n 0n] empty]",
            "arr.stack [0n 1n] cells",
            "cell shape",
        ),
    ] {
        let body = format!(
            "a := form [2n 2n] [1z 2z 3z 4z]\n{def}\nfail(x,y:array[z]):z := :z (/ 1z 0z)\n!^ =>\n    ! print \"before\"\n    ! print ({expression})\n"
        );
        run(
            &body,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &[expected],
            },
            &[],
        );
    }
}

#[test]
fn tensor_checks_limits_without_materializing_window_views() {
    let windows = r#"
a := form [2n 4n] [1z 2z 3z 4z 5z 6z 7z 8z]
!^ =>
    ! print "before"
    ! print # (arr.window [2n] [2n] a)
"#;
    // The larger view would require over 16 KiB even for copied packed
    // integers. The input and live frames fit in 12 KiB in either mode.
    run(
        "a := form [2n 64n] (.. 1z 128z)\n!^ =>\n    ! print \"before\"\n    ! print # (arr.window [2n] [32n] a)\n",
        Outcome::Ok("before\n2112\n"),
        &[("FLUX_MAX_MEMORY", "12288")],
    );
    for (limits, diagnostic) in [
        ([("FLUX_MAX_RANK", "2")], "rank"),
        ([("FLUX_MAX_ELEMENTS", "10")], "limit"),
    ] {
        run(
            windows,
            Outcome::Fault {
                stdout: "before\n",
                diagnostic: &["R0001", diagnostic],
            },
            &limits,
        );
    }
    run(
        r#"
a := form [8n 8n] (.. 1z 64z)
!^ =>
    ! print "before"
    ! print # (arr.contract [2n] [1n] a a)
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "limit"],
        },
        &[("FLUX_MAX_WORK", "400")],
    );
    run(
        r#"
a := form [8n 1n 1n] [1z 2z 3z 4z 5z 6z 7z 8z]
b := form [1n 16n 1n] (.. 1z 16z)
fail(x,y:array[z]):z := :z (/ 1z 0z)
!^ =>
    ! print "before"
    ! print # (arr.rank2 [1n 1n] &fail a b)
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "memory"],
        },
        &[("FLUX_MAX_MEMORY", "4096")],
    );
    let picked = "1n ".repeat(64);
    let gather = format!(
        "a := form [3n] [1z 2z 3z]\n!^ =>\n    ! print \"before\"\n    ! print (arr.gather 1n [{}] a)\n",
        picked.trim_end()
    );
    run(
        &gather,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "memory"],
        },
        &[("FLUX_MAX_MEMORY", "4800")],
    );
}
