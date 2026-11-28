//! Ordo's syntax policy concerns authored syntax, not the checked execution path.
use crate::support::{
    configure_execution, flux, piped_output, script_command, script_output, TempDir,
};
use flux_lang::parser::{parse_with_layout_and_syntax, SyntaxPolicy};

const CANONICAL: &str = "--canonical-syntax";
const HISTORICAL: &str = "--historical-syntax";

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

#[test]
fn canonical_shape_rank_contracts_and_data_delimiters_admit_same_hir() {
    let source = r#"-- ; !{ and the contents of strings are not syntax.
reading :: { value:z, unit:s }
take0(x:array[z |]):array[z |] := x
more(x:array[z | ~n]):array[z | ~n] := + x 3z
data := reading { value := 4z, unit := "cm; !{" }
lookup := #{ "first" : 1z, "second" : 2z }
!^ =>
    ! print (,. take0 (form [] [9z]), ,. more (form [2n] [1z 2z]), .unit data, .: "second" lookup)
"#;
    let dir = TempDir::with_script("puncta-shape", "main.flx", source);
    for mode in [&[CANONICAL][..], &[CANONICAL, "run-hir"][..]] {
        for generic in [false, true] {
            let mut cmd = script_command(dir.path(), mode, "main.flx");
            configure_execution(&mut cmd, generic, &[]);
            let output = cmd.output().unwrap();
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, b"([9], [4 5], cm; !{, ?1 2)\n");
        }
    }
    let fmt = script_output(dir.path(), [CANONICAL, "fmt"], "main.flx");
    assert!(fmt.status.success(), "{fmt:?}");
    assert!(text(&fmt.stdout).contains("array[z |]"));
    assert!(text(&fmt.stdout).contains("-- ; !{ and the contents of strings are not syntax."));
    dir.write("main.flx", text(&fmt.stdout));
    let again = script_output(dir.path(), [CANONICAL, "fmt", "--check"], "main.flx");
    assert!(again.status.success(), "{again:?}");
}

#[test]
fn authored_retired_forms_get_precise_diagnostics_and_can_be_read_explicitly() {
    let cases = [
        ("x := 3z;\n", "main.flx:1:8", "`;` is reserved"),
        (
            "id(x:array[z;]):array[z;] := x\n",
            "main.flx:1:13",
            "`;` is reserved",
        ),
        (
            "x := { 3z }\n",
            "main.flx:1:6",
            "legacy computational braces; write `=>`",
        ),
        (
            "! { 3z }\n",
            "main.flx:1:1",
            "legacy computational braces; write `! =>`",
        ),
        (
            "!^{}\n",
            "main.flx:1:1",
            "legacy computational braces; write `!^ =>`",
        ),
        ("x := ? { _ : 3z; }\n", "main.flx:1:16", "`;` is reserved"),
        (
            "x := => (3z)\n",
            "main.flx:1:6",
            "legacy inline computational scope",
        ),
        (
            "x := &{ . }\n",
            "main.flx:1:6",
            "legacy computational braces; write `& =>`",
        ),
        (
            "test/1:z->z => @{ +; .; . }\n",
            "main.flx:1:20",
            "`;` is reserved",
        ),
    ];
    for (source, span, message) in cases {
        let dir = TempDir::with_script("puncta-retired", "main.flx", source);
        let strict = script_output(dir.path(), [CANONICAL, "check"], "main.flx");
        let diagnostic = text(&strict.stderr);
        assert!(!strict.status.success(), "{source}");
        assert!(
            diagnostic.contains(span) && diagnostic.contains(message),
            "{source}: {diagnostic}"
        );
    }

    let dir = TempDir::with_script(
        "puncta-legacy",
        "main.flx",
        "id(x:array[z;]):array[z;] := x;\n!^{ ! print ,. id (form [] [2z]); };\n",
    );
    let old = script_output(dir.path(), [HISTORICAL], "main.flx");
    assert!(old.status.success(), "{old:?}");
    assert_eq!(old.stdout, b"[2]\n");
}

#[test]
fn imported_source_cannot_bypass_canonical_mode() {
    let dir = TempDir::with_script(
        "puncta-import",
        "main.flx",
        "<< \"./lib.flx\" : lib\n!^ =>\n    ! print lib.value\n",
    );
    dir.write("lib.flx", ">> (value)\nvalue:z := { 11z }\n");
    let strict = script_output(dir.path(), [CANONICAL, "check"], "main.flx");
    assert!(!strict.status.success());
    assert!(
        text(&strict.stderr).contains("lib.flx:2:12: legacy computational braces"),
        "{strict:?}"
    );
    let old = script_output(dir.path(), [HISTORICAL], "main.flx");
    assert!(old.status.success(), "{old:?}");
    assert_eq!(old.stdout, b"11\n");
}

#[test]
fn canonical_repl_reports_authored_locations_and_keeps_admitted_fragments() {
    let mut cmd = flux();
    cmd.arg(CANONICAL);
    let transcript = b"good := 7z\nbad := { 8z }\n:view good\n:quit\n";
    let output = piped_output(&mut cmd, transcript);
    assert!(output.status.success(), "{output:?}");
    assert!(
        text(&output.stderr).contains("<repl>:1:8: legacy computational braces"),
        "{output:?}"
    );
    assert!(text(&output.stdout).contains("7 : z"), "{output:?}");
}

#[test]
fn historical_metadata_classifies_only_author_written_computational_braces() {
    let source = r#"t :: { value:z; };
row := .{ value := 4z };
subject := ?1 5z;
name := "{ literal ; }";
kept := ?= subject { ?0 : 0z; ?1 n : n; };
body := { 2z };
nested := =>
    1z
late := ! { () };
"#;
    let prog = parse_with_layout_and_syntax(source, SyntaxPolicy::Historical).unwrap();
    let openers = prog
        .legacy_scopes()
        .iter()
        .map(|site| (&source[site.opener.clone()], site.replacement))
        .collect::<Vec<_>>();
    assert_eq!(openers, vec![("{", "=>"), ("{", "=>"), ("! {", "! =>")]);
}

#[test]
fn historical_identity_adjacent_to_scope_gets_targeted_grouping_diagnostic() {
    let source = "use(f:z->z,x:z):z := @ f x\nv := use . =>\n    nine := 9z\n    nine\n!^ =>\n    ! print v\n";
    let dir = TempDir::with_script("puncta-dot", "main.flx", source);
    let old = script_output(dir.path(), [HISTORICAL, "check"], "main.flx");
    assert!(!old.status.success());
    let err = text(&old.stderr);
    assert!(
        err.contains("main.flx:2:10:") && err.contains("write `(.) =>`"),
        "{err}"
    );
    dir.write("main.flx", source.replace("use . =>", "use (.) =>"));
    for syntax in [HISTORICAL, CANONICAL] {
        let grouped = script_output(dir.path(), [syntax, "run-hir"], "main.flx");
        assert!(grouped.status.success(), "{grouped:?}");
        assert_eq!(grouped.stdout, b"9\n");
    }

    let reference = source.replace("use . =>", "use &. =>");
    dir.write("main.flx", &reference);
    let old = script_output(dir.path(), [HISTORICAL, "check"], "main.flx");
    assert!(!old.status.success());
    let err = text(&old.stderr);
    assert!(
        err.contains("main.flx:2:10:") && err.contains("write `(&.) =>`"),
        "{err}"
    );
    dir.write("main.flx", reference.replace("use &. =>", "use (&.) =>"));
    let grouped = script_output(dir.path(), [CANONICAL, "run-hir"], "main.flx");
    assert!(grouped.status.success(), "{grouped:?}");
    assert_eq!(grouped.stdout, b"9\n");
}
