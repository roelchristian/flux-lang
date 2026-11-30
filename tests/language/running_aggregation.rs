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
fn scan_finishes_the_seed_and_windows_restart_the_fold() {
    with_aggregation(
        r#"
<< "aggregation.flx" : a

append(acc: s, item: s): s := + acc item
bracket(total: s): s := $"[{total}]"

text : a.aggregation[s, s, s] := a.aggregation =>
    initial := ""
    step := &append
    finish := &bracket

!^ =>
    ! print a.scan text ["a" "b" "c"]
    ! print a.scan text []
    ! print a.window 2n text ["a" "b" "c"]
    ! print a.window 3n text ["a" "b"]
    ! print a.window 1n text ["a" "b"]
"#,
    )
    .accepts(
        "",
        "[[] [a] [ab] [abc]]\n[[]]\n[[ab] [bc]]\n[]\n[[a] [b]]\n",
    );
}

#[test]
fn scan_stages_all_steps_but_windows_finish_before_the_next_window() {
    for (expression, first, absent) in [
        (
            "a.scan w [1z 2z 0z]",
            "division by zero",
            "cannot unwrap ?0",
        ),
        (
            "a.window 2n w [1z 2z 0z]",
            "cannot unwrap ?0",
            "division by zero",
        ),
        (
            "a.window 0n w [0z]",
            "width must be positive",
            "division by zero",
        ),
    ] {
        let source = format!(
            r#"
<< "aggregation.flx" : a

step(acc: z, item: z): z := :z (/ acc item)
finish(state: z): z := ?! ?0

w : a.aggregation[z, z, z] := a.aggregation =>
    initial := 8z
    step := &step
    finish := &finish

!^ =>
    ! print {expression}
"#
        );
        let fixture = with_aggregation(&source);
        for mode in ["", "run-hir"] {
            let result = fixture.cli(mode, "");
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(!result.status.success() && result.stdout.is_empty());
            assert!(stderr.contains(first), "{expression} [{mode}]: {stderr}");
            assert!(!stderr.contains(absent), "{expression} [{mode}]: {stderr}");
        }
    }
}

#[test]
fn a_wide_window_does_not_invoke_steps_or_finish() {
    with_aggregation(
        r#"
<< "aggregation.flx" : a

step(acc: z, item: z): z := :z (/ acc item)
finish(state: z): z := ?! ?0

w : a.aggregation[z, z, z] := a.aggregation =>
    initial := 8z
    step := &step
    finish := &finish

!^ =>
    ! print a.window 2n w [0z]
"#,
    )
    .accepts("", "[]\n");
}
