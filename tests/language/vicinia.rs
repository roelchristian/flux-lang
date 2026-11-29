use super::fixture::Fixture;
use crate::support::{configure_execution, script_command, script_output};
use flux_lang::{
    hir::{self, CoreOp, ExprId, ExprKind, Target},
    parser::{self, Expr, Stmt, SyntaxPolicy},
    semantic,
    types::{Prim, Type},
};
use std::{fmt::Write, process::Output};

const CANONICAL: &str = "--canonical-syntax";

fn all_modes(fixture: &Fixture, limits: &[(&str, &str)], mut case: impl FnMut(Output)) {
    for mode in [vec![CANONICAL], vec![CANONICAL, "run-hir"]] {
        for generic in [false, true] {
            let mut cmd = script_command(fixture.path(), mode.iter().copied(), "main.flx");
            configure_execution(&mut cmd, generic, limits);
            case(cmd.output().unwrap());
        }
    }
}

fn accepts(source: &str, stdout: &str) {
    let fixture = Fixture::new(source);
    let checked = script_output(fixture.path(), [CANONICAL, "check"], "main.flx");
    assert!(
        checked.status.success() && checked.stderr.is_empty(),
        "{checked:?}"
    );
    all_modes(&fixture, &[], |out| {
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, stdout.as_bytes());
    });
}

fn faults(source: &str, limits: &[(&str, &str)], diagnostic: &str) {
    let fixture = Fixture::new(source);
    let checked = script_output(fixture.path(), [CANONICAL, "check"], "main.flx");
    assert!(
        checked.status.success() && checked.stderr.is_empty(),
        "{checked:?}"
    );
    all_modes(&fixture, limits, |out| {
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{stderr}");
        assert_eq!(out.stdout, b"before\n", "{stderr}");
        assert!(
            stderr.contains("R0001") && stderr.contains(diagnostic),
            "expected {diagnostic:?}: {stderr}"
        );
    });
}

#[test]
fn sequence_windows_are_full_and_referenceable_and_the_modifier_is_reusable() {
    accepts(
        r#"total(window:[z]):z := +/ window
input : [z] := [1z 2z 4z 8z 16z]
empty : [z] := []
mapper : n -> ([z] -> z) -> [z] -> [z] := &@[]
roll : [z] -> [z] := @>[] 3n &total

!^ =>
    ! print (@[] 2n &total input, @@ mapper (2n, &total, input))
    ! print (@ roll input, @ roll [5z 6z 7z 8z], @ roll empty)
    ! print (@[] 1n . input, @[] 5n . input)
"#,
        "([3 6 12 24], [3 6 12 24])\n([7 14 28], [18 21], [])\n([[1] [2] [4] [8] [16]], [[1 2 4 8 16]])\n",
    );
}

#[test]
fn window_callbacks_have_their_own_tacit_input_scope() {
    accepts(
        r#"two => @[] 2n (+/ _)
moving => @[] _ (+/ _) _
later : [z] -> [z] => @>[] 3n (+/ _)
skip => @[] 2n (+/ _) $2
anonymous := &(@[] 1n (+/ _))

!^ =>
    ! print (two [1z 2z 4z], moving 3n [1z 2z 4z 8z], later [2z 4z 8z])
    ! print (skip "unused" [3z 6z 9z], @ anonymous [7z 8z])
"#,
        "([3 6], [7 14], [14])\n([9 15], [7 8])\n",
    );
}

#[test]
fn missing_windows_skip_the_callback_and_a_zero_width_fails_before_it() {
    accepts(
        r#"explode(window:[z]):z := // 1z 0z
empty : [z] := []

!^ =>
    ! print (
        @[] 3n &explode [1z 2z],
        @[] 2n &explode empty,
        @[] 1000000000000000000000000000000000000000000000n &explode [1z]
    )
"#,
        "([], [], [])\n",
    );
    faults(
        r#"explode(window:[z]):z := // 1z 0z
empty : [z] := []
!^ =>
    ! print "before"
    ! print @[] 0n &explode empty
"#,
        &[],
        "width must be positive",
    );
}

#[test]
fn window_callback_failures_follow_source_order() {
    faults(
        r#"competing(window:[z]):z :=
    ? (= (?! .: 1n window) 1z) (// 1z 0z) (?! ?0)
!^ =>
    ! print "before"
    ! print @[] 2n &competing [1z 2z 3z]
"#,
        &[],
        "division by zero",
    );
}

#[test]
fn work_and_element_budgets_cannot_be_bypassed_by_window_mapping() {
    let source = r#"first(window:[z]):z := (?! .: 1n window)
input := .. 1z 64z
!^ =>
    ! print "before"
    ! print # (@[] 8n &first input)
"#;
    accepts(source, "before\n57\n");
    faults(source, &[("FLUX_MAX_ELEMENTS", "128")], "collection limit");
    faults(source, &[("FLUX_MAX_WORK", "160")], "limit exhausted");
}

#[test]
fn a_consumed_source_temporary_has_the_same_budget_as_separate_window_stages() {
    for call in [
        "@: &callback (arr.windows 5n (.. 1z 64z))",
        "@[] 5n &callback (.. 1z 64z)",
    ] {
        let fixture = Fixture::new(&format!(
            r#"<< "arr"
callback(xs:[z]):z := +/ xs
mapped := {call}
!^ =>
    ! print (# mapped, ?! .: 1n mapped, ?! .: 60n mapped)
"#,
        ));
        // The temporary input fits alongside the windows, but retaining it
        // while building callback results increases the peak unnecessarily.
        all_modes(
            &fixture,
            &[("FLUX_MAX_MEMORY", "22000"), ("FLUX_MAX_FRAMES", "8")],
            |out| {
                assert!(
                    out.status.success() && out.stderr.is_empty(),
                    "{call}: {out:?}"
                );
                assert_eq!(out.stdout, b"(60, 15, 310)\n");
            },
        );
    }
}

#[test]
fn producing_suspended_action_windows_does_not_run_them() {
    accepts(
        r#"report(window:[z]):!(()^ioerr) := print +/ window
saved := @>[] 2n &report
pending := @ saved [1z 2z 4z 8z]
!^ =>
    ! print "constructed"
    ! print # pending
    ! (?! .: 2n pending)
    ! print "finished"
"#,
        "constructed\n3\n6\nfinished\n",
    );
}

#[test]
fn dense_window_map_uses_view_coordinates_and_preserves_nested_results() {
    accepts(
        r#"<< "arr" : a
total(cell:array[z]):z := +/ (,. cell)
grid := #* [2n 3n] [1z 2z 3z 4z 5z 6z]
transposed := |: grid
mapped := a.@[] [1n] [2n] &total transposed
mapping : [n] -> [n] -> (array[z] -> z) -> array[z] -> array[z] := &a.@[]
first_axes := @ mapping [1n]
ref_mapped := @@ first_axes ([2n], &total, transposed)
nested := a.@[] [2n 1n] [2n 2n] . grid
leaf := ?! .: [1n 2n] nested
wide := a.@[] [2n] [4n] &total grid

!^ =>
    ! print (#. mapped, ,. mapped, == mapped ref_mapped)
    ! print (#. nested, #. leaf, ,. leaf)
    ! print (#. wide, # wide)
"#,
        "([2 2], [3 9 5 11], 1b)\n([1 2], [2 2], [2 5 3 6])\n([2 0], 0)\n",
    );
}

#[test]
fn dense_window_preflight_and_callback_order_match_the_existing_stages() {
    let header = r#"<< "arr" : a
grid := #* [2n 3n] [1z 2z 3z 4z 5z 6z]
competing(cell:array[z]):z :=
    ? (= (?! .: [1n] cell) 1z) (// 1z 0z) (?! ?0)
!^ =>
    ! print "before"
"#;
    for (call, diagnostic) in [
        ("a.@[] [2n] [2n] &competing grid", "division by zero"),
        ("a.@[] [2n] [0n] &competing grid", "positive"),
        ("a.@[] [2n 2n] [2n 2n] &competing grid", "distinct"),
        ("a.@[] [1n 2n] [2n] &competing grid", "one width"),
    ] {
        faults(&format!("{header}    ! print {call}\n"), &[], diagnostic);
    }
}

#[test]
fn typed_admission_rejects_non_natural_widths_and_incompatible_callbacks() {
    let header = r#"<< "arr" : a
number(x:z):z := x
on_sequence(x:[z]):z := +/ x
on_cell(x:array[z]):z := +/ (,. x)
xs : [z] := [1z 2z 3z]
grid := #* [3n] xs
"#;
    for expr in [
        "@[] 2z &on_sequence xs",
        "@[] 2n &number xs",
        "@[] 2n &on_sequence grid",
        "@>[] 2n &number",
        "a.@[] [1z] [2n] &on_cell grid",
        "a.@[] [1n] [2n] &on_sequence grid",
    ] {
        let fixture = Fixture::new(&format!("{header}wrong := {expr}\n"));
        let out = script_output(fixture.path(), [CANONICAL, "check"], "main.flx");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && out.stdout.is_empty() && stderr.contains("E0200"),
            "{expr}: {stderr}"
        );
    }
}

#[test]
fn hir_checks_window_callback_container_kinds_even_after_mutation() {
    let source = r#"<< "arr" : a
on_sequence(x:[z]):z := +/ x
on_cell(x:array[z]):z := +/ (,. x)
xs : [z] := [1z 2z 3z]
grid := #* [3n] xs
mapped := @[] 2n &on_sequence xs
mapped_dense := a.@[] [1n] [2n] &on_cell grid
"#;
    let parsed = parser::parse_with_syntax(source, SyntaxPolicy::Canonical).unwrap();
    let prepared = semantic::prepare(&parsed, semantic::Mode::Script, semantic::Policy::TypedOnly)
        .expect("checked window maps");
    let program = prepared.hir().unwrap();
    hir::validate(program).unwrap();
    for (op, callback_at, wrong_input) in [
        (
            CoreOp::SequenceWindowMap,
            1,
            Type::dense_array(Type::Prim(Prim::Z)),
        ),
        (
            CoreOp::ArrayWindowMap,
            2,
            Type::Seq(Box::new(Type::Prim(Prim::Z))),
        ),
    ] {
        let at = program
            .arena
            .iter()
            .position(|node| matches!(node.kind, ExprKind::Call(Target::Builtin(found), _) if found == op))
            .expect("typed window operation");
        let wrong_callback = program
            .arena
            .iter()
            .position(|node| {
                matches!(node.kind, ExprKind::Reference(Target::Symbol(_)))
                    && matches!(&node.ty, Type::Fun(input, _) if input.as_ref() == &wrong_input)
            })
            .expect("other typed callback");
        let mut forged = program.clone();
        let ExprKind::Call(_, args) = &mut forged.arena[at].kind else {
            unreachable!()
        };
        args[callback_at] = ExprId(wrong_callback);
        assert!(
            hir::validate(&forged).is_err(),
            "forged callback for {op:?}"
        );
    }
}

#[test]
fn only_the_complete_contiguous_operator_changes_how_at_before_brackets_parses() {
    for (input, policy, expected_items) in [
        ("@[1z] 2z", SyntaxPolicy::Canonical, 1),
        ("@ [ ] 2z", SyntaxPolicy::Canonical, 0),
        ("@[] 2z", SyntaxPolicy::Historical, 0),
    ] {
        let source = format!("x := {input}\n");
        let program = parser::parse_with_syntax(&source, policy).unwrap();
        let Stmt::Def {
            body: Expr::Call(head, args),
            ..
        } = &program.defs[0]
        else {
            panic!("ordinary application before a sequence literal: {input}")
        };
        assert_eq!(head, "@");
        assert_eq!(args.len(), 2);
        assert!(matches!(&args[0], Expr::Array(items) if items.len() == expected_items));
    }
    let canonical =
        parser::parse_with_syntax("x := @[] 2n . [1z 2z]\n", SyntaxPolicy::Canonical).unwrap();
    assert!(matches!(
        &canonical.defs[0],
        Stmt::Def { body: Expr::Call(head, args), .. } if head == "@[]" && args.len() == 3
    ));
}

#[test]
fn small_windows_match_an_independent_overlap_and_order_oracle() {
    let mut source = String::from("empty : [z] := []\n!^ =>\n");
    let mut expected = String::new();
    for input in [&[-3, 7, -5, 1, 6][..], &[-2, 9, -8][..], &[4][..], &[][..]] {
        let input_flux = if input.is_empty() {
            String::from("empty")
        } else {
            let literals = input
                .iter()
                .map(|n| format!("{n}z"))
                .collect::<Vec<_>>()
                .join(" ");
            format!("[{literals}]")
        };
        for width in 1..=input.len() + 2 {
            writeln!(
                source,
                "    ! print @[] {width}n (\\window -> +/ window) {input_flux}"
            )
            .unwrap();
            let sums = input
                .windows(width)
                .map(|window| window.iter().sum::<i32>().to_string())
                .collect::<Vec<_>>()
                .join(" ");
            writeln!(expected, "[{sums}]").unwrap();
        }
    }
    accepts(&source, &expected);
}
