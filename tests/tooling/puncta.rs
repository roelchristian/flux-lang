//! Ordo's syntax policy concerns authored syntax, not the checked execution path.
use crate::support::{
    configure_execution, flux, piped_output, script_command, script_output, TempDir,
};

const CANONICAL: &str = "--canonical-syntax";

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
fn authored_retired_forms_get_precise_diagnostics_and_can_be_converted_explicitly() {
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
    let converted = script_output(dir.path(), ["migrate", "--to", "0.41"], "main.flx");
    assert!(converted.status.success(), "{converted:?}");
    dir.write("canonical.flx", converted.stdout);
    let current = script_output(dir.path(), ["run-hir"], "canonical.flx");
    assert!(current.status.success(), "{current:?}");
    assert_eq!(current.stdout, b"[2]\n");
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
    let converted = script_output(dir.path(), ["migrate", "--to", "0.41"], "lib.flx");
    assert!(converted.status.success(), "{converted:?}");
    assert_eq!(
        std::fs::read_to_string(dir.join("lib.flx")).unwrap(),
        ">> (value)\nvalue:z := { 11z }\n"
    );
    dir.write("lib.flx", converted.stdout);
    let current = script_output(dir.path(), ["run-hir"], "main.flx");
    assert!(current.status.success(), "{current:?}");
    assert_eq!(current.stdout, b"11\n");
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
fn migration_changes_only_author_written_computational_braces() {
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
    let dir = TempDir::with_script("puncta-openers", "main.flx", source);
    let converted = script_output(dir.path(), ["migrate", "--to", "0.41"], "main.flx");
    assert!(converted.status.success(), "{converted:?}");
    let current = text(&converted.stdout);
    for expected in [
        "t :: { value:z",
        "row := .{ value := 4z",
        "{ literal ; }",
        "?= subject =>",
        "body := (=>",
        "nested := =>",
        "late := (! =>",
    ] {
        assert!(current.contains(expected), "{expected:?}: {current}");
    }
}

#[test]
fn historical_identity_adjacent_to_scope_gets_targeted_grouping_diagnostic() {
    let source = "use(f:z->z,x:z):z := @ f x\nv := use . =>\n    nine := 9z\n    nine\n!^ =>\n    ! print v\n";
    let dir = TempDir::with_script("puncta-dot", "main.flx", source);
    let old = script_output(dir.path(), ["migrate", "--to", "0.41"], "main.flx");
    assert!(!old.status.success());
    let err = text(&old.stderr);
    assert!(
        err.contains("main.flx:2:10:") && err.contains("write `(.) =>`"),
        "{err}"
    );
    dir.write("main.flx", source.replace("use . =>", "use (.) =>"));
    let grouped = script_output(dir.path(), [CANONICAL, "run-hir"], "main.flx");
    assert!(grouped.status.success(), "{grouped:?}");
    assert_eq!(grouped.stdout, b"9\n");

    let reference = source.replace("use . =>", "use &. =>");
    dir.write("main.flx", &reference);
    let old = script_output(dir.path(), ["migrate", "--to", "0.41"], "main.flx");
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

#[test]
fn canonical_mode_rejects_only_legacy_builtin_occurrences_with_authored_spans() {
    for (source, authored, replacement) in [
        ("x := ^ 2z 3n\n", "^", "**"),
        ("s: z -> r := &^/\n", "^/", "math.sqrt"),
        ("x := &: [1z] [2z]\n", "&:", "*."),
        ("x := take 1n [1z 2z]\n", "take", "[:"),
        ("x := drop 1n [1z 2z]\n", "drop", ":]"),
        ("x := slice 1n 1n [1z 2z]\n", "slice", "sect"),
        ("x := flat [[1z] [2z]]\n", "flat", ",."),
        ("x := tr [[1z] [2z]]\n", "tr", "|:"),
        ("x: [z] -> [z] := &(take 1n .)\n", "take", "[:"),
        ("x/1 : z -> z => ^ . 3n\n", "^", "**"),
        ("x: z -> z := & @* + slice .\n", "slice", "sect"),
    ] {
        let error = flux_lang::parser::parse_with_syntax(
            source,
            flux_lang::parser::SyntaxPolicy::Canonical,
        )
        .unwrap_err();
        assert_eq!(error.start, source.find(authored).unwrap());
        assert!(
            error
                .message
                .contains(&format!("legacy builtin `{authored}`"))
                && error.message.contains(&format!("write `{replacement}`")),
            "{source:?}: {error:?}"
        );
    }
}

#[test]
fn canonical_mode_keeps_lexical_shadows_qualified_library_and_typed_caret() {
    let dir = TempDir::with_script(
        "flux-ordo-shadows",
        "main.flx",
        concat!(
            "<< \"./calls.flx\" : external\n",
            "<< \"stream\"\n",
            "take(x: z): z := + x 1z\n",
            "top => take .\n",
            "saved := &take\n",
            "local := =>\n",
            "    slice(x: z): z := * x 2z\n",
            "    through := &(slice .)\n",
            "    @ through 7z\n",
            "status: z^s := ^1 9z\n",
            "lazy := stream.take 1n (stream.from [4z 5z])\n",
            "!^ =>\n",
            "    ! print (top 4z, @ saved 5z, local, external.flat 6z, status, stream.collect lazy)\n",
        ),
    );
    dir.write("calls.flx", ">> (flat)\nflat(x: z): z := - x 1z\n");
    let output = script_output(dir.path(), ["--canonical-syntax", "run-hir"], "main.flx");
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "(5, 6, 14, 5, ok 9, [4])\n");
}

#[test]
fn canonical_mode_retires_hooks_but_keeps_explicit_forks() {
    for source in [
        "f => @? + .\n",
        "f: z -> z := &(@? + .)\n",
        "f: z -> z := & @? + .\n",
    ] {
        let error = flux_lang::parser::parse_with_syntax(
            source,
            flux_lang::parser::SyntaxPolicy::Canonical,
        )
        .unwrap_err();
        assert_eq!(error.start, source.find("@?").unwrap());
        assert!(error.message.contains("legacy tacit hook"));
    }
    let dir = TempDir::with_script(
        "flux-ordo-forks",
        "main.flx",
        "f: z -> z := &(@* + . .)\n!^ =>\n    ! print @ f 3z\n",
    );
    let output = script_output(dir.path(), ["--canonical-syntax", "run-hir"], "main.flx");
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "6\n");
}
