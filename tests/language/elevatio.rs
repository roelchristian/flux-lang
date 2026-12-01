use super::fixture::Fixture;

#[test]
fn attached_lifts_use_lexical_arity_in_direct_reference_and_tacit_forms() {
    let f = Fixture::canonical(
        r#"
<< "./ops.flx" : m
double(x:z):z := * 2z x
map_it => double@
add_it => +@
forward => late@
late => + _ _
explicit/2 => *@ $1 $2
repeat => +@ . .
held := (&+@)
partial := @ held [1z 2z]
tri_ref := &m.digits@
tri => m.digits@
!^ =>
    ! print (double@ [1z 3z], map_it [1z 3z])
    ! print @: double@ [[1z 3z] [5z]]
    ! print (+@ [1z 2z] [10z 20z], * @ &double 2z 3z)
    ! print (@ partial [10z 20z], add_it [1z 2z] [10z 20z], forward [1z 2z] [10z 20z])
    ! print (explicit [2z 3z] [5z 7z], repeat [1z 3z])
    ! print (m.digits@ [1z 2z] [3z] [4z 5z], @@ tri_ref ([1z 2z], [3z], [4z 5z]), tri [1z 2z] [3z] [4z 5z])
"#,
    );
    f.write(
        "ops.flx",
        ">> digits\ndigits(a:z,b:z,c:z): z := + (* 100z a) (+ (* 10z b) c)\n",
    );
    f.accepts(
        "",
        concat!(
            "([2 6], [2 6])\n",
            "[[2 6] [10]]\n",
            "([11 21 12 22], 12)\n",
            "([11 21 12 22], [11 21 12 22], [11 21 12 22])\n",
            "([10 14 15 21], [2 4 4 6])\n",
            "([134 135 234 235], [134 135 234 235], [134 135 234 235])\n",
        ),
    );
}

#[test]
fn lifts_keep_short_circuit_and_actions_remain_suspended() {
    Fixture::canonical(
        r#"
<< "act"
double(x:z):z := * 2z x
say(message:s): !(()^ioerr) := print message
none : ?z := ?0
left_error : z^s := ^0 "left"
right_error : z^s := ^0 "right"
left : !z := ! =>
    ignored := ! print "left effect"
    2z
right : !z := ! =>
    ignored := ! print "right effect"
    3z
sum := +@ left right
nested := say@ (act.pure "inner effect")
!^ =>
    ! print (double@ none, +@ left_error right_error)
    ! print "still suspended"
    ! print (! sum)
    inner := ! nested
    ! print "not flattened"
    ! inner
"#,
    )
    .accepts(
        "",
        "(?0, err left)\nstill suspended\nleft effect\nright effect\n5\nnot flattened\ninner effect\n",
    );
}

#[test]
fn attached_lifts_do_not_guess_callable_width_or_context_family() {
    for source in [
        "computed := &+\nx := computed@ [1z] [2z]\n",
        "x := +@ [1z]\n",
        "x := +@ [1z] (?1 2z)\n",
        "only/1 => +@\n",
        "add(a:z,b:z):z := + a b\nx := =>\n    add := &-\n    add@ [1z] [2z]\n",
    ] {
        let f = Fixture::canonical(source);
        let out = f.cli("check", "");
        assert!(!out.status.success() && out.stdout.is_empty(), "{source}");
    }
}

#[test]
fn lifting_reserves_one_invocation_slot_for_the_callback() {
    use super::fixture::rejects_canonical;

    let authored = format!(
        "last/64 => $64\n!^ =>\n    ! print @@64 &last {}64z\n",
        "1z ".repeat(63)
    );
    Fixture::canonical(&authored).accepts("", "64\n");
    rejects_canonical(
        "last/64 => $64\nwrapped => last@\n",
        &["arity 1 through 63"],
    );
    rejects_canonical("wrapped := @::64 +\n", &["arity from 2 to 63"]);
}
