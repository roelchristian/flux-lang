use super::fixture::Fixture;

fn with_aggregation(source: &str) -> Fixture {
    let fixture = Fixture::canonical(source);
    fixture.write(
        "aggregation.flx",
        include_str!("../../examples/modules/abstractiones/aggregation.flx"),
    );
    fixture
}

#[test]
fn aggregation_adapts_inputs_combines_state_and_finishes_empty_sources() {
    with_aggregation(
        r#"
<< "aggregation.flx" : a
append(acc: s, x: s): s := + acc x
brackets(x: s): s := + "[" (+ x "]")
digits(x: z): s := $"{x}"
positive(x: z): b := > x 0z
fold_text : a.aggregation[s, s, s] := a.aggregation =>
    initial := ""
    step := &append
    finish := &brackets
sum : a.aggregation[z, z, z] := a.aggregation =>
    initial := 0z
    step := &+
    finish := &(.)

combined := a.filter &positive (a.product (a.contramap &digits fold_text) sum)
format_result(x: (s, z)): s := $"{.1 x}:{.2 x}"
display := a.map &format_result combined
none : ?z := ?0
failure : z^s := ^0 "not an input"
success : z^s := ^1 6z

!^ =>
    ! print a.run display [2z -5z 1z -1z 3z]
    ! print (a.run display [], a.run display none, a.run display failure)
    ! print (a.run display (?1 4z), a.run display success)
"#,
    )
    .accepts("", "[213]:6\n([]:0, []:0, []:0)\n([4]:4, [6]:6)\n");
}

#[test]
fn aggregation_stream_pulls_only_the_bounded_input_and_does_not_force_results() {
    with_aggregation(
        r#"
<< "aggregation.flx" : a
<< "stream"

next(i: z): ?(z, z) := ?
    < i 2z
    ?1 (i, + i 1z)
    ?! (?0)

finish(total: z): !(()^ioerr) := print total

sum : a.aggregation[z, z, !(()^ioerr)] := a.aggregation =>
    initial := 0z
    step := &+
    finish := &finish

pending := a.run_stream sum (stream.take 2n (stream.unfold 0z &next))

!^ =>
    ! print "not forced"
    ! pending
"#,
    )
    .accepts("", "not forced\n1\n");
}

#[test]
fn rejected_items_do_not_invoke_an_adapted_step() {
    with_aggregation(
        r#"
<< "aggregation.flx" : a
reciprocal(x: z): q := / 1z x
nonzero(x: z): b := ~ (= x 0z)
sum : a.aggregation[q, q, q] := a.aggregation =>
    initial := 0q
    step := &+
    finish := &(.)

nonzero_reciprocals := a.filter &nonzero (a.contramap &reciprocal sum)

!^ =>
    ! print a.run nonzero_reciprocals [2z 0z 3z 0z]
"#,
    )
    .accepts("", "5/6\n");
}

#[test]
fn aggregation_product_stops_before_the_other_callback_when_the_left_fails() {
    for step_fails in [true, false] {
        let source = format!(
            r#"
<< "aggregation.flx" : a
left_step(acc: z, item: z): z := {}
right_step(acc: z, item: z): z := ?! ?0
left_finish(acc: z): z := :z (/ acc 0z)
right_finish(acc: z): z := ?! ?0
left : a.aggregation[z, z, z] := a.aggregation =>
    initial := 0z
    step := &left_step
    finish := &left_finish
right : a.aggregation[z, z, z] := a.aggregation =>
    initial := 0z
    step := &right_step
    finish := &right_finish

!^ =>
    ! print a.run (a.product left right) {}
"#,
            if step_fails {
                ":z (/ item 0z)"
            } else {
                "+ acc item"
            },
            if step_fails { "[1z]" } else { "[]" },
        );
        let fixture = with_aggregation(&source);
        for mode in ["", "run-hir"] {
            let output = fixture.cli(mode, "");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                !output.status.success() && output.stdout.is_empty(),
                "{stderr}"
            );
            assert!(stderr.contains("division by zero"), "{mode}: {stderr}");
            assert!(!stderr.contains("absent"), "{mode}: {stderr}");
        }
    }
}

#[test]
fn aggregation_rejects_mismatched_steps_and_unadmitted_structures() {
    for case in [
        "bad : a.aggregation[z, z, z] := a.aggregation { initial := 0z, step := &-:, finish := &(.) }",
        "bad := a.run total (#* [1n] [1z])",
    ] {
        let source = format!(
            "<< \"aggregation.flx\" : a\ntotal : a.aggregation[z, z, z] := a.aggregation {{ initial := 0z, step := &+, finish := &(.) }}\n{case}\n"
        );
        let output = with_aggregation(&source).cli("check", "");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && output.stdout.is_empty());
        assert!(error.contains("E0200"), "{case}: {error}");
    }
}
