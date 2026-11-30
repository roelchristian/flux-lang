use super::fixture::Fixture;

fn with_mergeable(source: &str) -> Fixture {
    let fixture = Fixture::canonical(source);
    fixture.write(
        "aggregation.flx",
        include_str!("../../examples/modules/abstractiones/aggregation.flx"),
    );
    fixture.write(
        "mergeable.flx",
        include_str!("../../examples/modules/abstractiones/mergeable.flx"),
    );
    fixture
}

#[test]
fn mergeable_uses_explicit_order_and_finishes_only_the_combined_state() {
    with_mergeable(
        r#"
<< "mergeable.flx" : m
tag(x: z): s := $"[{x}]"
combine(a: s, b: s): s := $"({a}|{b})"
finish(state: s): s := $"done:{state}"

-- This witness deliberately has no identity law: every call leaves a trace.

trace : m.mergeable[z, s, s] := m.mergeable =>
    identity := "I"
    lift := &tag
    merge := &combine
    finish := &finish

!^ =>
    ! print m.run trace [1z 2z 3z]
    ! print m.run_chunks trace [[1z 2z] [] [3z]]
    ! print (m.run trace [], m.run_chunks trace [], m.run_chunks trace [[]])
"#,
    )
    .accepts(
        "",
        "done:(((I|[1])|[2])|[3])\ndone:(((I|((I|[1])|[2]))|I)|(I|[3]))\n(done:I, done:I, done:(I|I))\n",
    );
}

#[test]
fn the_mergeable_adapter_retains_result_and_stream_types() {
    with_mergeable(
        r#"
<< "aggregation.flx" : a
<< "mergeable.flx" : m
<< "stream"

lift(x: n): n := x
finish(x: n): ?n := ?1 x
sum : m.mergeable[n, n, ?n] := m.mergeable =>
    identity := 0n
    lift := &lift
    merge := &+
    finish := &finish
bad : n^s := ^0 "no input"

!^ =>
    ! print (m.run sum bad, a.run_stream (m.to_aggregation sum) (stream.range 1n 5n))
"#,
    )
    .accepts("", "(?1 0, ?1 15)\n");
}

#[test]
fn mergeable_stops_at_a_failed_lift_before_attempting_merge() {
    let fixture = with_mergeable(
        r#"
<< "mergeable.flx" : m
lift(x: z): z := :z (/ 1z x)
merge(a: z, b: z): z := ?! ?0
sum : m.mergeable[z, z, z] := m.mergeable =>
    identity := 0z
    lift := &lift
    merge := &merge
    finish := &(.)

!^ =>
    ! print m.run_chunks sum [[0z]]
"#,
    );
    for mode in ["", "run-hir"] {
        let out = fixture.cli(mode, "");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(stderr.contains("division by zero"), "{mode}: {stderr}");
        assert!(!stderr.contains("absent"), "{mode}: {stderr}");
    }
}
