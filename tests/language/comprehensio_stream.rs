use super::fixture::Fixture;

#[test]
fn dependent_streams_are_depth_first_replayable_and_apply_guards_in_order() {
    Fixture::canonical(
        r#"
<< "stream"
plan := stream[(x, y, bias) ; x: stream.range 1n 3n, > x 1n, y: stream.range 10n x, bias := + x y ; (> .3 12n)]
simple := stream[(* . .) ; stream.range 1n 4n, (> . 1n) ; (< . 12n)]
!^ =>
    ! print (stream.collect plan)
    ! print (stream.collect plan)
    ! print (stream.collect simple)
"#,
    )
    .accepts(
        "",
        "[(2, 11, 13) (3, 10, 13) (3, 11, 14) (3, 12, 15)]\n[(2, 11, 13) (3, 10, 13) (3, 11, 14) (3, 12, 15)]\n[4 9]\n",
    );
}

#[test]
fn pulling_a_prefix_does_not_advance_past_the_infinite_inner_generator() {
    Fixture::canonical(
        r#"
<< "stream"

inc(x: z): z := + x 1z
choose(x: n): stream[z] := ? (= x 1n) (stream.iterate &inc 8z) (stream.repeat (// (:z x) 0z))
plan := stream[y ; x: stream.range 1n 2n, y: choose x]
!^ =>
    ! print "constructed"
    ! print (stream.collect (stream.take 3n plan))
    ! print (stream.collect (stream.take 2n plan))
"#,
    )
    .accepts("", "constructed\n[8 9 10]\n[8 9]\n");
}

#[test]
fn empty_or_bounded_demand_never_calls_later_generator_or_projection() {
    Fixture::canonical(
        r#"
<< "stream"

bad(x: n): stream[z] := stream.repeat (// (:z x) 0z)
empty := stream[y ; x: stream.range 1n 1n, 0b, y: bad x]
pending := stream[y ; x: stream.range 1n 1n, y: bad x]
!^ =>
    ! print (stream.collect empty)
    ! print (stream.collect (stream.take 0n pending))
"#,
    )
    .accepts("", "[]\n[]\n");
}

#[test]
fn a_strict_sequence_is_not_an_implicit_lazy_generator_source() {
    for source in [
        "bad := stream[. ; [2z]]",
        "bad := stream[x ; x: [2z]]",
        "<< \"stream\"\nbad := stream[y ; x: stream.range 1n 2n, y: [x]]",
    ] {
        let fixture = Fixture::canonical(&format!("{source}\n"));
        let out = fixture.cli("check", "");
        assert!(!out.status.success(), "accepted: {source}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("stream"),
            "{:?}",
            out
        );
    }
}

#[test]
fn generated_stream_leaves_do_not_require_the_stream_module_name() {
    Fixture::canonical(
        r#"
<< "stream" : lazy
plan := stream[(+ x 1z) ; x: lazy.from [1z 2z]]
!^ =>
    ! print (lazy.collect plan)
"#,
    )
    .accepts("", "[2 3]\n");
}
