use super::script::Script;

fn fixture(source: &str) -> Script {
    let fixture = Script::canonical("custodia-pair", "main.flx", source);
    fixture.write(
        "bracket.flx",
        include_str!("../../examples/modules/effects/bracket.flx"),
    );
    fixture.write(
        "finalization.flx",
        include_str!("../../examples/modules/effects/finalization.flx"),
    );
    fixture
}

#[test]
fn dependent_acquisition_and_cleanup_order_is_observable() {
    let example = include_str!("../../examples/modules/effects/bracket-pair-demo.flx");
    let (defs, _) = example.split_once("\n!^ =>").unwrap();
    let source = format!(
        "{defs}\n!^ =>\n    ! print \"constructed\"\n    ! print (! (plan 1n))\n    ! print (! (plan 2n))\n    ! print (! (plan 3n))\n    ! print (! (plan 4n))\n    ! print (! (plan 5n))\n    ! print (! (plan 6n))\n    ! print (! pending)\n    ! print (! pending)\n"
    );
    let fixture = fixture(&source);
    fixture.check_hir();
    let use_and_close = "(use, 4, 7)\n(close inner, 4, 7)\n(close outer, 4)\n";
    let both = format!("open outer\n(open inner, 4)\n{use_and_close}");
    let expected = format!(
        "constructed\nopen outer\nerr acquisition_failed outer unavailable\n\
         open outer\n(open inner, 4)\n(close outer, 4)\nerr after_acquisition primary_failed acquisition_failed inner unavailable\n\
         {both}err after_acquisition primary_failed after_acquisition primary_failed use rejected\n\
         {both}err after_acquisition primary_failed after_acquisition cleanup_failed inner close failed\n\
         {both}err after_acquisition cleanup_failed outer close failed\n\
         {both}err after_acquisition both_failed after_acquisition both_failed use rejected err inner close failed err outer close failed\n\
         {both}ok 11\n{both}ok 11\n"
    );
    for generic in [false, true] {
        let mut command = fixture.command(Some("run-hir"));
        crate::support::configure_execution(&mut command, generic, &[]);
        let output = command.output().unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
        assert_eq!(output.stdout, expected.as_bytes());
    }
}

#[test]
fn explicitly_selected_retry_reacquires_only_after_outer_release() {
    let example = include_str!("../../examples/modules/effects/bracket-pair-demo.flx");
    let (defs, _) = example.split_once("\n!^ =>").unwrap();
    let source = format!(
        r#"
<< "./retry.flx" : rt
<< "./finalization.flx" : fin
{defs}
again(error: scope.bracket_error[s, scope.bracket_error[s, s, s], s]): b := ?= error =>
    scope.after_acquisition (fin.primary_failed (scope.acquisition_failed detail)) : = detail "inner unavailable"
    _ : 0b
attempt(index: n): !(z ^ scope.bracket_error[s, scope.bracket_error[s, s, s], s]) :=
    plan (? (= index 1n) 2n 0n)
retried := rt.retry 1n &again &attempt
!^ =>
    ! print (! retried)
"#
    );
    let fixture = fixture(&source);
    fixture.write(
        "retry.flx",
        include_str!("../../examples/modules/effects/retry.flx"),
    );
    for generic in [false, true] {
        let mut command = fixture.command(Some("run-hir"));
        crate::support::configure_execution(&mut command, generic, &[]);
        let output = command.output().unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
        assert_eq!(output.stdout, b"open outer\n(open inner, 4)\n(close outer, 4)\nopen outer\n(open inner, 4)\n(use, 4, 7)\n(close inner, 4, 7)\n(close outer, 4)\nok 11\n");
    }
}
