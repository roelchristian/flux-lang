//! Checked source-level composition of independently chosen contextual heads.

use super::fixture::Fixture;

const MODULE: &str = include_str!("../../examples/modules/effects/composition.flx");

fn fixture(source: &str) -> Fixture {
    let fixture = Fixture::canonical(source);
    fixture.write("composition.flx", MODULE);
    fixture
}

#[test]
fn wrap_map_and_pure_preserve_the_chosen_context_order_across_aliases() {
    fixture(
        r#"<< "./composition.flx" : left
<< "./composition.flx" : right

inc => + . 1z

source : left.compose[[_], ?_, z] := left.wrap [?1 1z ?0 ?1 5z]
map : (z -> z) -> left.compose[[_], ?_, z] -> right.compose[[_], ?_, z] := &right.map
map_inc := @ map &inc
mapped := @ map_inc source
present : left.compose[?_, [_], z] := right.pure 7z
absent : right.compose[?_, [_], z] := right.wrap ?0
none : ?z := ?0
never(x: z): z := ?! none

!^ =>
    ! print (right.unwrap mapped)
    ! print (left.unwrap present)
    ! print (left.unwrap (left.map &never absent))
"#,
    )
    .accepts("", "[?1 2 ?0 ?1 6]\n?1 [7]\n?0\n");
}

#[test]
fn composed_mapping_defers_even_fatal_callbacks_and_preserves_replay() {
    fixture(
        r#"<< "./composition.flx" : cx

none : ?z := ?0
never(x: z): z := ?! none
inc => + . 1z

missing : !?z := ! =>
    mark := ! print "missing"
    ?0

present : !?z := ! =>
    mark := ! print "present"
    ?1 7z

stopped : cx.compose[!_, ?_, z] := cx.map &never (cx.wrap missing)
continued : cx.compose[!_, ?_, z] := cx.map &inc (cx.wrap present)
injected : cx.compose[!_, ?_, z] := cx.pure 11z

!^ =>
    ! print "constructed"
    ! print (! (cx.unwrap stopped))
    ! print (! (cx.unwrap continued))
    ! print (! (cx.unwrap continued))
    ! print (! (cx.unwrap injected))
"#,
    )
    .accepts(
        "",
        "constructed\nmissing\n?0\npresent\n?1 8\npresent\n?1 8\n?1 11\n",
    );
}

#[test]
fn nominal_wrapping_does_not_mix_context_order() {
    let output = fixture(
        r#"<< "./composition.flx" : cx

source : cx.compose[[_], ?_, z] := cx.wrap [?1 4z]
wrong : cx.compose[?_, [_], z] := source
"#,
    )
    .cli("check", "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        output.stdout.is_empty() && !stderr.contains("panicked"),
        "{stderr}"
    );
    assert!(
        stderr.contains("expected") || stderr.contains("unify"),
        "{stderr}"
    );
}

#[test]
fn nested_map_preserves_an_inferred_result_heads_fixed_error_parameter() {
    fixture(
        r#"<< "./composition.flx" : left
<< "./composition.flx" : right

map_inside(x: ~a^~e): [(?~a)^~e] :=
    right.unwrap (left.map &?1 (left.wrap [x]))

success : z^s := ^1 8z
failure : z^s := ^0 "original"

!^ =>
    ! print (map_inside success, map_inside failure)
"#,
    )
    .accepts("", "([ok ?1 8], [err original])\n");
}

#[test]
fn composing_two_monads_does_not_give_the_wrapper_a_bind_instance() {
    let output = fixture(
        r#"<< "./composition.flx" : cx

source : cx.compose[[_], ?_, z] := cx.wrap [?1 4z]
next(x: z): cx.compose[[_], ?_, z] := cx.pure (+ x 1z)
wrong := @>> &next source
"#,
    )
    .cli("check", "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        output.stdout.is_empty() && !stderr.contains("panicked"),
        "{stderr}"
    );
    assert!(
        stderr.contains("bind") || stderr.contains("@>>"),
        "{stderr}"
    );
}
