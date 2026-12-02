use super::fixture::{rejects_canonical, Fixture};

#[test]
fn attached_application_derivatives_match_their_prefix_forms() {
    let f = Fixture::canonical(
        r#"
<< "./ops.flx" : m
aligned => m.subtract@:
aligned_ref := &m.subtract@:
bind_it => next@>
walk => next@>/
next(x:z): ?z := ?1 (+ x 1z)
same: [z] -> [z] -> [z] => @:2 m.subtract $1 $2
xs := [10z 20z]
ys := [2z 3z]
!^ =>
    ! print (m.subtract@: xs ys, -@: xs ys, aligned xs ys, @@ aligned_ref (xs, ys), same xs ys)
    ! print ((next@> (?1 7z), bind_it ?0), (next@>/ xs, walk xs))
"#,
    );
    f.write("ops.flx", ">> subtract\nsubtract(a:z,b:z): z := - a b\n");
    f.accepts(
        "",
        "([8 17], [8 17], [8 17], [8 17], [8 17])\n((?1 8, ?0), (?1 [11 21], ?1 [11 21]))\n",
    );
}

#[test]
fn rank_derivatives_accept_intrinsic_reducers_and_can_be_reified() {
    Fixture::canonical(
        r#"
rows => +/@[1]
callback := &+/@[1]
matrix := [| [1z 2z] [3z 4z]]
!^ =>
    ! print (,. (+/@[1] matrix), ,. (rows matrix), ,. (@ callback matrix))
"#,
    )
    .accepts(
        "",
        "([array [] [3] array [] [7]], [array [] [3] array [] [7]], [array [] [3] array [] [7]])\n",
    );
}

#[test]
fn derivative_arity_is_lexical_and_checked() {
    rejects_canonical(
        "f(x:z):z := x\ny := f@: [1z]\n",
        &["an attached aligned map needs callable arity"],
    );
    rejects_canonical(
        "x := +@> (?1 1z)\n",
        &["attached bind or traversal needs a unary callable"],
    );
    rejects_canonical(
        "x := +@[1] [|1z]\n",
        &["attached rank count must match callable arity"],
    );
}

#[test]
fn derivative_formatting_preserves_authored_attachment() {
    let f = Fixture::canonical(
        "next(x:z):?z := ?1 x\nrows => +/@[1]\na := next@> (?1 1z)\nb := next@>/ [1z]\nc := -@: [2z] [1z]\n",
    );
    let result = f.cli("fmt", "");
    assert!(result.status.success(), "{:?}", result);
    let text = String::from_utf8(result.stdout).unwrap();
    for form in ["+/@[1]", "next@>", "next@>/", "-@:"] {
        assert!(text.contains(form), "{text}");
    }
}

#[test]
fn attached_traversal_stays_suspended_and_short_circuits() {
    Fixture::canonical(
        r#"
print_step(x:z): !z := ! =>
    shown := ! print x
    + x 1z
optional_step(x:z): ?z := ? (< x 0z) ?0 (?1 (// 1z x))
pending := print_step@>/ [1z 2z]
!^ =>
    ! print "constructed"
    ! print optional_step@>/ [-1z 0z]
    ! print (! pending)
"#,
    )
    .accepts("", "constructed\n?0\n1\n2\n[2 3]\n");
}

#[test]
fn wide_rank_derivatives_use_one_rank_per_lexical_operand() {
    Fixture::canonical(
        r#"
items(a: [|z], b: [|z], c: [|z]): n := + (+ (# ,. a) (# ,. b)) (# ,. c)
ranked => items@[1 0 1]
reified := &items@[1 0 1]
a := [|[1z 2z]]
b := [|4z 5z]
c := [|[6z 7z 8z]]
!^ =>
    ! print (,. (items@[1 0 1] a b c), ,. (ranked a b c), ,. (@@3 reified a b c))
"#,
    )
    .accepts("", "([6 6], [6 6], [6 6])\n");
}
