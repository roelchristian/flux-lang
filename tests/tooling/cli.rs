use super::repl::repl_output;
use crate::support::{flux, piped_output, TempDir};
use std::{fs, process::Output};

fn script(source: &str) -> TempDir {
    TempDir::with_script("cli", "test.flx", source)
}

fn invoke(file: &TempDir, args: &[&str]) -> Output {
    flux()
        .args(args)
        .arg(file.join("test.flx"))
        .output()
        .unwrap()
}

fn text(stdout: &[u8]) -> &str {
    std::str::from_utf8(stdout).unwrap()
}

#[test]
fn anonymous_entry_runs_once_instead_of_main() {
    let file = script(
        r#"
<< "io" : io
main:!() := (! =>
    (^= ! io.print "do not run" =>
        _ : ()
    )
)
! =>
    (^= ! io.print "run once" =>
        _ : ()
    )
"#,
    );
    let checked = invoke(&file, &["check"]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));
    assert!(checked.stdout.is_empty(), "check unexpectedly ran effects");
    let run = invoke(&file, &[]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    assert_eq!(text(&run.stdout), "run once\n");
}

#[test]
fn natural_entry_results_and_delimiter_errors_are_distinct() {
    assert_eq!(invoke(&script("! =>\n    17"), &[]).status.code(), Some(17));
    let out_of_range = invoke(&script("! =>\n    256"), &[]);
    assert_eq!(out_of_range.status.code(), Some(1));
    assert!(!out_of_range.stderr.is_empty());
    for source in ["!{ }; x := 1;", "!{ }; !{ };", "!{ }"] {
        let output = invoke(&script(source), &["check"]);
        assert!(!output.status.success(), "unexpectedly accepted {source}");
    }
}

#[test]
fn tuple_spread_runs_and_single_application_can_take_a_tuple() {
    let file = script(
        r#"
<< "io" : io
add(x,y:q):q := + x y
one(x:(q,q)):q := + .1 x .2 x
! =>
    args := (2q,3q)
    (^= ! io.print @@ &add args =>
        _ : ()
    )
    (^= ! io.print @ &one (7q,8q) =>
        _ : ()
    )
"#,
    );
    let output = invoke(&file, &[]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "5\n15\n");
}

#[test]
fn non_ascii_error_reports_byte_position_via_cli() {
    let output = invoke(&script("x := 1;\nnameé := 2;\n"), &["check"]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains(":2:5:"),
        "{}",
        text(&output.stderr)
    );
    assert!(text(&output.stderr).contains("ASCII"));
}

#[test]
fn composed_action_unwrap_does_not_accept_the_retired_io_operands() {
    let output = invoke(
        &script(
            r#"! =>
    !> "do not run""#,
        ),
        &["check"],
    );
    assert!(!output.status.success());
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("expects a composed Optional or Result action"),
        "{stderr}"
    );
}

#[test]
fn repl_does_not_automatically_execute_suspended_action() {
    let output = repl_output("a := (!^ =>\n    ! print \"marker-effect\"\n)\na\n! a\n:q\n");
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout).matches("marker-effect").count(),
        1,
        "{}",
        text(&output.stdout)
    );
}

#[test]
fn floor_quotient_is_not_a_comment_and_calls_stay_prefix() {
    let file = script(
        r#"
<< "io" : io
-- floor quotient with a separate adjacent-sign literal
! =>
    (^= ! io.print // -7 2 =>
        _ : ()
    )
"#,
    );
    let output = invoke(&file, &[]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "-4\n");
    let infix = invoke(&script("! =>\n    2 + 3"), &["check"]);
    assert!(!infix.status.success());
}

#[test]
fn fmt_normalizes_whitespace_without_editing_input() {
    let file = script("-- comment  \n! =>\n    7 \n");
    let output = invoke(&file, &["fmt"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "-- comment\n! =>\n    7\n");
    assert_eq!(
        fs::read_to_string(file.join("test.flx")).unwrap(),
        "-- comment  \n! =>\n    7 \n"
    );
}

#[test]
fn numerical_plan_identifies_staged_inputs_without_running_the_boundary() {
    let script = script(
        r#"leaf := !^ =>
    ! print "once"
    form [2n] [1r 2r]
!^ =>
    ! print (-: | -: (^? ! leaf))
"#,
    );
    let checked = invoke(&script, &["plan"]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));
    let shown = text(&checked.stdout);
    assert!(shown.contains("candidate: staged single-input region"));
    assert!(!shown.contains("once"));
}

#[test]
fn numerical_plan_inspection_is_static_and_metrics_execute_effects_once() {
    let script = script(
        r#"
a := form [2n] [1r 2r]
b := form [2n] [3r 4r]
!^ =>
    ! print "once"
    ! print ,. <= (-: a) b
"#,
    );
    let checked = invoke(&script, &["plan"]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));
    let shown = text(&checked.stdout);
    assert!(shown.contains("checked HIR; not executed"));
    assert!(shown.contains("candidate: packed numerical DAG"));
    assert!(shown.contains("view or construction boundary"));
    assert!(!shown.contains("once"));

    let ordinary = flux()
        .env_remove("FLUX_MACHINA_METRICS")
        .arg("phases")
        .arg(script.join("test.flx"))
        .output()
        .unwrap();
    assert!(ordinary.status.success(), "{}", text(&ordinary.stderr));
    assert!(!text(&ordinary.stderr).contains("plan_candidates"));
    for key in [
        "parse_ns",
        "resolve_ns",
        "infer_ns",
        "elaborate_ns",
        "eval_ns",
    ] {
        assert!(text(&ordinary.stderr).contains(key));
    }

    for optimized in ["0", "1"] {
        let measured = flux()
            .env("FLUX_MACHINA_METRICS", "1")
            .env("FLUX_OPTIMIZE", optimized)
            .arg("phases")
            .arg(script.join("test.flx"))
            .output()
            .unwrap();
        assert!(measured.status.success(), "{}", text(&measured.stderr));
        assert_eq!(measured.stdout, ordinary.stdout);
        assert_eq!(text(&measured.stdout), "once\n[1b 1b]\n");
        let counters = text(&measured.stderr);
        let metric = |key: &str| -> usize {
            counters
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once('\t')?;
                    (name == key).then(|| value.parse().unwrap())
                })
                .unwrap()
        };
        assert!(metric("work_units") > 0);
        assert!(metric("tracked_peak_bytes") > 0);
        assert_eq!(metric("plan_fused"), usize::from(optimized == "1"));
    }
}

#[test]
fn execution_metrics_are_opt_in_and_do_not_replay_or_change_checked_work() {
    use std::collections::BTreeMap;
    fn metrics(output: &[u8]) -> BTreeMap<&str, usize> {
        text(output)
            .lines()
            .filter_map(|line| {
                let (key, value) = line.split_once('\t')?;
                Some((key, value.parse().ok()?))
            })
            .collect()
    }

    let file = script(
        r#"
add(x:z, y:z):z := + x y
partial := @ add 3z
!^ =>
    ! print +/ (@: partial (.. 1z 4z))
"#,
    );
    let invoke = |observed: bool, budget: &str| {
        flux()
            .env("FLUX_EXECUTION_METRICS", if observed { "1" } else { "0" })
            .env("FLUX_MACHINA_METRICS", "1")
            .env("FLUX_MAX_WORK", budget)
            .arg("phases")
            .arg(file.join("test.flx"))
            .output()
            .unwrap()
    };
    let plain = invoke(false, "1000000");
    let observed = invoke(true, "1000000");
    assert!(plain.status.success(), "{}", text(&plain.stderr));
    assert_eq!(plain.status, observed.status);
    assert_eq!(observed.stdout, b"22\n");
    assert_eq!(plain.stdout, observed.stdout);
    let before = metrics(&plain.stderr);
    let after = metrics(&observed.stderr);
    assert!(!before.contains_key("hir_dispatches"));
    assert!(!before.contains_key("vm_inline_scalar_calls"));
    assert_eq!(after["vm_inline_scalar_calls"], 0);
    assert_eq!(before["work_units"], after["work_units"]);
    for key in [
        "hir_dispatches",
        "lexical_lookups",
        "lexical_slot_reads",
        "lexical_value_clones",
        "type_queries",
        "call_preparations",
        "direct_value_buffers",
        "user_closure_builds",
    ] {
        assert!(after[key] > 0, "{key}");
    }
    assert_eq!(after["partial_backings"], 1);
    let exhausted = invoke(false, "1");
    let exhausted_observed = invoke(true, "1");
    assert!(!exhausted.status.success());
    assert_eq!(exhausted.status, exhausted_observed.status);
    assert_eq!(exhausted.stderr, exhausted_observed.stderr);
}

#[test]
fn testimonium_uses_compact_scalar_witnesses_without_reinterpreting_rows() {
    let file = script(
        r#"
inc(x:z):z := + x 1z
identity(x) := x
forward(f:~a -> ~a, xs:[~a]):[~a] := @: f xs
name(x:.{ key:s, | ~row }):s := .key x
!^ =>
    ! print (inc 5z, forward &identity [2z 3z 4z], forward &identity [1r 2r], name .{ note := 1b, key := "row" })
"#,
    );
    for optimize in ["0", "1"] {
        let output = flux()
            .env("FLUX_OPTIMIZE", optimize)
            .env("FLUX_EXECUTION_METRICS", "1")
            .arg("phases")
            .arg(file.join("test.flx"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(text(&output.stdout), "(6, [2 3 4], [1 2], row)\n");
        let metric = |key: &str| -> usize {
            text(&output.stderr)
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once('\t')?;
                    (name == key).then(|| value.parse().unwrap())
                })
                .unwrap()
        };
        assert_eq!(metric("closed_instance_calls"), 1);
        assert_eq!(metric("compact_instance_frames"), 5);
        assert_eq!(metric("structural_instance_frames"), 3);
        assert_eq!(metric("instance_frames"), 8);
    }
}

#[test]
fn testimonium_dispatches_compact_builtin_constructor_heads() {
    let file = script(
        r#"
inject(x: ~a): ~m[~a] | applicative ~m := @1 x
maybe: ?z := inject 3z
items: [z] := inject 5z
deferred: !z := inject 7z
!^ =>
    ! print (maybe, items, ! deferred)
"#,
    );
    for optimize in ["0", "1"] {
        let output = flux()
            .env("FLUX_OPTIMIZE", optimize)
            .env("FLUX_EXECUTION_METRICS", "1")
            .arg("phases")
            .arg(file.join("test.flx"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(text(&output.stdout), "(?1 3, [5], 7)\n");
        let observed = text(&output.stderr);
        assert!(observed.lines().any(|s| s == "compact_instance_frames\t3"));
        assert!(observed
            .lines()
            .any(|s| s == "structural_instance_calls\t0"));
    }
}

#[test]
fn profile_reports_resources_without_replaying_io_or_masking_exit_status() {
    use std::collections::BTreeMap;

    let file = script(
        r#"<< "io"
<< "sys"
!^ =>
    line := ^? ! io.readln
    args := ! sys.args
    ! print (?? "missing" line, args)
    23n
"#,
    );
    let execute = |mode| {
        piped_output(
            flux()
                .args(mode)
                .arg(file.join("test.flx"))
                .args(["--", "one argument"]),
            b"once\n",
        )
    };
    let ordinary = execute(&[][..]);
    let profile = execute(&["profile"]);
    assert_eq!(ordinary.status.code(), Some(23));
    assert_eq!(profile.status, ordinary.status);
    assert_eq!(ordinary.stdout, b"(once, [one argument])\n");
    assert_eq!(profile.stdout, ordinary.stdout);
    assert!(ordinary.stderr.is_empty());
    let mut report = text(&profile.stderr).lines();
    assert_eq!(report.next(), Some("Resource profile"));
    let metrics = report
        .map(|line| {
            let (name, value) = line.split_once('\t').unwrap();
            (name, value.parse::<u64>().unwrap())
        })
        .collect::<BTreeMap<_, _>>();
    assert_eq!(metrics["input_bytes"], 5);
    assert_eq!(metrics["output_bytes"], profile.stdout.len() as u64);
    assert!(metrics["work_units"] > 0);
    assert!(metrics["peak_expression_depth"] > 0);
    assert!(metrics["peak_frames"] > metrics["retained_frames"]);
    assert!(metrics["tracked_peak_bytes"] >= metrics["tracked_live_bytes"]);
    assert!(metrics["tracked_cumulative_bytes"] >= metrics["tracked_peak_bytes"]);
    assert!(metrics["frame_arena_cumulative_bytes"] > 0);
    assert!(metrics["text_cumulative_bytes"] > 0);
    assert!(metrics["reservation_acquires"] > 0);
    assert_eq!(
        metrics["tracked_cumulative_bytes"],
        metrics["tracked_live_bytes"] + metrics["reservation_released_bytes"]
    );
    for name in [
        "value",
        "frame",
        "function",
        "callable_instance",
        "bound_args",
    ] {
        let bytes = metrics[format!("layout_{name}_bytes").as_str()];
        let align = metrics[format!("layout_{name}_align").as_str()];
        assert!(align.is_power_of_two() && bytes >= align && bytes % align == 0);
    }
    assert_eq!(
        metrics["tracked_cumulative_bytes"],
        metrics["frame_arena_cumulative_bytes"]
            + metrics["text_cumulative_bytes"]
            + metrics["wide_exact_cumulative_bytes"]
            + metrics["other_cumulative_bytes"]
    );
}

#[test]
fn profile_preserves_authored_failures_without_emitting_a_success_report() {
    for (source, before, diagnostic) in [
        (
            "!^ =>\n    ! print \"before\"\n    ! print (/ 1z 0z)\n",
            "before\n",
            ":3:13: R0001: division by zero",
        ),
        ("! =>\n    256", "", "entry exit status"),
        ("x := 1z\n", "", "start it with ! => or !^ =>"),
    ] {
        let file = script(source);
        let ordinary = invoke(&file, &[]);
        let profile = invoke(&file, &["profile"]);
        assert_eq!(ordinary.status.code(), Some(1));
        assert_eq!(profile.status, ordinary.status);
        assert_eq!(ordinary.stdout, before.as_bytes());
        assert_eq!(profile.stdout, ordinary.stdout);
        assert!(text(&ordinary.stderr).contains(diagnostic));
        assert_eq!(profile.stderr, ordinary.stderr);
    }
}

fn wide_export_fixture(declarations: &str, exports: &str) -> String {
    use std::fmt::Write;

    let mut source = declarations.to_owned();
    let mut names = exports.to_owned();
    for i in 0..16 {
        writeln!(source, "padding{i} : z := {i}z").unwrap();
        write!(names, ", padding{i}").unwrap();
    }
    writeln!(source, ">> ({names})").unwrap();
    source
}

#[test]
fn wide_export_interfaces_keep_authored_and_same_name_declaration_order() {
    use flux_lang::parser::{parse, MemberKind};

    let source = r#"first : z := 1z
shared ::
    | empty
    | present z
second : s := "two"
shared : z := 3z
third(x:z):z := x
point :: { x:z }
unexported : z := 5z
"#;
    let source = wide_export_fixture(source, "third, shared, second, point, first");
    let program = parse(&source).unwrap();
    let members = program.module_members();
    let order: Vec<_> = members
        .iter()
        .map(|member| (member.name.as_str(), member.kind.clone()))
        .collect();
    assert_eq!(
        order[..8],
        [
            ("third", MemberKind::Callable(1)),
            ("empty", MemberKind::Constructor(0)),
            ("present", MemberKind::Constructor(1)),
            ("shared", MemberKind::Sum),
            ("shared", MemberKind::Value),
            ("second", MemberKind::Value),
            ("point", MemberKind::Record),
            ("first", MemberKind::Value),
        ]
    );

    assert_eq!(order.len(), 24);
    for (i, (name, kind)) in order[8..].iter().enumerate() {
        assert_eq!(*name, format!("padding{i}"));
        assert_eq!(*kind, MemberKind::Value);
    }

    let importer = script("<< \"./shared.flx\" : m\n");
    importer.write("shared.flx", &source);
    let checked = invoke(&importer, &["check"]);
    assert!(
        !checked.status.success() && checked.stdout.is_empty(),
        "{checked:?}"
    );
    assert!(
        text(&checked.stderr)
            .contains("export shared has a different declaration kind or callable arity"),
        "{checked:?}"
    );
}

#[test]
fn wide_export_index_preserves_the_first_authored_diagnostic() {
    use flux_lang::parser::parse;

    let declarations = "a : z := 1z\nb : z := 2z\nc : z := 3z\nd : z := 4z\ne := 5z\n";
    for (exports, expected) in [
        ("a, missing, e, a, b", "unknown export `missing`"),
        (
            "a, e, missing, a, b",
            "export `e` requires a complete signature",
        ),
        ("a, b, a, missing, e", "duplicate export `a`"),
    ] {
        let source = wide_export_fixture(declarations, exports);
        let error = parse(&source).unwrap_err();
        assert!(error.to_string().contains(expected), "{error:?}");
    }
}

#[test]
fn applicatio_uses_inline_argument_bundles_and_elides_only_transient_scalar_prefixes() {
    let file = script(
        r#"
inc(x:z):z := + x 1z
add(a:z,b:z):z := + a b
saved := @ add 100z
!^ =>
    ! print (inc 4z, add 1z 2z, @ inc 5z, @@2 add 6z 7z, @ saved 1z)
    ! print (@: inc [2z 3z])
    ! print (@:2 add [1z 2z 3z] [4z 5z 6z])
"#,
    );
    for optimize in ["0", "1"] {
        let observed = flux()
            .env("FLUX_EXECUTION_METRICS", "1")
            .env("FLUX_MACHINA_METRICS", "1")
            .env("FLUX_OPTIMIZE", optimize)
            .arg("phases")
            .arg(file.join("test.flx"))
            .output()
            .unwrap();
        assert!(observed.status.success(), "{}", text(&observed.stderr));
        assert_eq!(observed.stdout, b"(5, 3, 6, 13, 101)\n[3 4]\n[5 7 9]\n");
        let metrics = text(&observed.stderr)
            .lines()
            .filter_map(|line| {
                let (name, value) = line.split_once('\t')?;
                Some((name, value.parse::<usize>().ok()?))
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(metrics["elided_scalar_prefixes"], 4);
        assert_eq!(metrics["partial_backings"], 1);
        assert_eq!(metrics["checked_unary_value_buffers"], 0);
        assert_eq!(metrics["inline_user_value_bundles"], 9);
        assert_eq!(metrics["inline_user_type_bundles"], 9);

        // Use the observed budget itself to check that the last unit still
        // matters; elided stages must not skip their application charges.
        for (budget, ok) in [
            (metrics["work_units"], true),
            (metrics["work_units"] - 1, false),
        ] {
            let run = flux()
                .env("FLUX_MAX_WORK", budget.to_string())
                .env("FLUX_OPTIMIZE", optimize)
                .arg("phases")
                .arg(file.join("test.flx"))
                .output()
                .unwrap();
            assert_eq!(run.status.success(), ok, "{}", text(&run.stderr));
            if ok {
                assert_eq!(run.stdout, observed.stdout);
            } else {
                assert!(text(&run.stderr).contains("limit exhausted"));
            }
        }
    }
}

#[test]
fn applicatio_keeps_strict_arguments_and_executable_curried_stages_in_order() {
    let file = script(
        r#"<< io
pair(a:s,b:s):(s,s) := (a,b)
curried(a:z):z -> z := ? =>
    = a 0z : ?! (?0)
    _ : \b -> + a b
!^ =>
    ! print (pair (?? "missing" (^? ! io.readln)) (?? "missing" (^? ! io.readln)))
    ! print (@@2 curried 1z 2z)
    ! print (@@2 curried 0z 2z)
"#,
    );
    for optimize in ["0", "1"] {
        let run = piped_output(
            flux()
                .env("FLUX_OPTIMIZE", optimize)
                .arg(file.join("test.flx")),
            b"first\nsecond\n",
        );
        assert!(!run.status.success());
        assert_eq!(run.stdout, b"(first, second)\n3\n");
        assert!(text(&run.stderr).contains(":4:14: R0001: cannot unwrap ?0"));
    }
}

#[test]
fn applicatio_keeps_shape_argument_and_return_guards_on_inline_calls() {
    let file = script(
        r#"<< arr
erase(a:[|z]):[|z] := a
known(x:z):[|z | 2] := [|x (-: x)]
first(a:[|z | 2]):z := arr.get [1n] a
!^ =>
    ! print (@ known 5z)
    ! print "before"
    ! print (@ first (erase [|1z]))
"#,
    );
    for optimize in ["0", "1"] {
        let run = |vm| {
            flux()
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_REGISTRUM", vm)
                .arg(file.join("test.flx"))
                .output()
                .unwrap()
        };
        let reference = run("0");
        let opted_in = run("1");
        assert_eq!(reference.status, opted_in.status);
        assert_eq!(reference.stdout, opted_in.stdout);
        assert_eq!(reference.stderr, opted_in.stderr);
        assert!(!opted_in.status.success());
        assert_eq!(opted_in.stdout, b"array [2] [5 -5]\nbefore\n");
        assert!(text(&opted_in.stderr).contains(
            ":8:13: R0001: array argument 1 axis 1 dimension mismatch: expected 2, got 1"
        ));
    }
}

#[test]
fn executable_ir_plan_is_opt_in_and_does_not_evaluate_initializers() {
    let file = script("f(x: q): q := * x 2q\nboom := f (/ 1q 0q)\n");
    let run = |inspect| {
        flux()
            .env("FLUX_EXECUTABLE_IR", inspect)
            .arg("plan")
            .arg(file.join("test.flx"))
            .output()
            .unwrap()
    };
    let off = run("0");
    let on = run("1");
    assert!(off.status.success(), "{}", text(&off.stderr));
    assert!(on.status.success(), "{}", text(&on.stderr));
    assert!(!text(&off.stdout).contains("executable_ir"));
    assert!(!text(&off.stdout).contains("startup_schedule"));
    assert!(text(&on.stdout).starts_with(text(&off.stdout)));
    assert!(text(&on.stdout).contains("executable_ir\tvalidated\n"));
    assert!(text(&on.stdout).contains("functions\t2\n"));
    assert!(text(&on.stdout).contains("startup_schedule\tvalidated\nstartup_early_callables\t0\nstartup_group_callables\t1\nstartup_initializers\t1\nstartup_entry\tunit\n"));

    // A closed root can now use its verified scalar declaration cohort.
    // Inspecting it remains non-executing and does not select a backend.
    let entry = script("twice(x: n): n := + x x\n! =>\n    twice 7n\n");
    let inspect_entry = flux()
        .env("FLUX_EXECUTABLE_IR", "1")
        .arg("plan")
        .arg(entry.join("test.flx"))
        .output()
        .unwrap();
    assert!(
        inspect_entry.status.success(),
        "{}",
        text(&inspect_entry.stderr)
    );
    assert!(text(&inspect_entry.stdout).contains("entry\tclosed_action\n"));
    let reference = invoke(&entry, &[]);
    let opted_in = flux()
        .env("FLUX_REGISTRUM", "1")
        .arg(entry.join("test.flx"))
        .output()
        .unwrap();
    assert_eq!(reference.status.code(), Some(14));
    assert_eq!(opted_in.status, reference.status);
    assert_eq!(opted_in.stdout, reference.stdout);
    assert_eq!(opted_in.stderr, reference.stderr);

    let unsupported = script("xs := [1z 2z]\n!^ =>\n    ! print \"entry-was-forced\"\n");
    let inspected = flux()
        .env("FLUX_EXECUTABLE_IR", "1")
        .arg("plan")
        .arg(unsupported.join("test.flx"))
        .output()
        .unwrap();
    assert!(inspected.status.success(), "{}", text(&inspected.stderr));
    let report = text(&inspected.stdout);
    assert!(report.contains("executable_ir\tdeclined\n"));
    assert!(report.contains("startup_schedule\tvalidated\nstartup_early_callables\t0\nstartup_group_callables\t0\nstartup_initializers\t1\nstartup_entry\tevaluate_then_execute\n"));
    assert!(!report.lines().any(|line| line == "entry-was-forced"));
    let executed = invoke(&unsupported, &[]);
    assert!(executed.status.success());
    assert_eq!(text(&executed.stdout), "entry-was-forced\n");
}

#[test]
fn applicatio_keeps_recursive_native_callback_headroom() {
    for (call, count, at) in [("@:2 walk", 9, ":3:23:"), ("walk", 11, ":3:22:")] {
        let file = script(&format!(
            r#"walk(a:z,b:z):z := ? =>
    = a 0z : b
    _ : +/ ({call} [(- a 1z)] [(+ b 1z)])
!^ =>
    ! print (walk {count}z 0z)
"#,
        ));
        for optimize in ["0", "1"] {
            let run = |depth| {
                flux()
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_MAX_DEPTH", depth)
                    .arg(file.join("test.flx"))
                    .output()
                    .unwrap()
            };
            let ordinary = run("128");
            assert!(ordinary.status.success(), "{}", text(&ordinary.stderr));
            assert_eq!(ordinary.stdout, format!("{count}\n").as_bytes());

            let bounded = run("24");
            assert!(!bounded.status.success());
            assert!(bounded.stdout.is_empty());
            let diagnostic =
                format!("{at} R0001: prototype nesting or recursion limit (24) exceeded");
            assert!(
                text(&bounded.stderr).contains(&diagnostic),
                "{}",
                text(&bounded.stderr)
            );
        }
    }
}

#[test]
fn locus_direct_scalar_recursion_uses_slots_without_symbol_or_parent_search() {
    let file = script(
        r#"
offset := 7z
loop(n:n, acc:z):z := ? =>
    = n 0n : + acc offset
    _ : loop (- n 1n) (+ acc 1z)
!^ =>
    ! print loop 1000n 0z
"#,
    );
    for optimize in ["0", "1"] {
        let output = flux()
            .env("FLUX_OPTIMIZE", optimize)
            .env("FLUX_MAX_FRAMES", "8")
            .env("FLUX_EXECUTION_METRICS", "1")
            .arg("phases")
            .arg(file.join("test.flx"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(output.stdout, b"1007\n");
        let metric = |key: &str| -> usize {
            text(&output.stderr)
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once('\t')?;
                    (name == key).then(|| value.parse().unwrap())
                })
                .unwrap()
        };
        assert_eq!(metric("lexical_lookups"), metric("lexical_slot_reads"));
        assert!(metric("lexical_slot_reads") > 4000);
        assert_eq!(metric("lexical_symbol_lookups"), 0);
        assert_eq!(metric("lexical_frame_probes"), 0);
        assert_eq!(metric("reused_lexical_slot_buffers"), 1000);
    }
}

#[test]
fn locus_preserves_captured_shadowed_locals_and_match_stages() {
    let file = script(
        r#"
offset := 7z
produce(x:z):z -> z :=
    saved := + x offset
    local(x:z):z := + saved x
    &local
!^ =>
    f := produce 5z
    picked := ?= [4z 6z] =>
        [] : 0z
        [head | _] : | =>
            head
            + $ 2z
    ! print (@ f 3z, picked)
"#,
    );
    for args in [&[][..], &["run-hir"][..]] {
        let output = invoke(&file, args);
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(output.stdout, b"(15, 6)\n");
    }
}

#[test]
fn registrum_matches_scalar_calls_control_and_authored_fault_order() {
    let file = script(
        r#"base := + 3n 4n
sum(x:n):n := ? =>
    = x 0n : base
    _ : + x (sum (- x 1n))
even(x:n):b := ? =>
    = x 0n : 1b
    _ : odd (- x 1n)
odd(x:n):b := ? =>
    = x 0n : 0b
    _ : even (- x 1n)
pick(x:q):q := ? =>
    = x 0q : 7q
    _ : / 1q x
bad(x:q):q := + (/ 1q x) (/ 0q 0q)
!^ =>
    ! print "before"
    ! print sum 9n
    ! print odd 30n
    ! print pick 0q
    ! print bad 0q
"#,
    );
    let invocation = |frontend: &[&str], optimize, vm, work: usize, depth: u16| {
        flux()
            .env("FLUX_REGISTRUM", vm)
            .env("FLUX_OPTIMIZE", optimize)
            .env("FLUX_MAX_WORK", work.to_string())
            .env("FLUX_MAX_DEPTH", depth.to_string())
            .args(frontend)
            .arg(file.join("test.flx"))
            .output()
            .unwrap()
    };
    for frontend in [vec![], vec!["run-hir"]] {
        for optimize in ["0", "1"] {
            let mut checked_failure = false;
            for (work, depth) in [
                (20, 128),
                (200, 128),
                (284, 128),
                (1_000_000, 7),
                (1_000_000, 128),
            ] {
                let reference = invocation(&frontend, optimize, "0", work, depth);
                let vm = invocation(&frontend, optimize, "1", work, depth);
                assert_eq!(reference.status, vm.status);
                assert_eq!(reference.stdout, vm.stdout);
                assert_eq!(reference.stderr, vm.stderr);
                assert!(!vm.status.success());
                if work == 1_000_000 && depth == 128 {
                    assert_eq!(vm.stdout, b"before\n52\n0b\n7\n");
                    assert!(text(&vm.stderr).contains(":14:"), "{}", text(&vm.stderr));
                    assert!(text(&vm.stderr).contains("division by zero"));
                    checked_failure = true;
                }
            }
            assert!(checked_failure);
        }
    }
}

#[test]
fn registrum_counts_executed_instructions_and_keeps_exact_work_boundary() {
    let file = script(
        r#"sum(x:n):n := ? =>
    = x 0n : 0n
    _ : + x (sum (- x 1n))
!^ =>
    ! print sum 11n
"#,
    );
    for optimize in ["0", "1"] {
        let run = |vm: &str, mode: &str, work: &str| {
            flux()
                .env("FLUX_REGISTRUM", vm)
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_MACHINA_METRICS", "1")
                .env("FLUX_EXECUTION_METRICS", "1")
                .env("FLUX_MAX_WORK", work)
                .arg(mode)
                .arg(file.join("test.flx"))
                .output()
                .unwrap()
        };
        let metric = |output: &Output, name: &str| {
            text(&output.stderr)
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .find_map(|(key, value)| (key == name).then(|| value.parse::<usize>().unwrap()))
                .unwrap()
        };
        let reference = run("0", "phases", "1000000");
        let vm = run("1", "phases", "1000000");
        assert!(reference.status.success(), "{}", text(&reference.stderr));
        assert!(vm.status.success(), "{}", text(&vm.stderr));
        assert!(vm.stdout.starts_with(b"66\n"));
        assert_eq!(metric(&reference, "scalar_vm_instructions"), 0);
        assert!(metric(&vm, "scalar_vm_instructions") > 100);
        let work = metric(&vm, "work_units");
        assert_eq!(metric(&reference, "work_units"), work);
        assert_eq!(
            metric(&reference, "call_preparations"),
            metric(&vm, "call_preparations")
        );
        for (fuel, success) in [(work, true), (work - 1, false)] {
            let fuel = fuel.to_string();
            let reference = run("0", "run-hir", &fuel);
            let vm = run("1", "run-hir", &fuel);
            assert_eq!(reference.status, vm.status);
            assert_eq!(reference.stdout, vm.stdout);
            assert_eq!(reference.stderr, vm.stderr);
            assert_eq!(vm.status.success(), success);
        }
    }
}

#[test]
fn registrum_declines_unsupported_cohorts_and_keeps_unselected_atoms_lazy() {
    // Group still lacks a VM continuation. A native key keeps the declined
    // Preview entirely on HIR, without an unrelated authored callback island.
    let unsupported = script("count := # (=: &| [1z -2z])\n!^ =>\n    ! print count\n");
    let output = flux()
        .env("FLUX_REGISTRUM", "1")
        .env("FLUX_EXECUTION_METRICS", "1")
        .arg("phases")
        .arg(unsupported.join("test.flx"))
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(text(&output.stderr).contains("scalar_vm_instructions\t0"));
    assert!(output.stdout.starts_with(b"2\n"));
    let lazy = script(
        "x := ? =>\n    1b : 7z\n    _ : 12345678901234567890123456789012345678901234567890z\n!^ =>\n    ! print x\n",
    );
    let call = |enabled| {
        flux()
            .env("FLUX_REGISTRUM", enabled)
            .env("FLUX_MAX_EXACT_BITS", "8")
            .arg(lazy.join("test.flx"))
            .output()
            .unwrap()
    };
    let reference = call("0");
    let vm = call("1");
    assert!(vm.status.success(), "{}", text(&vm.stderr));
    assert_eq!(reference.stdout, vm.stdout);
    assert_eq!(vm.stdout, b"7\n");
}

#[test]
fn captura_reclaims_unrelated_locals_of_escaping_named_callables() {
    let file = script(include_str!("../../benchmarks/memoria/captura.flx"));
    let measured = |optimize, frames| {
        flux()
            .env("FLUX_OPTIMIZE", optimize)
            .env("FLUX_MAX_FRAMES", frames)
            .env("FLUX_EXECUTION_METRICS", "1")
            .arg("phases")
            .arg(file.join("test.flx"))
            .output()
            .unwrap()
    };
    let metric = |output: &Output, key: &str| -> usize {
        text(&output.stderr)
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once('\t')?;
                (name == key).then(|| value.parse().unwrap())
            })
            .unwrap()
    };
    let reference = measured("0", "1000");
    let candidate = measured("1", "12");
    for output in [&reference, &candidate] {
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(output.stdout, b"123900\n");
    }
    assert_eq!(metric(&reference, "owned_capture_environments"), 0);
    assert_eq!(metric(&candidate, "owned_capture_environments"), 200);
    assert!(metric(&candidate, "owned_capture_reclaims") >= 200);
    let rejected = measured("0", "12");
    assert!(!rejected.status.success());
    assert!(text(&rejected.stderr).contains("live lexical frame limit"));
}

#[test]
fn captura_preserves_ready_and_deferred_aliases_across_actions_and_escapes() {
    let file = script(
        r#"
<< "res"
make(x:z):!(z^ioerr) := !^ =>
    ^? (! (print x))
    + x 1z
late(x:z):z -> z := =>
    alias := &future
    base := + x 1z
    future(y:z):z := + base y
    alias
recursive(base:z):n -> z := =>
    local(k:n):z := ? =>
        = k 0n : base
        _ : local (- k 1n)
    &local
throw(x:z):z^(z->z) := ^ =>
    ^: (\y -> + x y)
apply(f:z->z):z := @ f 10z
!^ =>
    pair := (make 3z, make 9z)
    ! print "before"
    a := ^? (! (.1 pair))
    b := ^? (! (.2 pair))
    ! print (a, b, @ (late 4z) 8z, @ (recursive 43z) 6n)
    ! print (res.maperr &apply (throw 2z))
"#,
    );
    for optimize in ["0", "1"] {
        let output = flux()
            .env("FLUX_OPTIMIZE", optimize)
            .arg("run-hir")
            .arg(file.join("test.flx"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(output.stdout, b"before\n3\n9\n(4, 10, 13, 43)\nerr 12\n");
    }
}

#[test]
fn captura_agrees_for_transitive_and_aggregate_aliases() {
    let file = script(
        r#"
<< stream
box ::
    | kept (z -> z)
stash(x:z): box := kept (\y -> + x y)
record(x:z): .{f:z -> z} := .{f := (\y -> + x y)}
dict(x:z) := #{ 1z : (\y -> + x y) }
nested(x:z): z -> z -> z := \y -> (\z -> + x (+ y z))
polymorphic(x:~a): z -> ~a := \v -> x
collect_later(x:z): stream[z] := stream.map (\y -> + x y) (stream.from [6z 7z])
unbox(b:box):z := ?= b =>
    (kept f): @ f 10z
!^ =>
    ! print (unbox (stash 4z))
    ! print (@ (.f (record 5z)) 10z)
    ! print (@ (?! (.: 1z (dict 6z))) 10z)
    ! print (@@2 (nested 7z) 10z 11z)
    ! print (@ (polymorphic "evidence") 10z)
    ! print (stream.collect (collect_later 8z))
"#,
    );
    for optimize in ["0", "1"] {
        let output = flux()
            .env("FLUX_OPTIMIZE", optimize)
            .arg("run-hir")
            .arg(file.join("test.flx"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(output.stdout, b"14\n15\n16\n28\nevidence\n[14 15]\n");
    }
}

#[test]
fn vocatio_matches_partial_captures_and_elides_wide_argument_buffers() {
    let file = script(include_str!("../../benchmarks/vocatio.flx"));
    let metric = |output: &Output, key| {
        text(&output.stderr)
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find_map(|(name, value)| (name == key).then(|| value.parse::<usize>().unwrap()))
            .unwrap()
    };
    for optimize in ["0", "1"] {
        let run = |vm| {
            flux()
                .env("FLUX_REGISTRUM", vm)
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_MACHINA_METRICS", "1")
                .env("FLUX_EXECUTION_METRICS", "1")
                .arg("phases")
                .arg(file.join("test.flx"))
                .output()
                .unwrap()
        };
        let reference = run("0");
        let vm = run("1");
        assert!(reference.status.success(), "{}", text(&reference.stderr));
        assert!(vm.status.success(), "{}", text(&vm.stderr));
        assert_eq!(reference.stdout, vm.stdout);
        assert!(vm.stdout.starts_with(b"21\n42\n55\n"));
        assert_eq!(metric(&vm, "vm_direct_calls"), 1);
        // Generic eager startup uses ordinary call ownership; the scalar
        // register-only specialization is no longer required for this input.
        assert_eq!(metric(&vm, "vm_register_calls"), 0);
        assert_eq!(metric(&vm, "vm_indirect_calls"), 5);
        assert_eq!(metric(&vm, "vm_partial_calls"), 2);
        assert_eq!(metric(&vm, "vm_tail_transfers"), 2);
        assert_eq!(metric(&vm, "partial_backings"), 2);
        assert_eq!(metric(&vm, "work_units"), metric(&reference, "work_units"));
        assert_eq!(
            metric(&vm, "call_preparations"),
            metric(&reference, "call_preparations")
        );
        assert_eq!(
            metric(&vm, "direct_value_buffers") + metric(&vm, "vm_inline_scalar_calls"),
            metric(&reference, "direct_value_buffers")
        );
    }
}

#[test]
fn transitus_c02_inline_scalar_kernels_preserve_metrics_and_every_work_cutoff() {
    let file = script(
        r#"<< math
value(x:z):z := + (| (-: x)) (// 9z 2z)
exact(a:z, b:z):b := && (== a a) (&& (/= a b) (<= a b))
real(a:r):b := == (math.sqrt a) 3r
! =>
    ? =>
        && (== (value -6z) 10z)
            (&& (real 9r)
                (exact 1234567890123456789012345678901234567890z 1234567890123456789012345678901234567891z)) : 0n
        _ : 1n
"#,
    );
    let metric = |out: &Output, key| {
        text(&out.stderr)
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find_map(|(name, value)| (name == key).then(|| value.parse::<usize>().unwrap()))
            .unwrap()
    };
    for optimize in ["0", "1"] {
        let run = |backend, verb, work: usize| {
            let mut command = flux();
            command
                .env("FLUX_OPTIMIZE", optimize)
                .env("FLUX_MAX_WORK", work.to_string())
                .args(["--backend", backend, verb]);
            if verb == "phases" {
                command
                    .env("FLUX_EXECUTION_METRICS", "1")
                    .env("FLUX_MACHINA_METRICS", "1");
            }
            command.arg(file.join("test.flx")).output().unwrap()
        };
        let reference = run("hir", "phases", 1_000_000);
        let vm = run("vm", "phases", 1_000_000);
        assert!(reference.status.success(), "{}", text(&reference.stderr));
        assert!(vm.status.success(), "{}", text(&vm.stderr));
        assert!(reference.stdout.is_empty() && vm.stdout.is_empty());
        assert_eq!(metric(&vm, "vm_image_entries"), 1);
        assert_eq!(metric(&vm, "hir_dispatches"), 0);
        assert_eq!(metric(&vm, "hir_fallback_dispatches"), 0);
        assert_eq!(metric(&reference, "vm_inline_scalar_calls"), 0);
        let inline = metric(&vm, "vm_inline_scalar_calls");
        assert!(inline > 8);
        assert_eq!(metric(&vm, "direct_value_buffers"), 0);
        assert_eq!(metric(&reference, "direct_value_buffers"), inline);
        let spent = metric(&reference, "work_units");
        assert_eq!(metric(&vm, "work_units"), spent);
        // Compare the first exhausted decision at each positive cutoff, not
        // just the work totals or a truncated diagnostic category.
        for limit in 1..=spent {
            let reference = run("hir", "run-hir", limit);
            let vm = run("vm", "run-hir", limit);
            assert_eq!(reference.status, vm.status, "work={limit}");
            assert_eq!(reference.stdout, vm.stdout, "work={limit}");
            assert_eq!(reference.stderr, vm.stderr, "work={limit}");
            assert_eq!(vm.status.success(), limit == spent, "work={limit}");
        }
    }
}

#[test]
fn transitus_c02_inline_scalar_keeps_left_widening_failure_before_right_zero() {
    let file = script(
        r#"fail(x:z):z := * (* x x) (// 1z 0z)
! =>
    ? =>
        == (fail 8z) 0z : 0n
        _ : 1n
"#,
    );
    for optimize in ["0", "1"] {
        for (bits, expected) in [
            (
                "6",
                ":1:18: R0001: exact numeric resource bit limit exceeded",
            ),
            ("1024", ":1:26: R0001: division by zero"),
        ] {
            let run = |backend| {
                flux()
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_MAX_EXACT_BITS", bits)
                    .args(["--backend", backend, "run-hir"])
                    .arg(file.join("test.flx"))
                    .output()
                    .unwrap()
            };
            let reference = run("hir");
            let vm = run("vm");
            assert_eq!(vm.status.code(), Some(1));
            assert!(vm.stdout.is_empty());
            assert_eq!(reference.status, vm.status);
            assert_eq!(reference.stdout, vm.stdout);
            assert_eq!(reference.stderr, vm.stderr);
            assert!(text(&vm.stderr).contains(expected), "{}", text(&vm.stderr));
        }
    }
}

#[test]
fn transitus_c03_borrows_exact_small_calls_but_keeps_partial_application() {
    let file = script(
        r#"inc(x:z):z := + x 1z
sum(a:z, b:z):z := + a b
apply_closed(x:z):z := @ &inc x
! =>
    ? =>
        == (+ (apply_closed (sum 2z 3z)) (@ (@ &sum 5z) 7z)) 18z : 0n
        _ : 1n
"#,
    );
    let metric = |out: &Output, key| {
        text(&out.stderr)
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find_map(|(name, value)| (name == key).then(|| value.parse::<usize>().unwrap()))
            .unwrap()
    };
    for optimize in ["0", "1"] {
        let run = |backend, verb, limit: Option<(&str, usize)>| {
            let mut command = flux();
            command
                .env("FLUX_OPTIMIZE", optimize)
                .args(["--backend", backend, verb]);
            if let Some((name, limit)) = limit {
                command.env(name, limit.to_string());
            }
            if verb == "phases" {
                command
                    .env("FLUX_EXECUTION_METRICS", "1")
                    .env("FLUX_MACHINA_METRICS", "1");
            }
            command.arg(file.join("test.flx")).output().unwrap()
        };
        let reference = run("hir", "phases", None);
        let vm = run("vm", "phases", None);
        assert!(reference.status.success(), "{}", text(&reference.stderr));
        assert!(vm.status.success(), "{}", text(&vm.stderr));
        assert!(reference.stdout.is_empty() && vm.stdout.is_empty());
        assert_eq!(metric(&vm, "vm_image_entries"), 1);
        assert_eq!(metric(&vm, "hir_dispatches"), 0);
        assert_eq!(metric(&vm, "hir_fallback_dispatches"), 0);
        assert_eq!(metric(&vm, "vm_direct_calls"), 2);
        assert_eq!(metric(&vm, "vm_indirect_calls"), 3);
        assert_eq!(metric(&vm, "vm_borrowed_small_direct_calls"), 2);
        assert_eq!(metric(&vm, "vm_borrowed_small_indirect_calls"), 1);
        // The inner partial and its later saturation are not eligible.
        assert_eq!(metric(&vm, "vm_partial_calls"), 1);
        assert_eq!(metric(&vm, "partial_backings"), 1);
        assert_eq!(metric(&vm, "vm_register_calls"), 0);
        assert_eq!(metric(&vm, "inline_user_value_bundles"), 3);
        assert_eq!(metric(&reference, "inline_user_type_bundles"), 3);
        assert_eq!(metric(&vm, "inline_user_type_bundles"), 0);
        assert_eq!(metric(&reference, "shared_callable_copies"), 2);
        assert_eq!(metric(&vm, "shared_callable_copies"), 0);
        assert_eq!(
            metric(&reference, "call_preparations"),
            metric(&vm, "call_preparations")
        );
        let work = metric(&reference, "work_units");
        assert_eq!(metric(&vm, "work_units"), work);
        for (limit, success) in (1..=work)
            .map(|n| (("FLUX_MAX_WORK", n), n == work))
            .chain((1..=8).map(|n| (("FLUX_MAX_DEPTH", n), n >= 6)))
        {
            let reference = run("hir", "run-hir", Some(limit));
            let vm = run("vm", "run-hir", Some(limit));
            assert_eq!(reference.status, vm.status, "{limit:?}");
            assert_eq!(reference.stdout, vm.stdout, "{limit:?}");
            assert_eq!(reference.stderr, vm.stderr, "{limit:?}");
            assert_eq!(vm.status.success(), success, "{limit:?}");
        }
    }
}

#[test]
fn vocatio_keeps_partial_creation_and_invocation_failures_ordered() {
    let file = script(
        r#"ratio(a:q, b:q):q := / a b
selected := &ratio
safe := @ selected 7q
fail(x:q):q := @ safe x
!^ =>
    ! print "started"
    ! print fail 0q
"#,
    );
    for mode in [&[][..], &["run-hir"][..]] {
        for optimize in ["0", "1"] {
            for fuel in ["7", "20", "28", "1000000"] {
                let run = |vm| {
                    flux()
                        .env("FLUX_REGISTRUM", vm)
                        .env("FLUX_OPTIMIZE", optimize)
                        .env("FLUX_MAX_WORK", fuel)
                        .args(mode)
                        .arg(file.join("test.flx"))
                        .output()
                        .unwrap()
                };
                let reference = run("0");
                let vm = run("1");
                assert_eq!(reference.status, vm.status);
                assert_eq!(reference.stdout, vm.stdout);
                assert_eq!(reference.stderr, vm.stderr);
                if fuel == "1000000" {
                    assert_eq!(vm.stdout, b"started\n");
                    assert!(text(&vm.stderr).contains(":1:22: R0001: division by zero"));
                }
            }
        }
    }
}

#[test]
fn vm_captura_executes_owned_and_linked_captures_and_compact_instances() {
    let cases = [
        (
            include_str!("../fixtures/vm-captura/escaping.flx"),
            &b"before\n(15, 38, 21, 12)\n"[..],
            true,
        ),
        (
            include_str!("../fixtures/vm-captura/groups.flx"),
            &b"(16, 37, 11, 13)\n"[..],
            false,
        ),
        (
            include_str!("../fixtures/vm-captura/evidence.flx"),
            &b"11\n5\nb\n1b\n[2]\n"[..],
            false,
        ),
        (
            include_str!("../fixtures/vm-captura/strict_and_scoped.flx"),
            &b"12\n"[..],
            true,
        ),
    ];
    let metric = |out: &Output, key: &str| -> usize {
        text(&out.stderr)
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once('\t')?;
                (name == key).then(|| value.parse().unwrap())
            })
            .unwrap_or_else(|| panic!("missing {key}: {}", text(&out.stderr)))
    };
    for (index, (source, expected, owns)) in cases.into_iter().enumerate() {
        let file = script(source);
        let path = file.join("test.flx");
        for optimize in ["0", "1"] {
            let measured = |vm| {
                flux()
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_EXECUTION_METRICS", "1")
                    .env("FLUX_MACHINA_METRICS", "1")
                    .env("FLUX_REGISTRUM", vm)
                    .arg("phases")
                    .arg(&path)
                    .output()
                    .unwrap()
            };
            let original = measured("0");
            let candidate = measured("1");
            for output in [&original, &candidate] {
                assert!(output.status.success(), "{}", text(&output.stderr));
                assert_eq!(output.stdout, expected);
            }
            assert_eq!(metric(&original, "scalar_vm_instructions"), 0);
            assert!(metric(&candidate, "scalar_vm_instructions") > 0);
            assert_eq!(
                metric(&candidate, "work_units"),
                metric(&original, "work_units")
            );
            if owns && optimize == "1" {
                assert_eq!(
                    metric(&candidate, "vm_owned_capture_reads"),
                    if index == 0 { 4 } else { 1 }
                );
            } else if index != 2 {
                assert!(metric(&candidate, "vm_linked_capture_reads") > 0);
            }
            if index == 1 {
                assert_eq!(metric(&candidate, "vm_direct_calls"), 10);
            }
            if index == 2 {
                assert_eq!(metric(&candidate, "vm_compact_body_entries"), 4);
                assert_eq!(metric(&candidate, "vm_evidence_declines"), 1);
            }
            for vm in ["0", "1"] {
                let out = flux()
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_REGISTRUM", vm)
                    .arg("run-hir")
                    .arg(&path)
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{}", text(&out.stderr));
                assert_eq!(out.stdout, expected);
            }
        }
    }
}

#[test]
fn vm_captura_keeps_exact_fault_origin_and_no_effect_replay() {
    let file = script(include_str!("../fixtures/vm-captura/fault.flx"));
    let path = file.join("test.flx");
    for optimize in ["0", "1"] {
        for frontend in [&[][..], &["run-hir"][..]] {
            let run = |vm| {
                flux()
                    .env("FLUX_OPTIMIZE", optimize)
                    .env("FLUX_REGISTRUM", vm)
                    .env("FLUX_MAX_EXACT_BITS", "6")
                    .args(frontend)
                    .arg(&path)
                    .output()
                    .unwrap()
            };
            let reference = run("0");
            let candidate = run("1");
            assert!(!candidate.status.success());
            assert_eq!(reference.status, candidate.status);
            assert_eq!(reference.stdout, b"before\n");
            assert_eq!(reference.stdout, candidate.stdout);
            assert_eq!(reference.stderr, candidate.stderr);
            assert!(text(&candidate.stderr).contains("division by zero"));
        }
    }
}
