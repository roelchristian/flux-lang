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
