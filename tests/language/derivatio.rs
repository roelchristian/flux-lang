use super::fixture::Fixture;

#[test]
fn named_derivatives_fold_left_and_scan_inclusively() {
    Fixture::canonical(
        r#"
delta/2 : z -> z -> z => - $1 $2
broken(a:z,b:z): z := :z (/ 1z 0z)
reduce_ref := &delta/
scan_ref := &delta\
reduce => delta/
prefix => delta\
second/2 : z -> [z] -> [z] => delta\ $2
empty : [z] := []
!^ =>
    ! print (delta/ [10z 3z 2z], delta\ [10z 3z 2z])
    ! print (@ reduce_ref [10z 3z 2z], @ scan_ref [10z 3z 2z])
    ! print (reduce [10z 3z 2z], prefix [10z 3z 2z], second 0z [10z 3z 2z])
    ! print (broken/ empty, broken/ [9z], broken\ empty, broken\ [9z])
"#,
    )
    .accepts(
        "",
        "(?1 5, [10 7 5])\n(?1 5, [10 7 5])\n(?1 5, [10 7 5], [10 7 5])\n(?0, ?1 9, [], [9])\n",
    );
}

#[test]
fn derived_forms_resolve_qualified_and_forward_local_callables_by_arity() {
    let f = Fixture::canonical(
        r#"
<< "./ops.flx" : m
imported => m.delta/
scan_ref := &m.delta\
local(xs:[z]): ?z := =>
    value := delta/ xs
    delta/2 : z -> z -> z => + $1 $2
    value
!^ =>
    ! print (m.delta/ [10z 3z 2z], imported [10z 3z 2z], @ scan_ref [10z 3z 2z])
    ! print local [10z 3z 2z]
"#,
    );
    f.write("ops.flx", ">> delta\ndelta/2 : z -> z -> z => - $1 $2\n");
    f.accepts("", "(?1 5, ?1 5, [10 7 5])\n?1 15\n");
}

#[test]
fn derivatives_require_a_binary_homogeneous_named_callable() {
    for source in [
        "unary/1 : z -> z => .\nx := unary/ [1z 2z]\n",
        "ternary/3 : z -> z -> z -> z => $1\nx := ternary\\ [1z 2z]\n",
        "less(a:z,b:z):b := < a b\nx := less/ [1z 2z]\n",
        "scoped := &-\nx := scoped/ [1z 2z]\n",
        "sub/2 : z -> z -> z => - $1 $2\nx := =>\n    sub := &+\n    sub/ [1z 2z]\n",
    ] {
        let f = Fixture::canonical(source);
        let out = f.cli("check", "");
        assert!(!out.status.success() && out.stdout.is_empty(), "{source}");
    }
}

#[test]
fn dense_derivatives_preserve_axis_order_shapes_and_empty_lanes() {
    Fixture::canonical(
        r#"
digits(a:z,b:z): z := + (* a 10z) b
broken(a:z,b:z): z := :z (/ 1z 0z)
a := #* [2n 3n] [1z 2z 3z 4z 5z 6z]
empty : array[z] := #* [2n 0n] []
single := #* [1n 3n] [1z 2z 3z]
ordered := digits/[2 1] a
scan := digits\[1] a
trans := digits\[2] (|: a)
none := broken\[2] empty
one := broken\[1] single
!^ =>
    ! print (#. ordered, ,. ordered, ,. (digits/[1 2] a), #. (digits/[1] a))
    ! print (#. scan, ,. scan, #. trans, ,. trans)
    ! print (#. none, ,. none, #. one, ,. one, ,. (broken/[2] empty))
"#,
    )
    .accepts(
        "",
        "([], [?1 142536], [?1 123456], [3])\n([2 3], [1 2 3 14 25 36], [3 2], [1 14 2 25 3 36])\n([2 0], [], [1 3], [1 2 3], [?0 ?0])\n",
    );
}

#[test]
fn intrinsic_scans_share_inclusive_order_and_exact_numeric_promotion() {
    Fixture::canonical(
        r#"
add_real(a:r,b:r): r := + a b
empty : [z] := []
add_prefix := &+\
wide := +\ [170141183460469231731687303715884105727z 2z -3z]
reals := [10000000000000000r 1r -10000000000000000r]
matrix := #* [2n 2n] [2z 3z 5z 7z]
!^ =>
    ! print (+\ empty, @ add_prefix [2z 3z 5z], *\ [2z 3z 5z], +/ [2z 3z 5z], */ [2z 3z 5z])
    ! print wide
    ! print (= (+\ reals) (add_real\ reals), .: 3n (+\ reals))
    ! print (#. (+\[1] matrix), ,. (+\[1] matrix), ,. (*\[2] matrix))
"#,
    )
    .accepts(
        "",
        concat!(
            "([], [2 5 10], [2 6 30], 10, 30)\n",
            "[170141183460469231731687303715884105727 170141183460469231731687303715884105729 170141183460469231731687303715884105726]\n",
            "([1b 1b 1b], ?1 0)\n",
            "([2 2], [2 3 7 10], [2 6 5 35])\n",
        ),
    );
}

#[test]
fn seeded_derivations_preserve_seeds_shapes_and_authored_axis_order() {
    Fixture::canonical(
        r#"
digits(a:z,b:z):z := + (* a 10z) b
fold_ref := &digits/:
scan_ref := &digits\:
fold => digits/:
grid := [|[1z 2z 3z] [4z 5z 6z]]
empty:[|z | 2 0] := [|[] []]
!^ =>
    ! print (digits/: 9z [1z 2z], @@ fold_ref (9z, [1z 2z]), fold 9z [1z 2z])
    ! print (digits\: 9z [1z 2z], @@ scan_ref (9z, []))
    ! print (,. (digits/:[2 1] 9z grid), ,. (digits/:[1 2] 9z grid))
    ! print (#. (digits\:[1] 9z grid), ,. (digits\:[1] 9z grid))
    ! print ,. (digits/:[2] 9z empty)
"#,
    )
    .accepts(
        "",
        "(912, 912, 912)\n([9 91 912], [9])\n([9142536], [9123456])\n([3 3], [9 9 9 91 92 93 914 925 936])\n[9 9]\n",
    );
}

#[test]
fn intrinsic_multi_axis_sum_is_ordered_and_has_exact_empty_identities() {
    Fixture::canonical(
        r#"
a := [|[10000000000000000r 1r] [-10000000000000000r 1r]]
b := #* [2n 2n 2n] [1z 2z 3z 4z 5z 6z 7z 8z]
empty:[|d | 2 0] := [|[] []]
!^ =>
    ! print (,. (+/[1 2] a), ,. (+/[2 1] a), ,. (+/[*] a))
    ! print (#. (+/[1 3] b), ,. (+/[1 3] b))
    ! print (#. (+/[*] empty), ,. (+/[*] empty))
"#,
    )
    .accepts("", "([1], [2], [1])\n([2], [14 22])\n([], [0])\n");
}
