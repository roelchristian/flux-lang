use crate::support::{canonical_flux, TempDir};

fn run(source: &str, expected: &str) {
    let fixture = TempDir::with_script("flux-brevitas-pipe", "pipeline.flx", source);
    for mode in [&["check"][..], &["run-hir"][..], &[][..]] {
        let out = canonical_flux()
            .current_dir(fixture.path())
            .args(mode)
            .arg("pipeline.flx")
            .output()
            .expect("invoke Flux CLI");
        assert!(
            out.status.success(),
            "{mode:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            if mode == ["check"] { "" } else { expected }
        );
    }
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
