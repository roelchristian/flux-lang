use super::fixture::accepts_canonical_script as run;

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
fn a_multiline_source_is_ordinary_but_stage_operands_use_tacit_layout() {
    run(
        r#"
value := |> =>
    +
        2z 3z
    *
        .
        .
!^ =>
    ! print value
"#,
        "25\n",
    );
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

#[test]
fn a_multiline_compact_body_still_separates_stages_with_semicolons() {
    run(
        r#"
value := |>(
    + 2z 3z;
    * . .
)
!^ =>
    ! print value
"#,
        "25\n",
    );
}
