use super::repl::repl_output;
use crate::support::{flux, TempDir};
use std::{fs, path::PathBuf, process::Output};

struct Script(TempDir);

impl Script {
    fn new(source: &str) -> Self {
        let script = Self(TempDir::new("cli"));
        fs::write(script.path(), source).unwrap();
        script
    }

    fn path(&self) -> PathBuf {
        self.0.join("test.flx")
    }

    fn invoke(&self, args: &[&str]) -> Output {
        flux().args(args).arg(self.path()).output().unwrap()
    }
}

fn text(stdout: &[u8]) -> &str {
    std::str::from_utf8(stdout).unwrap()
}

#[test]
fn anonymous_entry_runs_once_instead_of_main() {
    let file = Script::new(
        r#"
<< "io" : io;
main:!() := !{ ^= ! io.print "do not run" { _ : (); }; };
!{ ^= ! io.print "run once" { _ : (); }; };
"#,
    );
    let checked = file.invoke(&["check"]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));
    assert!(checked.stdout.is_empty(), "check unexpectedly ran effects");
    let run = file.invoke(&[]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    assert_eq!(text(&run.stdout), "run once\n");
}

#[test]
fn natural_entry_results_and_delimiter_errors_are_distinct() {
    assert_eq!(Script::new("!{ 17 };").invoke(&[]).status.code(), Some(17));
    let out_of_range = Script::new("!{ 256 };").invoke(&[]);
    assert_eq!(out_of_range.status.code(), Some(1));
    assert!(!out_of_range.stderr.is_empty());
    for source in ["!{ }; x := 1;", "!{ }; !{ };", "!{ }"] {
        let output = Script::new(source).invoke(&["check"]);
        assert!(!output.status.success(), "unexpectedly accepted {source}");
    }
}

#[test]
fn tuple_spread_runs_and_single_application_can_take_a_tuple() {
    let file = Script::new(
        r#"
<< "io" : io;
add(x,y:q):q := + x y;
one(x:(q,q)):q := + .1 x .2 x;
!{
    args := (2q,3q);
    ^= ! io.print @@ &add args { _ : (); };
    ^= ! io.print @ &one (7q,8q) { _ : (); };
};
"#,
    );
    let output = file.invoke(&[]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "5\n15\n");
}

#[test]
fn non_ascii_error_reports_byte_position_via_cli() {
    let output = Script::new("x := 1;\n-- comment eé\n").invoke(&["check"]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains(":2:13:"),
        "{}",
        text(&output.stderr)
    );
    assert!(text(&output.stderr).contains("ASCII"));
}

#[test]
fn check_rejects_retired_core_io_spelling() {
    let output = Script::new(r#"!{ !> "do not run"; };"#).invoke(&["check"]);
    assert!(!output.status.success());
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("qualified module action") && stderr.contains("retired"),
        "{stderr}"
    );
}

#[test]
fn repl_does_not_automatically_execute_suspended_action() {
    let output =
        repl_output("a := !{ ^= ! io.print \"marker-effect\" { _ : (); }; };\na\n! a\n:q\n");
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
    let file = Script::new(
        r#"
<< "io" : io;
-- floor quotient with a separate adjacent-sign literal
!{ ^= ! io.print // -7 2 { _ : (); }; };
"#,
    );
    let output = file.invoke(&[]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "-4\n");
    let infix = Script::new("!{ 2 + 3 };").invoke(&["check"]);
    assert!(!infix.status.success());
}

#[test]
fn fmt_normalizes_whitespace_without_editing_input() {
    let file = Script::new("-- comment  \r\n!{ 7 }; \r\n");
    let output = file.invoke(&["fmt"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "-- comment\n!{ 7 };\n");
    assert_eq!(
        fs::read_to_string(file.path()).unwrap(),
        "-- comment  \r\n!{ 7 }; \r\n"
    );
}

#[test]
fn numerical_plan_inspection_is_static_and_metrics_execute_effects_once() {
    let script = Script::new(
        r#"
a := form [2n] [1r 2r];
b := form [2n] [3r 4r];
!^{
    ! print "once";
    ! print ,. <= (-: a) b;
};
"#,
    );
    let checked = script.invoke(&["plan"]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));
    let shown = text(&checked.stdout);
    assert!(shown.contains("checked HIR; not executed"));
    assert!(shown.contains("candidate: packed numerical DAG"));
    assert!(shown.contains("view or construction boundary"));
    assert!(!shown.contains("once"));

    let ordinary = flux()
        .env_remove("FLUX_MACHINA_METRICS")
        .arg("phases")
        .arg(script.path())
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
            .arg(script.path())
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
fn profile_reports_resources_without_replaying_io_or_masking_exit_status() {
    use std::{collections::BTreeMap, io::Write, process::Stdio};

    let file = Script::new(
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
        let mut child = flux()
            .args(mode)
            .arg(file.path())
            .args(["--", "one argument"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"once\n").unwrap();
        child.wait_with_output().unwrap()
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
        ("!{ 256 };", "", "entry exit status"),
        ("x := 1z\n", "", "no executable"),
    ] {
        let file = Script::new(source);
        let ordinary = file.invoke(&[]);
        let profile = file.invoke(&["profile"]);
        assert_eq!(ordinary.status.code(), Some(1));
        assert_eq!(profile.status, ordinary.status);
        assert_eq!(ordinary.stdout, before.as_bytes());
        assert_eq!(profile.stdout, ordinary.stdout);
        assert!(text(&ordinary.stderr).contains(diagnostic));
        assert_eq!(profile.stderr, ordinary.stderr);
    }
}
