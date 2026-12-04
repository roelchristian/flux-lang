//! Composition, contextual collection and pipelines.
use super::fixture::{accepts_canonical_script as run, accepts_with_policies, Fixture};
use crate::support::{canonical_flux, TempDir};
use flux_lang::lexer;

fn modes(source: &str, expected: &str) {
    let formatted = flux_lang::format_source(source).unwrap();
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    accepts_with_policies(source, expected);
    if formatted != source {
        accepts_with_policies(&formatted, expected);
    }
}

#[test]
fn kleisli_composition_resolves_all_existing_bind_contexts() {
    modes(
        r#"
option(x:z):?z := ? (> x 0z) (?1 (+ x 1z)) ?0
double(x:z):?z := ?1 (* x 2z)
invalid(x:z):?z := ?1 (// x 0z)
first(x:z):z^s := ^0 "first"
unused(x:z):z^s := ^1 (// x 0z)
expand(x:z):[z] := [x (+ x 1z)]
spread(x:z):[z] := [x (-: x)]
compose : (z -> ?z) -> (z -> ?z) -> z -> ?z := &@>.
named : z -> ?z => @>. double option
nested/2 : z -> z -> ?z => @>. double (option (+ $1 $2))
ordinary := @>. &double &option
declared/1 : z -> ?z := @>. &double &option
from_ref := @@ &@>. (&double, &option)
partial := @ &@>. &double
skips := @>. &invalid &option
throws := @>. &unused &first
seq := @>. &spread &expand
scope(x:z):?z :=
    pair := @>. &double &up
    up(y:z):?z := ?1 (+ y 9z)
    double(y:z):?z := ?1 (* y 3z)
    @ pair x
!^ =>
    ! print (@ ordinary 4z, named 4z, nested 2z 2z, @ from_ref 4z, declared 4z)
    ! print (@ (@ partial &option) 4z, @ (@ (@ compose &double) &option) 4z)
    ! print (@ skips 0z, @ throws 1z, @ seq 4z, scope 1z)
"#,
        "(?1 10, ?1 10, ?1 10, ?1 10, ?1 10)\n(?1 10, ?1 10)\n(?0, err first, [4 -4 5 -5], ?1 30)\n",
    );
}

#[test]
fn contextual_collection_selects_from_input_or_expected_output() {
    modes(
        r#"
wrapped : [z^s] := [^1 1z ^1 2z]
failures : [z^s] := [^0 "first" ^0 "second"]
optional_ref : [?z] -> ?[z] := &@//
collect : [z^s] -> [z]^s => @//
empty : ?[z] := @// []
!^ =>
    ! print (@// [?1 3z ?1 4z], @ optional_ref [?1 3z ?0], empty)
    ! print (collect wrapped, @// failures, @ &@// [?1 9z])
"#,
        "(?1 [3 4], ?0, ?1 [])\n(ok [1 2], err first, ?1 [9])\n",
    );
}

#[test]
fn sequence_collection_and_traversal_work_in_every_callable_form() {
    modes(
        r#"
<< "seq" : alternatives

choices(x:z):[z] := [x -: x]
source := [[1z 2z] [3z 4z]]
qualified : (z -> [z]) -> [z] -> [[z]] := &alternatives.traverse
from_ref : [[z]] -> [[z]] := &@//
symbolic : [z] -> [[z]] => @>/ choices
qualified_tacit : [z] -> [[z]] => alternatives.traverse choices
partial := @ &@>/ &choices
empty : [[z]] := @// []

!^ =>
    ! print (@// source, alternatives.collect source, @ from_ref source, @ &@// source)
    ! print (@>/ &choices [1z 2z], symbolic [1z 2z], qualified_tacit [1z 2z])
    ! print (@ partial [1z 2z], @@ qualified (&choices, [1z 2z]), empty)
"#,
        concat!(
            "([[1 3] [1 4] [2 3] [2 4]], [[1 3] [1 4] [2 3] [2 4]], [[1 3] [1 4] [2 3] [2 4]], [[1 3] [1 4] [2 3] [2 4]])\n",
            "([[1 2] [1 -2] [-1 2] [-1 -2]], [[1 2] [1 -2] [-1 2] [-1 -2]], [[1 2] [1 -2] [-1 2] [-1 -2]])\n",
            "([[1 2] [1 -2] [-1 2] [-1 -2]], [[1 2] [1 -2] [-1 2] [-1 -2]], [[]])\n",
        ),
    );
}

#[test]
fn sequence_collection_matches_a_prefix_expansion_oracle() {
    let mut source = String::from("!^ =>\n");
    let mut expected = String::new();
    // Exhaust all three-dimensional cardinalities from zero through three.
    // Grow rows prefix-first in the test to avoid duplicating the odometer.
    for case in 0..64 {
        let widths = [case / 16, case / 4 % 4, case % 4];
        let mut rows = vec![String::new()];
        let mut choices = Vec::new();
        for (index, width) in widths.into_iter().enumerate() {
            let alternatives = (0..width)
                .map(|slot| (index + 1) * 10 + slot)
                .collect::<Vec<_>>();
            choices.push(format!(
                "[{}]",
                alternatives
                    .iter()
                    .map(|x| format!("{x}z"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
            rows = rows
                .into_iter()
                .flat_map(|row| {
                    alternatives.iter().map(move |item| {
                        if row.is_empty() {
                            item.to_string()
                        } else {
                            format!("{row} {item}")
                        }
                    })
                })
                .collect();
        }
        use std::fmt::Write as _;
        writeln!(
            source,
            "    dimensions_{case} : [[z]] := [{}]",
            choices.join(" ")
        )
        .unwrap();
        writeln!(source, "    ! print @// dimensions_{case}").unwrap();
        writeln!(
            expected,
            "[{}]",
            rows.iter()
                .map(|row| format!("[{row}]"))
                .collect::<Vec<_>>()
                .join(" ")
        )
        .unwrap();
    }
    modes(&source, &expected);
}

#[test]
fn sequence_traversal_stops_at_empty_and_preserves_suspended_payloads() {
    modes(
        r#"
<< "seq"

choose(x:z):[z] := ? (= x 0z) [] [// 1z (- x 2z)]
never(x:z):[z] := [// x 0z]
defer(x:z):[!(()^ioerr)] := [print x]
opt(x:z):[?z] := [?1 x ?0]
empty:[z] := []

!^ =>
    ! print (@>/ &choose [1z 0z 2z], seq.traverse &never empty, @// [[0z] [] [1z 2z]])
    saved := @>/ &defer [7z 8z]
    ! print (@>/ &opt [1z], # saved)
    ! print "before forcing"
    row := ?! .: 1n saved
    ! (?! .: 2n row)
"#,
        "([], [[]], [])\n([[?1 1] [?0]], 1)\nbefore forcing\n8\n",
    );
}

#[test]
fn construction_is_strict_and_action_payloads_are_never_implicitly_unwrapped() {
    modes(
        r#"
make_left(u:()) : !(z^s -> !z) := ! =>
    printed := ! print "left operand"
    &finish
make_right(u:()) : !(z -> !(z^s)) := ! =>
    printed := ! print "right operand"
    &start
start(x:z) : !(z^s) := ! =>
    printed := ! print "source"
    ^0 "kept"
finish(value:z^s) : !z := ! =>
    printed := ! print value
    12z
!^ =>
    saved := @>. (! make_left ()) (! make_right ())
    ! print "constructed"
    suspended := @ saved 7z
    stacked := @// [start 9z start 8z]
    ! print "suspended"
    ! print (! suspended)
    ! print (! suspended)
    ! print (! stacked)
"#,
        "left operand\nright operand\nconstructed\nsuspended\nsource\nerr kept\n12\nsource\nerr kept\n12\nsource\nsource\n[err kept err kept]\n",
    );
}

#[test]
fn ambiguity_effects_and_retired_tokens_do_not_change_semantics() {
    for (source, expected) in [
        ("x := @// []\n", "concrete supported context"),
        ("x := @// [1z]\n", "concrete supported context"),
        ("x := &@//\n", "concrete supported context"),
        ("x := &@>.\n", "concrete supported context"),
        (
            "a(x:z): z^s := ^1 x\nb(x:z): z^z := ^1 x\nx := @>. &a &b\n",
            "unify",
        ),
        (
            "a(x:z): !z := ! =>\n    x\nb(x:z): !(z^s) := ! =>\n    ^1 x\nc := @>. &a &b\n",
            "unify",
        ),
        ("x := @> 1z\n", "retired I/O operator"),
    ] {
        let fixture = TempDir::with_script("flux-compositio", "main.flx", source);
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(["check", "main.flx"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(expected),
            "{source}: {error}"
        );
    }
    let canonical: Vec<_> = lexer::lex_canonical("@>. @// @>")
        .unwrap()
        .into_iter()
        .map(|t| t.text)
        .collect();
    let default: Vec<_> = lexer::lex("@>. @// @>")
        .unwrap()
        .into_iter()
        .map(|t| t.text)
        .collect();
    assert_eq!(canonical, ["@>.", "@//", "@>"]);
    assert_eq!(default, canonical);
}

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

#[test]
fn implicit_pipeline_works_as_a_value_or_unary_function() {
    run(
        r#"
sum_squares => |> =>
    @: (* . .)
    ?: (> . 100z)
    +/
t := |> =>
    .. 1z 100z
    @: (* . .)
    ?: (> . 100z)
    +/
u := | =>
    100z
    11z
!^ =>
    ! print (t, sum_squares [1z 11z 12z], u)
"#,
        "(337965, 265, 11)\n",
    );
}

#[test]
fn monadic_stages_start_with_the_context_and_retain_short_circuiting() {
    run(
        r#"
inc(x:z):?z := ?1 (+ x 1z)
start : ?z := ?0
not_called(x:z):?z := ?1 (?! start)
none := |>> =>
    start
    not_called
some := |>> =>
    ?1 4z
    inc
    inc
twice : ?z -> ?z => |>> =>
    inc
    inc
!^ =>
    ! print (none, some, twice (?1 8z))
"#,
        "(?0, ?1 6, ?1 10)\n",
    );
}

#[test]
fn composing_actions_does_not_execute_them_and_explicit_execution_runs_in_order() {
    run(
        r#"
source : !z := ! =>
    logged := ! print "source"
    1z
inc(x:z):!z := ! =>
    logged := ! print x
    + x 1z
computed := |>> =>
    source
    inc
    inc
!^ =>
    ! print "constructed"
    ! print (! computed)
"#,
        "constructed\nsource\n1\n2\n3\n",
    );
}

#[test]
fn pipeline_delimiters_preserve_ordinary_sources_and_tacit_stages() {
    for body in [
        "|> =>\n    +\n        2z 3z\n    *\n        .\n        .",
        "|>(\n    + 2z 3z;\n    * . .\n)",
    ] {
        run(
            &format!("value := {body}\n!^ =>\n    ! print value\n"),
            "25\n",
        );
    }
}

#[test]
fn incompatible_contexts_and_nonunary_stages_are_rejected() {
    for (source, diagnostic) in [
        ("wrong := |>> =>\n    ?1 1z\n    + _ 1z\n", "cannot unify"),
        ("wrong := |> =>\n    1z\n    + _ _\n", "outside arity 1"),
    ] {
        let result = flux_lang::check_source(source);
        let Err(err) = result else {
            panic!("invalid pipeline should not check");
        };
        assert!(err.to_string().contains(diagnostic), "{err}");
    }
}

#[test]
fn a_pipeline_inside_a_grouped_capture_still_starts_with_an_ordinary_source() {
    run(
        r#"
increment => + . (@= (|> =>
    +
        2z 3z
    .
))
!^ =>
    ! print increment 10z
"#,
        "15\n",
    );
}

#[test]
fn compact_pipelines_reuse_layout_semantics_and_bindings() {
    run(
        r#"
sum_squares => |>(@: (* . .); ?: (> . 5z); +/)
squares := |>([1z 3z 4z]; @: (* . .); ?: (> . 5z); +/)
explicit := |([1z 3z 4z]; @: (* . .) $; ?: (> . 5z) $; +/ $)
constant := |(1z; 9z)
magnitude := |(- 1z 5z)
nested_magnitude := |(|>(- 1z 5z; .))
nested := |(2z; |>(+ $ 3z; * . .); - $ 1z)
captured => + . (@= |>(2z; + . 3z))
!^ =>
    ! print (sum_squares [1z 3z 4z], squares, explicit, constant, magnitude, nested_magnitude, nested, captured 10z)
"#,
        "(25, 25, 25, 9, 4, 4, 24, 15)\n",
    );
}

#[test]
fn compact_monadic_stages_preserve_short_circuit_and_suspension() {
    run(
        r#"
absent(x: z): ?z := ?0
bad(x: z): ?z := ?1 (// 1z x)
stopped := |>>(?1 0z; absent; bad)
optional_inc(x: z): ?z := ?1 (+ x 1z)
optional_twice => |>>(optional_inc; optional_inc)
source : !z := ! =>
    logged := ! print "source"
    1z
increment(x: z): !z := ! =>
    logged := ! print x
    + x 1z
twice => |>>(increment; increment)
plan := |>>(source; increment; increment)
!^ =>
    ! print (stopped, optional_twice (?1 5z))
    ! print "constructed"
    ! print (! plan)
    ! print (! (twice source))
"#,
        "(?0, ?1 7)\nconstructed\nsource\n1\n2\n3\nsource\n1\n2\n3\n",
    );
}

#[test]
fn compact_pipeline_boundaries_are_lexical() {
    for source in [
        "bad := |>(1z;)\n",
        "bad := |>>(; some)\n",
        "bad := |>(1z; .; )\n",
        "bad := |> (1z; .)\n",
        "bad => |>()\n",
        "bad/2 => |>(.)\n",
        "bad := |>(1z; + _ _)\n",
        "bad := |($; $)\n",
    ] {
        assert!(
            flux_lang::check_source(source).is_err(),
            "invalid compact pipeline checked: {source}"
        );
    }
}

#[test]
fn compact_pipelines_format_without_changing_attachment() {
    let source = r#"inc => |>(+ . 1z)
p := |( 1z; + $ 2z )
q := |>( p; inc )
!^ =>
    ! print q
"#;
    let formatted = flux_lang::format_source(source).unwrap();
    assert!(formatted.contains("|(") && formatted.contains("|>("));
    assert_eq!(flux_lang::format_source(&formatted).unwrap(), formatted);
    run(&formatted, "4\n");
}

#[test]
fn compact_pipeline_keeps_the_stage_barrier_before_later_captures() {
    let compact = r#"none : ?z := ?0
bad := |>(0z; // 1z .; + . (@= ?! none))
!^ =>
    ! print bad
"#;
    let offside = r#"none : ?z := ?0
bad := |> =>
    0z
    // 1z .
    + . (@= ?! none)
!^ =>
    ! print bad
"#;
    for source in [compact, offside] {
        let error = flux_lang::run_source(source).expect_err("first stage must fail");
        assert!(error.to_string().contains("division by zero"), "{error}");
    }
}
