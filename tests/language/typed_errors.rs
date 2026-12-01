use crate::support::{script_output, TempDir};
use std::{fs, process::Output};

fn script(source: &str) -> TempDir {
    TempDir::with_script("flux-typed-errors", "test.flx", source)
}

fn cli(file: &TempDir, mode: &str) -> Output {
    script_output(file.path(), [mode], "test.flx")
}

fn strict(script: &TempDir, expected: &str) {
    strict_modes(|mode| cli(script, mode), expected);
}

fn strict_canonical(script: &TempDir, expected: &str) {
    strict_modes(
        |mode| {
            crate::support::canonical_flux()
                .current_dir(script.path())
                .args([mode, "test.flx"])
                .output()
                .expect("run canonical Flux")
        },
        expected,
    );
}

fn strict_modes(run: impl Fn(&str) -> Output, expected: &str) {
    for mode in ["check", "hir", "run-hir"] {
        let out = run(mode);
        assert!(
            out.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        match mode {
            "check" => assert!(out.stdout.is_empty(), "checking ran effects"),
            "hir" => assert!(String::from_utf8_lossy(&out.stdout).contains("HirProgram")),
            _ => assert_eq!(String::from_utf8_lossy(&out.stdout), expected),
        }
    }
}

fn rejected(source: &str, expected: &[&str]) {
    let script = script(source);
    for mode in ["check", "hir"] {
        let out = cli(&script, mode);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success()
                && !stderr.contains("E0400")
                && expected.iter().any(|fragment| {
                    stderr
                        .to_ascii_lowercase()
                        .contains(&fragment.to_ascii_lowercase())
                }),
            "{mode}: {stderr}\n{source}"
        );
    }
}

const DIV: &str = r#"
<< "io"
diverr ::
    | zero
div(x,y:q):q^diverr := (^ =>
    (? =>
        = y 0 : ^: zero
        _ : / x y
    )
)
emit(x) := (! =>
    (^= ! io.print x =>
        _ : ()
    )
)
"#;

#[test]
fn success_bypasses_recovery_and_caret_arithmetic_is_unchanged() {
    let source = format!(
        r#"{DIV}
<< "math"
! =>
    ! emit (^= div 12 3 =>
        zero : / 1q 0q
    )
    ! emit (^= div 12 0 =>
        zero : 9q
    )
    ! emit ** 2 3
    ! emit math.sqrt 81"#
    );
    strict(&script(&source), "4\n9\n8\n9\n");
}

#[test]
fn nested_results_and_lexically_nested_boundaries_are_distinct() {
    let source = format!(
        r#"{DIV}
inner(x:q):q^diverr := (^ =>
    ^? div 12 x
)
outer(x:q):(q^diverr)^diverr := (^ =>
    inner x
)
! =>
    first := ^= outer 0 =>
        zero : div 99 3
    ! emit (^= first =>
        zero : 7q
    )
    ! emit (^= (^= outer 6 =>
        zero : div 99 3
    ) =>
        zero : 7q
    )"#
    );
    strict(&script(&source), "7\n2\n");
}

#[test]
fn nominal_recovery_matches_constructor_and_binds_payload_once() {
    let source = r#"<< "io"
err ::
    | plain
    | detail s
make(x:s):s^err := (^ =>
    ^: detail x
)
emit(x) := (! =>
    (^= ! io.print x =>
        _ : ()
    )
)
! =>
    ! emit (^= make "original" =>
        plain : "wrong"
        detail msg : msg
    )"#;
    strict(&script(source), "original\n");
}

#[test]
fn unmatched_lexical_targets_and_discarded_results_are_static_errors() {
    rejected("x := ^: 1z", &["boundary", "outside"]);
    rejected("x := ^? (^ =>\n    1z\n)", &["boundary", "outside"]);
    rejected(
        "f(x:z):z^z := (^ =>\n    g(y:z):z := ^: y\n    g x\n)",
        &["boundary", "outside"],
    );
    rejected(
        "f(x:z):z^z := (^ =>\n    g := \\y -> ^: y\n    @ g x\n)",
        &["boundary", "outside"],
    );
    rejected(
        "f(x:z):(!z)^z := (^ =>\n    (! =>\n        ^: x\n    )\n)",
        &["boundary", "outside"],
    );
    rejected(
        &format!("{DIV}! =>\n    div 12 3\n    ()\n"),
        &["discard", "unhandled", "unused"],
    );
}

#[test]
fn invalid_recovery_arms_cannot_be_accepted_by_fallback() {
    let base = r#"err ::
    | plain
    | detail s
mk(x:s):s^err := (^ =>
    ^: detail x
)"#;
    for (arms, expected) in [
        ("plain : \"a\"", &["exhaust", "missing"][..]),
        (
            "_ : \"a\"\n    detail msg : msg",
            &["unreach", "last", "catch-all"][..],
        ),
        (
            "detail : \"a\"\n    _ : \"b\"",
            &["arity", "payload", "bind", "expected identifier"][..],
        ),
        (
            "plain : \"a\"\n    plain : \"b\"\n    _ : \"c\"",
            &["duplicate", "unreach"][..],
        ),
    ] {
        rejected(
            &format!("{base}\nx := (^= mk \"x\" =>\n    {arms}\n)"),
            expected,
        );
    }
}

#[test]
fn propagation_keeps_completed_output_and_original_failure_context() {
    let source = format!(
        r#"{DIV}
work(x:q):!(q^diverr) := (! =>
    (^ =>
        printed := ! emit "before"
        ^? div 12 x
    )
)
! =>
    (^ =>
        value := ^? ! work 0
        printed := ! emit value
        ()
    )"#
    );
    let fixture = script(&source);
    let check = cli(&fixture, "check");
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    assert!(check.stdout.is_empty());
    let out = cli(&fixture, "run-hir");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "before\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("diverr") && stderr.contains("zero"),
        "{stderr}"
    );
    assert!(
        stderr.contains("test.flx:7:"),
        "missing original raise locus: {stderr}"
    );
    assert_eq!(stderr.matches("propagated here").count(), 2, "{stderr}");
}

#[test]
fn fallible_typed_csv_can_recover_and_preserves_empty_headers() {
    let source = r#"
<< "csv"
row :: { name:s, value:q }
empty:#row := #[]
! =>
    (^ =>
        rows:#row := (^= ! csv.read "not-present.csv" =>
            _ : empty
        )
        written := ^? ! csv.write "out.csv" rows
        ()
    )
"#;
    let fixture = script(source);
    strict(&fixture, "");
    let text = fs::read_to_string(fixture.join("out.csv")).expect("output CSV");
    assert_eq!(text.replace("\r\n", "\n"), "name,value\n");
}

#[test]
fn mapping_fallible_elements_does_not_short_circuit() {
    let source = format!(
        r#"{DIV}
each(x:q):q^diverr := div 12 x
recover(x:q^diverr):q := ^= x =>
    zero : 0q
! =>
    ! emit @: &recover (@: &each [3q 0q 6q])"#
    );
    strict(&script(&source), "[4 0 2]\n");
}

#[test]
fn ordinary_domain_error_is_not_caught_by_typed_recovery() {
    let source = format!(
        r#"{DIV}
fatal(x:q):q^diverr := (^ =>
    / 1q x
)
! =>
    ! emit (^= fatal 0 =>
        zero : 7q
    )"#
    );
    let f = script(&source);
    let check = cli(&f, "check");
    assert!(
        check.status.success(),
        "check: {}",
        String::from_utf8_lossy(&check.stderr)
    );
    let out = cli(&f, "run-hir");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && out.stdout.is_empty(), "{stderr}");
    assert!(
        stderr.contains("division") && !stderr.contains("R0101") && !stderr.contains("E0400"),
        "{stderr}"
    );
}

#[test]
fn checked_exact_division_recovers_zero_without_catching_fatal_errors() {
    let source = r#"<< "math"
<< "io"
emit(x) := (! =>
    (^= ! io.print x =>
        _ : ()
    )
)
! =>
    ! emit (^= math.div 1q 2q =>
        divzero : 0q
        range : 0q
    )
    ! emit (^= math.div 1q 0q =>
        divzero : 7q
        range : 0q
    )"#;
    strict(&script(source), "1/2\n7\n");
}

const CSV_WORKFLOW: &str = r#"
<< "csv"
obs :: { name:s, value:q }
err ::
    | source csverr
    | empty
load(p:s):!(#obs^err) := (! =>
    (^ =>
        t:#obs := (^= ! csv.read p =>
            e : ^: source e
        )
        (? =>
            = (# t) 0 : ^: empty
            _ : t
        )
    )
)
! =>
    (^ =>
        t := ^? ! load "input.csv"
        avg .value t
        ()
    )
"#;

#[test]
fn requested_workflow_checks_runs_and_translates_csv_failure() {
    let valid = script(CSV_WORKFLOW);
    fs::write(valid.join("input.csv"), "name,value\nexample,0.5\n").expect("valid CSV");
    strict(&valid, "");

    for (file, constructor) in [(None, "source"), (Some("name,value\n"), "empty")] {
        let f = script(CSV_WORKFLOW);
        if let Some(contents) = file {
            fs::write(f.join("input.csv"), contents).expect("CSV fixture");
        }
        assert!(cli(&f, "check").status.success());
        let out = cli(&f, "run-hir");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{stderr}");
        assert!(
            stderr.contains(constructor) && !stderr.contains("E0400"),
            "{stderr}"
        );
    }
}

#[test]
fn malformed_csv_binds_cell_payload_and_does_not_become_optional_absence() {
    let source = r#"
<< "csv"
<< "io"
row :: { name:s, value:?q }
empty:#row := #[]
! =>
    parsed:#row := (^= ! csv.read "cells.csv" =>
        cellerr r col bad : (? =>
            && (= r 3n) (= col "value") : #[row { name := bad, value := ?0 }]
            _ : empty
        )
        _ : empty
    )
    (^= ! io.print .name parsed =>
        _ : ()
    )
"#;
    let f = script(source);
    fs::write(
        f.join("cells.csv"),
        "name,value\n\"missing\nname\",\ninvalid,oops\n",
    )
    .expect("CSV fixture");
    strict(&f, "[oops]\n");
}

#[test]
fn creating_fallible_actions_is_inert_and_read_error_is_typed() {
    let source = r#"
<< "io"
pending := io.write "never.txt" "not executed"
! =>
    text := (^= ! io.read "missing.txt" =>
        missing path : path
        _ : "other"
    )
    (^= ! io.print text =>
        _ : ()
    )
    ()
"#;
    let f = script(source);
    strict(&f, "missing.txt\n");
    assert!(!f.join("never.txt").exists());
}

#[test]
fn source_using_new_carets_never_falls_back_to_legacy() {
    let f = script(&format!("{DIV}\n! =>\n    var [1q 2q]\n    ()"));
    let typed = cli(&f, "hir");
    let expected = String::from_utf8_lossy(&typed.stderr);
    if !typed.status.success() {
        assert!(expected.contains("E0400"), "{expected}");
        let compatible = cli(&f, "check");
        assert!(
            !compatible.status.success()
                && String::from_utf8_lossy(&compatible.stderr).contains("E0400"),
            "check incorrectly accepted a typed-only program through legacy fallback"
        );
    }
}

#[test]
fn result_type_grouping_is_not_implicitly_reassociated() {
    rejected(
        "x:q^s^z := (^ =>\n    1q\n)",
        &["caret", "parenthes", "result"],
    );
    rejected(
        "bad(x:q):q^s := (^ =>\n    ^? (^ =>\n        ^: x\n    )\n)",
        &["unify", "incompatible", "error"],
    );
}

#[test]
fn composed_action_unwrap_requires_a_composed_context() {
    rejected(
        "! =>\n    ! !> 1",
        &["expects a composed Optional or Result action"],
    );
}

#[test]
fn a_pipeline_must_use_or_explicitly_handle_a_result_stage() {
    rejected(
        &format!("{DIV}x := (| =>\n    div 12 3\n    ()\n)"),
        &["discard", "unused", "unhandled", "result"],
    );
    let source = format!(
        r#"{DIV}
via(x:q):q^diverr := (^ =>
    (| =>
        div 12 x
        ^? $
        + $ 1q
    )
)
! =>
    ! emit (^= via 3 =>
        zero : 0q
    )
    ! emit (^= via 0 =>
        zero : 0q
    )"#
    );
    strict(&script(&source), "5\n0\n");
}

#[test]
fn io_csv_aliases_expose_the_same_errors_and_preserve_no_clobber() {
    let source = r#"
<< "io"
row :: { name:s }
load(p:s):!(#row^csverr) := io.read_csv p
tbl:#row := #[row { name := "should-not-replace" }]
! =>
    absent := (^= ! io.exists "missing.csv" =>
        _ : 1b
    )
    (^= ! io.print absent =>
        _ : ()
    )
    selected:#row := (^= ! load "missing.csv" =>
        fileerr _ : tbl
        _ : #[]
    )
    (^= ! io.write_csv "existing.csv" selected =>
        fileerr error : (^= ! io.print error =>
            _ : ()
        )
        _ : ()
    )
"#;
    let f = script(source);
    let original = "name\noriginal\n";
    fs::write(f.join("existing.csv"), original).expect("existing CSV");
    strict(&f, "0b\nexists existing.csv\n");
    assert_eq!(
        fs::read_to_string(f.join("existing.csv")).expect("original CSV"),
        original
    );
}

#[test]
fn typed_csv_error_precedence_is_structural_then_schema_order() {
    let source = r#"
<< "csv"
row :: { left:q, right:q }
! =>
    (^ =>
        parsed:#row := ^? ! csv.read "input.csv"
        ()
    )
"#;
    for (data, expected) in [
        ("right,left\nbad,bad\nshort\n", "rowerr 3"),
        ("right,left\nrightbad,leftbad\n", "cellerr 2 left leftbad"),
    ] {
        let f = script(source);
        fs::write(f.join("input.csv"), data).expect("CSV records");
        assert!(cli(&f, "check").status.success());
        let out = cli(&f, "run-hir");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
    }
}

#[test]
fn old_csv_assignment_gets_an_explicit_migration_diagnostic() {
    let source = r#"
<< "csv"
row :: { value:z }
! =>
    t:#row := ! csv.read "input.csv"
"#;
    rejected(source, &["E0401"]);
    let out = cli(&script(source), "check");
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("without handling its error"));
    assert!(stderr.contains("use ^= to recover or ^? inside a fallible boundary"));
}

#[test]
fn checked_elementary_numeric_siblings_preserve_direct_and_reference_domains() {
    let source = r#"
<< "math"
root : q -> r^numerr := &math.sqrt_checked
logarithm : r -> r -> r^numerr := &math.log_checked
logged : r -> r^numerr := @ logarithm 2r
!^ =>
    ! print (@ root (/ 81q 16q), math.sqrt_checked -1q)
    ! print (@ logged 8r, math.ln_checked 0r, math.log_checked 1r 9r)
    ! print (math.exp_checked 1000r, math.exp_checked -1000r)
    root_wide := ^= math.sqrt_checked (** 2z 2044n) =>
        _ : 0r
    ! print (= root_wide (math.sqrt (** 2z 2044n)), math.sqrt_checked (** 2z 2050n))
"#;
    strict_canonical(
        &script(source),
        "(ok 2.25, err range)\n(ok 3, err range, err range)\n(err range, ok 0)\n(1b, err range)\n",
    );

    rejected(
        r#"<< "math"
bad := math.sqrt_checked [1q 4q]
"#,
        &["num", "scalar", "type"],
    );
}

#[test]
fn checked_numeric_siblings_do_not_catch_operand_or_unchecked_runtime_failures() {
    for (expression, expected) in [
        ("math.sqrt -1q", "square root of a negative number"),
        ("math.ln 0r", "logarithm requires a positive argument"),
        ("math.exp 1000r", "nonfinite real result"),
        ("math.sqrt_checked (/ 1q 0q)", "division by zero"),
    ] {
        let source = format!("<< \"math\"\n!^ =>\n    ! print {expression}\n");
        let file = script(&source);
        let checked = cli(&file, "check");
        assert!(checked.status.success(), "{checked:?}");
        let output = cli(&file, "run-hir");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && output.stdout.is_empty() && stderr.contains(expected),
            "{expression}: {stderr}"
        );
    }
}

#[test]
fn pure_csv_codecs_preserve_shuffled_headers_exact_values_and_wire_quoting() {
    let source = r#"
<< "csv" : codec
<< "res"

sample ::
    site  : s
    ratio : q
    scale : ?d
parse : s -> #sample^csverr := &codec.decode
render : #sample -> s^csverr := &codec.encode
decoded : #sample^csverr := @ parse "ratio,scale,site\n17/6,2.50,\"Fen, north\"\n1/3,,\"Marsh\"\"south\"\n"
empty : #sample^csverr := codec.decode "scale,site,ratio\n"
bad : #sample^csverr := codec.decode "site,ratio,scale\nfen,n/a,?\n"
bad_success(t:#sample):b := 0b
!^ =>
    data := ^= decoded =>
        _ : #[]
    ! print (.site data, .ratio data, .scale data)
    encoded := ^= @ render data =>
        _ : ""
    ! print == encoded "site,ratio,scale\r\n\"Fen, north\",17/6,2.50\r\n\"Marsh\"\"south\",1/3,\r\n"
    no_rows := ^= empty =>
        _ : data
    ! print # no_rows
    ! print ^= res.map &bad_success bad =>
        cellerr row col val : == (row,col,val) (2n,"ratio","n/a")
        _                   : 0b
"#;
    strict_canonical(
        &script(source),
        "([Fen, north Marsh\"south], [17/6 1/3], [?1 2.50 ?0])\n1b\n0\n1b\n",
    );

    rejected(
        r#"<< "csv"
bad := csv.decode "site\nfen\n"
"#,
        &["closed named table success type annotation"],
    );
    rejected(
        r#"<< "csv"
bad := csv.encode #[(3z,4z)]
"#,
        &["expected a record", "named", "row"],
    );
}

#[test]
fn pure_csv_structural_faults_precede_cell_faults_and_blank_optionals_are_not_lossy() {
    let source = r#"
<< "csv"
<< "res"

sample ::
    key   : z
    note  : ?s
malformed : #sample^csverr := csv.decode "note,key\na,not-int\nmissing-key\n"
present_empty := #: .{note := [?1 ""]}
rowcount(t:#sample):n := # t
!^ =>
    ! print ^= res.map &rowcount malformed =>
        rowerr row : row
        _          : 0n
    ! print csv.encode present_empty
"#;
    strict_canonical(&script(source), "3\nerr cellerr 2 note \n");
}

#[test]
fn pure_csv_cannot_recover_runtime_budget_exhaustion() {
    let source = r#"
<< "csv"
<< "res"

obs ::
    value : q
decoded : #obs^csverr := csv.decode "value\n4294967297/1\ninvalid\n"
count(t:#obs):n := # t
!^ =>
    ! print ^= res.map &count decoded =>
        _ : 0n
"#;
    let file = script(source);
    for generic in [false, true] {
        for (variable, value, diagnostic) in [
            (
                "FLUX_MAX_EXACT_BITS",
                "32",
                "exact numeric resource bit limit exceeded",
            ),
            (
                "FLUX_MAX_ELEMENTS",
                "1",
                "CSV result exceeds the collection limit",
            ),
        ] {
            let mut command = crate::support::canonical_flux();
            command
                .current_dir(file.path())
                .args(["run-hir", "test.flx"]);
            crate::support::configure_execution(&mut command, generic, &[(variable, value)]);
            let output = command.output().unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                !output.status.success() && output.stdout.is_empty() && stderr.contains(diagnostic),
                "{variable}, generic={generic}: {stderr}"
            );
        }
    }
}

#[test]
fn pure_csv_distinguishes_malformed_exact_cells_from_decimal_budget_exhaustion() {
    let source = r#"
<< "csv"

obs ::
    value : TYPE
parse : s -> #obs^csverr := &csv.decode
result : #obs^csverr := DECODE "value\nCELL\n"
!^ =>
    ! print result
"#;
    for (ty, cell, fatal) in [
        ("z", "this-is-not-an-integer", false),
        ("n", "this-is-not-a-natural", false),
        ("q", "this-is-not-a-number/1", false),
        ("q", "1/this-is-not-a-number", false),
        ("d", "4294967297.00", true),
    ] {
        for decoder in ["csv.decode", "@ parse"] {
            let file = script(
                &source
                    .replace("TYPE", ty)
                    .replace("DECODE", decoder)
                    .replace("CELL", cell),
            );
            for generic in [false, true] {
                let mut command = crate::support::canonical_flux();
                command
                    .current_dir(file.path())
                    .args(["run-hir", "test.flx"]);
                crate::support::configure_execution(
                    &mut command,
                    generic,
                    &[("FLUX_MAX_EXACT_BITS", "32")],
                );
                let output = command.output().unwrap();
                if fatal {
                    assert!(
                        !output.status.success()
                            && output.stdout.is_empty()
                            && String::from_utf8_lossy(&output.stderr)
                                .contains("decimal coefficient exceeds the resource bit limit"),
                        "{decoder}, generic={generic}: {output:?}"
                    );
                } else {
                    assert!(
                        output.status.success()
                            && output.stderr.is_empty()
                            && output.stdout == format!("err cellerr 2 value {cell}\n").as_bytes(),
                        "{decoder}, generic={generic}: {output:?}"
                    );
                }
            }
        }
    }
}
