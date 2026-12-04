//! Array semantics and representation contracts.
//! Each group owns an observable guarantee; native route evidence stays explicit.

use crate::script::{self, Script};
use crate::support::semantic::{equivalent, equivalent_canonical, Outcome};
use flux_lang::{
    hir_eval::with_registrum,
    parser,
    semantic::{prepare, Mode},
    FsInput, ResourcePolicy, RuntimeOptions,
};
use std::{fs, io};

fn array_program(source: &str) -> Script {
    Script::new("flux-arrays", "main.flx", &format!("<< \"arr\"\n{source}"))
}

fn rejects(source: &str, expected: &[&str]) {
    script::rejects(&array_program(source), source, expected);
}

fn runtime_rejects(expr: &str, fragment: &str) {
    fails_at_runtime("", expr, &[fragment]);
}

fn fails_at_runtime(defs: &str, expr: &str, expected: &[&str]) {
    let source = format!("<< \"arr\"\n{defs}\n!^ =>\n    ! print ({expr})\n");
    equivalent(&source, Outcome::fault("", expected), &[]);
}

const DECLARATION: &str = r#"<< arr
view(starts:[n], counts:[n], input:array[z]):array[z] := |: (arr.sect starts counts input)
"#;

// Construction.

#[test]
fn reshape_does_not_flatten_ragged_sequences_or_merge_types() {
    array_program(
        r#"
ragged := arr.reshape [2n] [[1z] [2z 3z]]
! =>
    (^ =>
        ^? ! print (arr.shape ragged,arr.ravel ragged)
        ()
    )
"#,
    )
    .accepts("([2], [[1] [2 3]])\n");
    runtime_rejects("arr.reshape [2n 2n] [1z 2z 3z]", "shape");
    runtime_rejects(
        "arr.zip &+ (arr.reshape [2n] [1z 2z]) (arr.reshape [3n] [1z 2z 3z])",
        "broadcast",
    );
}

#[test]
fn rank_zero_and_empty_axes_have_distinct_shapes() {
    array_program(
        r#"
empty:[z] := []
s := arr.reshape [] [7z]
zero := arr.reshape [2n 0n 3n] empty
singleton := arr.reshape [1n 3n] [1z 2z 3z]
b := arr.zip &+ zero singleton
! =>
    (^ =>
        ^? ! print (arr.shape s,arr.ravel s,arr.at [] s,arr.at [1n] s)
        ^? ! print (arr.shape zero,arr.ravel zero,arr.shape b,arr.at [1n 1n 1n] b)
        ()
    )
"#,
    )
    .accepts("([], [7], ?1 7, ?0)\n([2 0 3], [], [2 0 3], ?0)\n");
    runtime_rejects("arr.reshape [] [1z 2z]", "shape");
    runtime_rejects("arr.scan &+ 0z (arr.reshape [] [7z])", "rank");
}

#[test]
fn dense_construction_shape_size_ravel_and_reshape_share_row_major_order() {
    array_program(
        r#"
a := form [2n 3n] [1z 2z 3z 4z 5z 6z]
b := form [3n 2n] a
c := arr.reshape [6n] (,. b)
scalar := form [] [9z]
empty:[z] := []
blank := form [2n 0n 3n] empty
! =>
    (^ =>
        ^? ! print (dim a, # a, ,. a, arr.shape b, arr.ravel c)
        ^? ! print (dim scalar, # scalar, ,. scalar, dim blank, # blank)
        ()
    )
"#,
    )
    .accepts("([2 3], 6, [1 2 3 4 5 6], [3 2], [1 2 3 4 5 6])\n([], 1, [9], [2 0 3], 0)\n");
    fails_at_runtime("", "form [3n] (form [2n] [1z 2z])", &["shape"]);
}

#[test]
fn imported_array_signature_instantiates_across_element_types() {
    let fixture = array_program(
        r#"
<< "types.flx" : t
a := t.keep (arr.reshape [] [2.00d])
b := @ &t.keep (arr.reshape [1] ["flux"])
! =>
    (^ =>
        ^? ! print (arr.ravel a,arr.ravel b)
        ()
    )
"#,
    );
    fs::write(
        fixture.path().join("types.flx"),
        ">> (keep)\nkeep(x:array[~a]):array[~a] := x",
    )
    .unwrap();
    fixture.accepts("([2.00], [flux])\n");
}

#[test]
fn checks_array_argument_callback_and_order_domains() {
    rejects("x:array[z] := [1z]", &["E0200"]);
    rejects(
        "x := @ &arr.shape [1z]",
        &["E0200", "expected: array[", "actual: [z]"],
    );
    rejects(
        "x := arr.map (\\x -> + x 1z) (arr.reshape [1n] [\"s\"])",
        &["E0200"],
    );
    rejects("x := arr.grade (\\x -> x) [1b 0b]", &["ord"]);
}

#[test]
fn huge_shape_is_rejected_without_allocating_a_result() {
    runtime_rejects("arr.reshape [100001n] [1z]", "limit");
}

// Broadcasting.

#[test]
fn trailing_axis_broadcast_and_one_based_coordinates() {
    array_program(
        r#"
left := arr.reshape [2n 1n 3n] [1z 2z 3z 4z 5z 6z]
right := arr.reshape [2n 1n] [10z 20z]
out := arr.zip &+ left right
! =>
    (^ =>
        ^? ! print (arr.shape out,arr.ravel out)
        ^? ! print (arr.at [2n 2n 3n] out,arr.at [0n 1n 1n] out,
            arr.at [1n 3n 1n] out,arr.at [2n 3n] out)
        ()
    )
"#,
    )
    .accepts("([2 2 3], [11 12 13 21 22 23 14 15 16 24 25 26])\n(?1 26, ?0, ?0, ?0)\n");
}

#[test]
fn outer_concatenates_shapes_and_uses_row_major_order() {
    array_program(
        r#"
left := arr.reshape [2n] [2z 3z]
right := arr.reshape [1n 3n] [4z 5z 6z]
product := arr.outer &* left right
! =>
    (^ =>
        ^? ! print (arr.shape product,arr.ravel product)
        ()
    )
"#,
    )
    .accepts("([2 1 3], [8 10 12 12 15 18])\n");
}

#[test]
fn callbacks_reuse_checked_generic_evidence_and_preserve_decimal_scale() {
    array_program(
        r#"
square(x:~a):~a | num ~a := * x x
map(f:~a->~b,data:array[~a]):array[~b] := arr.map f data
a := arr.reshape [2n] [1.20d 2.0d]
b := arr.reshape [2n] [3n 4n]
c := arr.zip &+ a a
! =>
    (^ =>
        ^? ! print (arr.ravel (map &square a),arr.ravel (map &square b),arr.ravel c)
        ()
    )
"#,
    )
    .accepts("([1.4400 4.00], [9 16], [2.40 4.0])\n");
}

#[test]
fn trailing_broadcast_covers_two_arrays_both_scalar_sides_and_zero_width() {
    array_program(
        r#"
a := form [2n 1n 3n] [1z 2z 3z 4z 5z 6z]
b := form [2n 1n] [10z 20z]
c := - a b
d := - 10z (form [2n] [1z 4z])
e := - (form [2n] [1z 4z]) 10z
f := <= a b
scalar := form [] [5z]
empty:[z] := []
zero := + (form [2n 0n 3n] empty) (form [1n 3n] [1z 2z 3z])
! =>
    (^ =>
        ^? ! print (dim c, ,. c, ,. d, ,. e)
        ^? ! print (dim f, ,. f, dim zero, # zero)
        ^? ! print (dim (+ scalar 3z), ,. (+ scalar 3z))
        ^? ! print (== a (form [6n] (,. a)), == a (form [2n 1n 3n] (,. a)))
        ()
    )
"#,
    )
    .accepts(concat!(
        "([2 2 3], [-9 -8 -7 -19 -18 -17 -6 -5 -4 -16 -15 -14], [9 6], [-9 -6])\n",
        "([2 2 3], [1b 1b 1b 1b 1b 1b 1b 1b 1b 1b 1b 1b], [2 0 3], 0)\n",
        "([], [8])\n(0b, 1b)\n"
    ));
    fails_at_runtime(
        "xs:[z] := []",
        "+ (form [0n] xs) (form [2n] [1z 2z])",
        &["broadcast"],
    );
}

#[test]
fn dense_numeric_domains_and_capabilities_remain_static() {
    array_program(
        r#"
square(x:~a):~a | num ~a := * x x
a := form [2n] [1.20d 0.3d]
b := form [2n] [2.0d 3d]
c := @: &square a
sumf:array[d]->array[d]->array[d] := &+
add_scalar:array[d]->d->array[d] := &+
p := @@ sumf (a,b)
s := @@ add_scalar (a,1.0d)
q := / a b
opts := @: (\x -> ?1 x) a
bools := ~ (form [3n] [0b 1b 0b])
! =>
    (^ =>
        ^? ! print (,. c, ,. p, ,. s, ,. q, ,. opts, ,. bools)
        ^? ! print (,. (-: a), ,. (:q a), ,. (&& bools (form [1n] [1b])))
        ()
    )
"#,
    )
    .accepts(concat!(
        "([1.4400 0.09], [3.20 3.3], [2.20 1.3], [3/5 1/10], [?1 1.20 ?1 0.3], [1b 0b 1b])\n",
        "([-1.20 -0.3], [6/5 3/10], [1b 0b 1b])\n"
    ));
    rejects("a:=form [2n] [1z 2z]\nb:=+ a [1z 2z]", &["E0200"]);
    rejects("a:=form [1n] [1q]\nb:=+ a (form [1n] [1r])", &["E0200"]);
    rejects("id(x:z):z:=x\na:=form [1n] [&id]\nb:= == a a", &["E0200"]);
    rejects("a := dim [[1z 2z] [3z]]", &["E0200"]);
}

#[test]
fn dense_power_broadcasts_natural_exponents_on_either_side() {
    array_program(
        r#"
<< "math"
base := form [2n 1n] [2z 3z]
exp := form [1n 3n] [1n 2n 3n]
numeric:array[z]->array[n]->array[z] := &**
! =>
    (^ =>
        ^? ! print (dim (** base exp), ,. (** base exp), ,. (@@ numeric (base,exp)))
        ^? ! print (,. (** 2z exp), ,. (** base 2n), ,. (math.sqrt (form [2n] [4q 9q])))
        ()
    )
"#,
    )
    .accepts("([2 3], [2 4 8 3 9 27], [2 4 8 3 9 27])\n([2 4 8], [4 9], [2 3])\n");
    rejects("a:=form [2n] [1z 2z]\nb:= ** 2z a", &["E0200"]);
}

// Traversal.

#[test]
fn rankmap_checks_rank_and_calls_both_scalar_and_empty_cells() {
    array_program(
        r#"
sum(cell:array[z]):z := +/ arr.ravel cell
measure(cell:array[z]):n := # arr.ravel cell
never(cell:array[z]):n := // 1n 0n
empty:[z] := []
a := arr.reshape [2n 3n] [1z 2z 3z 4z 5z 6z]
r1 := arr.rankmap 1n &sum a
r0 := arr.rankmap 0n &sum a
all := arr.rankmap 2n &sum a
e := arr.rankmap 1n &measure (arr.reshape [2n 0n] empty)
no_cells := arr.rankmap 1n &never (arr.reshape [0n 2n] empty)
! =>
    (^ =>
        ^? ! print (arr.shape r1,arr.ravel r1,arr.shape r0,arr.ravel r0)
        ^? ! print (arr.shape all,arr.ravel all,arr.shape e,arr.ravel e)
        ^? ! print (arr.shape no_cells,arr.ravel no_cells)
        ()
    )
"#,
    )
    .accepts("([2], [6 15], [2 3], [1 2 3 4 5 6])\n([], [21], [2], [0 0])\n([0], [])\n");
    runtime_rejects(
        "arr.rankmap 2n (\\x -> # arr.ravel x) (arr.reshape [1n] [1z])",
        "rank",
    );
}

#[test]
fn last_axis_scan_is_seeded_per_frame_cell_including_empty_axis() {
    array_program(
        r#"
a := arr.reshape [2n 3n] [1z 2z 3z 4z 5z 6z]
result := arr.scan &+ 10z a
empty:[z] := []
seeded := arr.scan &+ 10z (arr.reshape [2n 0n] empty)
! =>
    (^ =>
        ^? ! print (arr.shape result,arr.ravel result)
        ^? ! print (arr.shape seeded,arr.ravel seeded)
        ()
    )
"#,
    )
    .accepts("([2 4], [10 11 13 16 10 14 19 25])\n([2 1], [10 10])\n");
}

#[test]
fn final_axis_reduction_folds_left_and_ramps_keep_seed() {
    array_program(
        r#"
a := form [2n 2n 2n] [10z 3z 12z 4z 11z 1z 9z 4z]
total := +/ a
unseeded := @/ &- a
fromseed := /: &- 100z a
progress := \: &- 100z a
vec := form [3n] [10z 3z 2z]
g:((z->z->z))->array[z]->array[?z] := &@/
! =>
    (^ =>
        ^? ! print (dim total, ,. total, ,. (*/ a), ,. (>/ a), ,. (</ a))
        ^? ! print (dim unseeded, ,. unseeded, dim fromseed, ,. fromseed)
        ^? ! print (dim progress, ,. progress)
        ^? ! print (dim (@/ &- vec), ,. (@/ &- vec), ,. (@@ g (&-,vec)))
        ()
    )
"#,
    )
    .accepts(concat!(
        "([2 2], [13 16 12 13], [30 48 11 36], [?1 10 ?1 12 ?1 11 ?1 9], [?1 3 ?1 4 ?1 1 ?1 4])\n",
        "([2 2], [?1 7 ?1 8 ?1 10 ?1 5], [2 2], [87 84 88 87])\n",
        "([2 2 3], [100 90 87 100 88 84 100 89 88 100 91 87])\n([], [?1 5], [?1 5])\n"
    ));
}

#[test]
fn empty_and_scalar_cells_use_distinct_reduction_contracts() {
    array_program(
        r#"
empty:[z] := []
flags:[b] := []
bad(x,y:z):z := // x 0z
a := form [2n 0n] empty
b := form [2n 0n] flags
none := form [0n 2n] empty
singles := form [2n 1n] [4z 6z]
! =>
    (^ =>
        ^? ! print (dim (+/ a), ,. (+/ a), ,. (*/ a), ,. (>/ a), ,. (@/ &bad a))
        ^? ! print (,. (&&/ b), ,. (||/ b), ,. (@/ &bad singles))
        ^? ! print (dim (/: &bad 9z a), ,. (/: &bad 9z a), dim (\: &bad 9z a), ,. (\: &bad 9z a))
        ^? ! print (dim (@/ &bad none), ,. (@/ &bad none))
        ()
    )
"#,
    )
    .accepts(concat!(
        "([2], [0 0], [1 1], [?0 ?0], [?0 ?0])\n",
        "([1b 1b], [0b 0b], [?1 4 ?1 6])\n([2], [9 9], [2 1], [9 9])\n([0], [])\n"
    ));
    fails_at_runtime("", "+/ (form [] [1z])", &["rank"]);
    fails_at_runtime("", "arr.fold 1n &+ 0z (form [] [1z])", &["axis"]);
}

#[test]
fn explicit_axis_reductions_and_scans_keep_nonreduced_axes_in_order() {
    array_program(
        r#"
a := form [2n 2n 3n] (.. 1z 12z)
red := arr.red 2n &- a
fold := arr.fold 1n &- 100z a
scan := arr.scana 2n &- 100z a
per := arr.axes [3n 1n 2n] a
part := arr.sect [1n 2n 2n] [9n 1n 9n] a
blank := arr.sect [1n 3n 1n] [2n 2n 3n] a
scalar := arr.axes [] (form [] [7z])
! =>
    (^ =>
        ^? ! print (dim red, ,. red, dim fold, ,. fold)
        ^? ! print (dim scan, ,. scan, dim per, ,. per)
        ^? ! print (dim part, ,. part, dim blank, # blank, dim scalar, ,. scalar)
        ()
    )
"#,
    )
    .accepts(concat!(
        "([2 3], [?1 -3 ?1 -3 ?1 -3 ?1 -3 ?1 -3 ?1 -3], [2 3], [92 90 88 86 84 82])\n",
        "([2 3 3], [100 100 100 99 98 97 95 93 91 100 100 100 93 92 91 83 81 79], [3 2 2], [1 4 7 10 2 5 8 11 3 6 9 12])\n",
        "([2 1 2], [5 6 11 12], [2 0 3], 0, [], [7])\n"
    ));
}

#[test]
fn array_map_preserves_suspended_effects_and_ravel_order() {
    array_program(
        r#"
a := form [2n 2n] ["north" "east" "south" "west"]
writes := @: &print a
emit(a,b:!(()^ioerr)):!(()^ioerr) := (! =>
    (^ =>
        ^? ! a
        ^? ! b
        ()
    )
)
! =>
    (^ =>
        ^? ! print (dim writes)
        ^? ! (?! (@/ &emit (,. writes)))
        ()
    )
"#,
    )
    .accepts("[2 2]\nnorth\neast\nsouth\nwest\n");
}

// Geometry.

#[test]
fn axis_reversal_coordinates_and_first_class_primitives_preserve_element_types() {
    array_program(
        r#"
a := form [2n 1n 3n] ["a" "b" "c" "d" "e" "f"]
scalar := form [] [7q]
m:array[s]->array[s] := &|:
r := @ m a
indexes:[n]->array[s]->?s := &.:
! =>
    (^ =>
        ^? ! print (dim r, ,. r, == a (|: r))
        ^? ! print (.: [3n 1n 2n] r, @@ indexes ([2n 1n 1n],r))
        ^? ! print (.: [] scalar, .: [1n] scalar, .: [1n 0n 1n] r, .: [4n 1n 1n] r)
        ^? ! print (@ &dim scalar, @ &# scalar, @ &,. scalar, == scalar (|: scalar))
        ()
    )
"#,
    )
    .accepts("([3 1 2], [a d b e c f], 1b)\n(?1 f, ?1 b)\n(?1 7, ?0, ?0, ?0)\n([], 1, [7], 1b)\n");
}

#[test]
fn dot_matrix_diagonal_and_empty_contractions_are_exact() {
    array_program(
        r#"
a := form [2n 3n] [1q 2q 3q 4q 5q 6q]
b := form [3n 2n] [/ 1q 2q 0q 0q / 1q 3q / 1q 2q / 1q 3q]
m := arr.mul a b
d := arr.dot (form [2n] [1.20d 0.30d]) (form [2n] [2.0d 3d])
xs:[q] := []
zero := arr.mul (form [2n 0n] xs) (form [0n 3n] xs)
emptydot := arr.dot (form [0n] xs) (form [0n] xs)
! =>
    (^ =>
        ^? ! print (dim m, ,. m, dim (arr.diag a), ,. (arr.diag a), d)
        ^? ! print (dim zero, ,. zero, emptydot)
        ()
    )
"#,
    )
    .accepts("([2 2], [2 5/3 5 11/3], [2], [1 5], 3.300)\n([2 3], [0 0 0 0 0 0], 0)\n");
    fails_at_runtime(
        "",
        "arr.dot (form [2n] [1z 2z]) (form [1n] [1z])",
        &["length"],
    );
    fails_at_runtime("", "arr.diag (form [1n] [1z])", &["rank"]);
}

#[test]
fn axis_and_shape_validation_precedes_use_and_resource_overflow() {
    let a = "a:=form [2n 2n] [1z 2z 3z 4z]";
    for expr in [
        "arr.red 0n &- a",
        "arr.fold 3n &- 9z a",
        "arr.scana 0n &+ 0z a",
    ] {
        fails_at_runtime(a, expr, &["axis"]);
    }
    for expr in [
        "arr.axes [1n] a",
        "arr.axes [1n 1n] a",
        "arr.axes [0n 1n] a",
    ] {
        fails_at_runtime(a, expr, &["permut"]);
    }
    fails_at_runtime(a, "arr.sect [0n 1n] [2n 2n] a", &["start"]);
    fails_at_runtime(a, "arr.sect [1n] [2n 2n] a", &["rank"]);
    fails_at_runtime(
        "bad(x,y:z):z := // x 0z\na := form [100000n] (.. 1z 100000z)",
        "arr.scana 1n &bad 0z a",
        &["limit"],
    );
    let overrank = format!("form [{}] [0z]", vec!["1n"; 17].join(" "));
    fails_at_runtime("", &overrank, &["rank"]);
}

// Ordering.

#[test]
fn windows_gather_grade_and_permutation_are_stable_and_checked() {
    array_program(
        r#"
xs := [10z 20z 30z 40z]
key(x:(z,s)):z := .1 x
rows := [(2z,"x") (1z,"first") (1z,"second") (3z,"last")]
g := arr.grade &key rows
! =>
    (^ =>
        ^? ! print (arr.windows 3n xs,arr.windows 5n xs)
        ^? ! print (arr.select [4n 1n 4n] xs,arr.select [0n] xs,arr.select [5n] xs)
        ^? ! print (g,arr.permute g rows)
        ()
    )
"#,
    ).accepts("([[10 20 30] [20 30 40]], [])\n(?1 [40 10 40], ?0, ?0)\n([2 3 1 4], [(1, first) (1, second) (2, x) (3, last)])\n");
    runtime_rejects("arr.windows 0n [1z]", "width");
    runtime_rejects("arr.permute [1n 1n] [1z 2z]", "permut");
    runtime_rejects("arr.permute [1n] [1z 2z]", "permut");
    runtime_rejects("arr.permute [1n 3n] [1z 2z]", "permut");
}

#[test]
fn ordering_paths_share_stability_for_real_and_exact_keys() {
    let decimal = |digit| format!("0.{}{digit}d", "0".repeat(768));
    array_program(&format!(
        r#"
<< "df"
<< "query"
rows := [(-0r,"first") (1r,"high") (0r,"second") (-1r,"low")]
table := #: rows
empty : [(r,s)] := []
wide := [(340282366920938463463374607431768211457z,"b") (0z,"zero")
         (340282366920938463463374607431768211456z,"a")]
decimals := [({},"b") ({},"a") ({},"a2")]
!^ =>
    ! print (@: .2 (>: .1 rows), @: .2 (<: .1 rows), arr.grade &.1 rows)
    ! print (.2 (df.sort &.1 table), .2 (query.run (query.sort &.1 1b (query.from table))))
    ! print (>: .1 empty, arr.grade &.1 empty)
    ! print (@: .2 (>: .1 wide), arr.grade &.1 wide)
    ! print (@: .2 (>: .1 decimals), arr.grade &.1 decimals)
"#,
        decimal('2'),
        decimal('1'),
        decimal('1')
    ))
    .accepts(concat!(
        "([low first second high], [high first second low], [4 1 3 2])\n",
        "([low first second high], [high first second low])\n",
        "([], [])\n",
        "([zero a b], [2 3 1])\n",
        "([a a2 b], [2 3 1])\n"
    ));
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn grade_releases_finished_key_storage_without_waiving_earlier_admission() {
    use crate::support::semantic::{equivalent_policies, Outcome};

    // These ceilings are between the old (keys, indices, result) overlap
    // and the new high-water mark. The lower caps still reject grade itself.
    for (source, out, fits, too_small) in [
        (
            include_str!("../../tests/fixtures/sorting/grade-inline.flx"),
            "(1024, ?1 1, ?1 1024)\n",
            "100000",
            "85000",
        ),
        (
            include_str!("../../tests/fixtures/sorting/grade-wide.flx"),
            "(1024, ?1 1024, ?1 1)\n",
            "230000",
            "215000",
        ),
    ] {
        equivalent_policies(
            source,
            &[
                (Outcome::Ok(out), &[("FLUX_MAX_MEMORY", fits)]),
                (
                    Outcome::fault(
                        "",
                        &["5:12: R0001", "tracked runtime memory limit exceeded"],
                    ),
                    &[("FLUX_MAX_MEMORY", too_small)],
                ),
            ],
        );
    }
}

#[test]
fn grade_selector_failure_keeps_its_original_diagnostic() {
    use crate::support::semantic::{equivalent, Outcome};

    // The selector failure precedes reconstruction, and the completed prior
    // effect remains observable under both execution policies.
    equivalent(
        r#"<< "arr"
input := .. 1z 16z
key(x:z):z := // 1z (- x 2z)
!^ =>
    ! print "before"
    idx := arr.grade &key input
    ! print (# idx)
"#,
        Outcome::fault("before\n", &["3:15: R0001", "division by zero"]),
        &[("FLUX_MAX_MEMORY", "100000")],
    );
}

// Views.

#[test]
fn chained_views_observe_logical_row_major_coordinates() {
    equivalent_canonical(
        r#"
<< "arr"
m := form [2n 3n 4n] (.. 1z 24z)
p := arr.axes [3n 1n 2n] m
r := arr.sect [2n 1n 2n] [2n 2n 9n] p
back := arr.axes [2n 3n 1n] p
t := |: r
reform := form [2n 4n] t
!^ =>
    ! print (dim p, # p, == m back, .: [4n 2n 3n] p)
    ! print (dim r, ,. r, .: [1n 2n 2n] r, .: [1n 1n 0n] r)
    ! print (dim t, ,. t, dim reform, ,. reform)
    ! print (== r (|: t), == reform t, .: [1n 1n 1n] m)
"#,
        Outcome::Ok(concat!(
            "([4 2 3], 24, 1b, ?1 24)\n([2 2 2], [6 10 18 22 7 11 19 23], ?1 22, ?0)\n",
            "([2 2 2], [6 7 18 19 10 11 22 23], [2 4], [6 7 18 19 10 11 22 23])\n",
            "(1b, 0b, ?1 1)\n"
        )),
        &[],
    );
}

#[test]
fn empty_strides_and_rank_zero_views_are_distinct() {
    equivalent_canonical(
        r#"
<< "arr"
xs:[z] := []
a := form [100000n 100000n 0n 100000n] xs
p := |: a
blank := arr.sect [1n 1n 100001n 1n] [2n 4n 1n 3n] p
scalar := form [] [7q]
s := arr.axes [] scalar
!^ =>
    ! print (dim p, # p, ,. p, == a (|: p))
    ! print (dim blank, # blank, .: [1n 1n 1n 1n] blank)
    ! print (dim s, # s, .: [] s, .: [1n] s, == scalar (|: s))
"#,
        Outcome::Ok(concat!(
            "([100000 0 100000 100000], 0, [], 1b)\n",
            "([2 0 0 3], 0, ?0)\n([], 1, ?1 7, ?0, 1b)\n"
        )),
        &[],
    );
}

#[test]
fn strided_scan_and_fold_preserve_seed_cells_and_callback_order() {
    equivalent_canonical(
        r#"
<< "arr"
a := |: (form [2n 3n] (.. 1z 6z))
sub(a,b:z):z := - a b
s := arr.scana 1n &sub 10z a
f := arr.fold 1n &sub 10z a
r := arr.red 2n &sub a
empty:[z] := []
zero := arr.scana 2n &sub 10z (|: (form [0n 2n] empty))
!^ =>
    ! print (dim a, ,. a, dim s, ,. s, ,. f, ,. r)
    ! print (dim zero, ,. zero)
"#,
        Outcome::Ok(concat!(
            "([3 2], [1 4 2 5 3 6], [4 2], [10 10 9 6 7 1 4 -5], [4 -5], [?1 -3 ?1 -3 ?1 -3])\n",
            "([2 1], [10 10])\n"
        )),
        &[],
    );
}

#[test]
fn strided_callbacks_raise_the_first_logical_not_physical_error() {
    equivalent_canonical(
        r#"
f(x:z):z := (? =>
    = x 4z : // 1z 0z
    = x 2z : ?! (?0)
    _ : x
)
!^ =>
    ! print "entered"
    m := |: (form [2n 3n] (.. 1z 6z))
    ! print ,. (@: &f m)
    ! print "unreachable"
"#,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["division by zero", "test.flx:3:"],
        },
        &[],
    );
}

// Native qualification.

#[test]
fn nucleus_dense_views_preserve_rank_offsets_and_work() {
    let source = format!(
        "{DECLARATION}{}",
        r#"
cube := form [2n 3n 4n] (.. 1z 24z)
cropped := view [1n 2n 3n] [2n 2n 2n] cube
list_turn(input:[[z]]):[[z]] := |: input
cells:[z] := []
empty := view [1n 1n] [1n 1n] (form [0n 2n] cells)
single := view [] [] (form [] [5z])
!^ =>
    ! print (dim cropped, arr.ravel cropped)
    ! print (dim empty, arr.ravel empty)
    ! print (dim single, arr.ravel single)
    ! print list_turn [[1z 2z] [3z 4z]]
"#,
    );
    let parsed = parser::parse(&source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm, max_work| {
            let mut stdout = Vec::new();
            let result = with_registrum(vm, || {
                prepared.run_with_host_execution_metrics(
                    &mut FsInput,
                    &mut io::empty(),
                    &[],
                    &mut stdout,
                    RuntimeOptions {
                        optimize,
                        resources: ResourcePolicy {
                            max_work,
                            ..ResourcePolicy::default()
                        },
                    },
                    true,
                )
            });
            (result, stdout)
        };
        let mut baseline = None;
        for vm in [false, true] {
            let (result, stdout) = run(vm, ResourcePolicy::default().max_work);
            let (status, events, costs) = result.unwrap();
            assert_eq!(status.status, 0);
            assert_eq!(
                stdout,
                b"([2 2 2], [7 19 11 23 8 20 12 24])\n([1 0], [])\n([], [5])\n[[1 3] [2 4]]\n"
            );
            assert_eq!(events.nucleus_array_calls, if vm { 6 } else { 0 });
            let work = costs.unwrap().work_units;
            assert_eq!(*baseline.get_or_insert(work), work);
        }
        let budget = baseline.unwrap() - 1;
        let observations = [false, true].map(|vm| {
            let (result, prefix) = run(vm, budget);
            let failure = result.unwrap_err();
            assert!(failure.message.contains("execution limit exhausted"));
            (prefix, failure)
        });
        assert_eq!(observations[0], observations[1]);
    }
}

#[test]
fn nucleus_dense_section_keeps_the_first_dynamic_fault() {
    for (counts, expected) in [
        ("[1n]", "starts and counts must match the array rank"),
        ("[1n 1n]", "starts must be one-based"),
    ] {
        let source = format!(
            r#"{DECLARATION}
input := form [1n 1n] [7z]
!^ =>
    ! print "before"
    ! print view [0n 1n] {counts} input
    ! print "unreachable"
"#,
        );
        let parsed = parser::parse(&source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let errors = [false, true].map(|vm| {
                let mut stdout = Vec::new();
                let error = with_registrum(vm, || {
                    prepared.run_with_host_options(
                        &mut FsInput,
                        &mut io::empty(),
                        &[],
                        &mut stdout,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                    )
                })
                .unwrap_err();
                assert_eq!(stdout, b"before\n");
                assert!(error.message.contains(expected), "{error:?}");
                let span = error.structured().unwrap().primary;
                assert_eq!(
                    &source[span.start..span.end],
                    "(arr.sect starts counts input)"
                );
                error
            });
            assert_eq!(errors[0], errors[1]);
        }
    }
}

// Exact, real and boolean kernel boundaries.

#[test]
fn compact_exact_kernels_widen_without_wrapping_or_rounding() {
    equivalent(
        r#"
s := form [2n] [9223372036854775807z -9223372036854775808z]
u := form [2n] [18446744073709551615n 4294967296n]
w := form [2n] [1361129467683753853853498429727072845824z 3z]
!^ =>
    ! print (,. (+ s 1z), ,. (- s 1z), ,. (-: s))
    ! print (,. (+ u 1n), ,. (* u u))
    ! print (,. (* w 3z), ,. (/ w 4z))
"#,
        Outcome::Ok(concat!(
            "([9223372036854775808 -9223372036854775807], [9223372036854775806 -9223372036854775809], [-9223372036854775807 9223372036854775808])\n",
            "([18446744073709551616 4294967297], [340282366920938463426481119284349108225 18446744073709551616])\n",
            "([4083388403051261561560495289181218537472 9], [340282366920938463463374607431768211456 3/4])\n",
        )),
        &[],
    );
}

#[test]
fn fallback_preserves_decimal_scale_and_exact_fraction_domains() {
    equivalent(
        r#"
<< "arr"
d := form [2n 1n] [1.20d 2.0d]
x := form [1n 2n] [2.00d 0.125d]
q := form [2n 1n] [/ 1q 3q / 2q 7q]
a := + d x
b := * d x
c := + q x
!^ =>
    ! print (dim a, ,. a, ,. b, ,. c)
"#,
        Outcome::Ok("([2 2], [3.20 1.325 4.00 2.125], [2.4000 0.15000 4.000 0.2500], [7/3 11/24 16/7 23/56])\n"),
        &[],
    );
}

#[test]
fn dense_exact_dot_uses_wide_integer_accumulation() {
    equivalent(
        r#"
<< "arr"
a := form [2n] [9223372036854775807z 9223372036854775807z]
b := form [2n] [2z 3z]
!^ =>
    ! print (arr.dot a b)
"#,
        Outcome::Ok("46116860184273879035\n"),
        &[],
    );
}

#[test]
fn native_real_and_boolean_ops_preserve_shape_and_signed_zero() {
    equivalent(
        r#"
<< "math"
left := form [2n 1n] [-0.0r 2r]
right := form [1n 2n] [0r 3r]
x := * left right
neg:array[r]->array[r] := &-:
negated := @ neg x
flag := >= x 1r
!^ =>
    ! print (dim x, ,. x, ,. negated, ,. flag)
    ! print (,. (~ flag), ,. (math.sin (form [2n] [-0.0r 0.0r])))
    ! print (,. (math.exp (form [2n] [0.0r -0.0r])), ,. (&& flag (form [1n] [1b])))
"#,
        Outcome::Ok("([2 2], [-0 -0 0 6], [0 0 -0 -6], [0b 0b 0b 1b])\n([1b 1b 1b 0b], [-0 0])\n([1 1], [0b 0b 0b 1b])\n"),
        &[],
    );
}

#[test]
fn finite_checks_and_natural_underflow_report_the_same_first_failure() {
    equivalent(
        r#"
!^ =>
    ! print "before"
    a := form [2n] [1.0e308r 2r]
    ! print ,. (* a 2r)
    ! print "unreachable"
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "nonfinite"],
        },
        &[],
    );
    equivalent(
        r#"
a := form [3n] [2n 0n 3n]
!^ =>
    ! print ,. (- a 1n)
"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["R0001", "underflow"],
        },
        &[],
    );
}

#[test]
fn compact_conversion_to_real_is_nearest_even_at_integer_boundaries() {
    // Convert the real result back to exact q for an unambiguous assertion of
    // its binary64 value, independent of shortest-decimal formatting.
    equivalent(
        r#"
<< "arr"
signed := form [2n 3n] [
    9007199254740993z 9007199254740995z -9007199254740993z
    -9007199254740995z 9223372036854775807z -9223372036854775808z
]
natural := form [6n] [
    0n 9007199254740993n 9007199254740995n
    18446744073709550591n 18446744073709550592n 18446744073709551615n
]
convert(x:array[z]):array[r] := :r x
!^ =>
    ! print ,. (:q (:r signed))
    ! print ,. (:q (@ &convert (|: signed)))
    ! print ,. (:q (:r (arr.sect [2n] [5n] natural)))
"#,
        Outcome::Ok(concat!(
            "[9007199254740992 9007199254740996 -9007199254740992 -9007199254740996 9223372036854775808 -9223372036854775808]\n",
            "[9007199254740992 -9007199254740996 9007199254740996 9223372036854775808 -9007199254740992 -9223372036854775808]\n",
            "[9007199254740992 9007199254740996 18446744073709549568 18446744073709551616 18446744073709551616]\n"
        )),
        &[],
    );
}
