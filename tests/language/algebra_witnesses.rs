use super::fixture::Fixture;

fn with_monoid(source: &str) -> Fixture {
    let fixture = Fixture::canonical(source);
    fixture.write(
        "monoid.flx",
        include_str!("../../examples/modules/algebra/monoid.flx"),
    );
    fixture
}

#[test]
fn witnesses_of_the_same_payload_type_choose_distinct_ordered_folds() {
    with_monoid(
        r#"
<< "monoid.flx" : a
add : a.monoid[z] := a.monoid { combine := &+, identity := 0z }
mul : a.monoid[z] := a.monoid { combine := &*, identity := 1z }
cat : a.monoid[s] := a.monoid { combine := &+, identity := "" }
nonempty : a.semigroup[s] := a.semigroup { combine := &+ }
reduce_text => a.reduce (@= cat) .
!^ =>
    ! print (a.reduce add [2z 3z 4z], a.reduce mul [2z 3z 4z])
    ! print (a.reduce add [], a.reduce mul [], reduce_text [])
    ! print (reduce_text ["a" "b" "c"], a.scan cat ["a" "b" "c"])
    ! print (a.reduce1 nonempty [], a.reduce1 nonempty ["a"], a.reduce1 nonempty ["a" "b" "c"])
"#,
    )
    .accepts(
        "",
        "(9, 24)\n(0, 1, )\n(abc, [ a ab abc])\n(?0, ?1 a, ?1 abc)\n",
    );
}

#[test]
fn writer_threads_logs_and_validation_accumulates_only_independent_errors() {
    with_monoid(
        r#"
<< "monoid.flx" : a
steps : a.monoid[[s]] := a.monoid { combine := &+:, identity := [] }
errors : a.semigroup[[s]] := a.semigroup { combine := &+: }
inc : z -> z => + . 1z
fault(x:z):z := :z (/ 1z (- x x))
step(x:z):a.writer[[s], z] := a.writer { value := inc x, log := ["step"] }
!^ =>
    written := a.writer_bind steps &step (a.writer { value := 1z, log := ["begin"] })
    ! print (.value (a.writer_map &inc written), .log written)
    ! print (.value (a.writer_pure steps 4z), .log (a.writer_pure steps 4z))
    ! print (.log (a.tell ["note"]))
    ! print (a.validate_ap errors (a.valid &inc) (a.valid 1z))
    ! print (a.validate_ap errors (a.valid &fault) (a.invalid ["right"]))
    first : a.validation[[s], z -> z] := a.invalid ["left"]
    ! print (a.validate_ap errors first (a.invalid ["right"]))
    ! print (a.validate_ap errors first (a.valid 0z))
    ! print (a.validate_map &fault (a.invalid ["unmapped"]))
"#,
    )
    .accepts(
        "",
        "(3, [begin step])\n(4, [])\n[note]\nvalid 2\ninvalid [right]\ninvalid [left right]\ninvalid [left]\ninvalid [unmapped]\n",
    );
}

#[test]
fn witnesses_reject_wrong_callback_types_and_implicit_conversion() {
    for source in [
        "bad : a.monoid[z] := a.monoid { combine := &-:, identity := 0z }",
        "w : a.semigroup[z] := a.semigroup { combine := &+ }\nbad := a.reduce w [1z]",
    ] {
        let fixture = with_monoid(&format!("<< \"monoid.flx\" : a\n{source}\n"));
        let output = fixture.cli("check", "");
        assert!(!output.status.success() && output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("E0200"), "{stderr}");
    }
}

fn with_ring(source: &str) -> Fixture {
    let fixture = with_monoid(source);
    fixture.write(
        "ring.flx",
        include_str!("../../examples/modules/algebra/ring.flx"),
    );
    fixture
}

#[test]
fn explicit_ring_projections_use_the_declared_domains() {
    with_ring(
        r#"
<< "ring.flx" : a
<< "monoid.flx" : m
rational_semiring := a.ring_semiring (a.field_ring a.rational)
integer_group := a.additive_group a.integer
!^ =>
    ! print (a.difference integer_group 2z 3z, a.power a.natural 2n 8n)
    ! print (a.polynomial rational_semiring (/ 1q 2q) [1q 2q 3q], a.polynomial a.natural 9n [])
    ! print (a.power a.boolean 0b 0n, a.power a.boolean 0b 1n, a.polynomial a.boolean 1b [0b 1b])
    ! print (a.divide a.rational 1q 0q, a.divide a.rational 1q 3q)
    ! print (m.reduce (a.sum_witness rational_semiring) [], m.reduce (a.product_witness rational_semiring) [])
"#,
    )
    .accepts(
        "",
        "(-1, 256)\n(17/4, 0)\n(1b, 0b, 1b)\n(?0, ?1 1/3)\n(0, 1)\n",
    );
}

#[test]
fn ordered_power_never_reassociates_user_methods() {
    with_ring(
        r#"
<< "ring.flx" : a
parenthesize : s -> s -> s => &"({:s}{:s})"
marked : a.semiring[s] := a.semiring { add := &+, multiply := &parenthesize, zero := "", one := "i" }
!^ =>
    ! print (a.power marked "x" 0n, a.power marked "x" 3n)
    ! print (a.power a.boolean 1b 500n)
"#,
    )
    .accepts("", "(i, (((ix)x)x))\n1b\n");
}
