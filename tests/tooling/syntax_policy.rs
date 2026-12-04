use crate::support::{canonical_flux, piped_output, TempDir};
use flux_lang::{
    check_path, check_source, format_path, format_source, interface_path, modules, parser,
    run_path, run_path_with_options, run_source, run_source_with_options,
    semantic::{prepare_modules, Mode},
    RuntimeOptions,
};

const CANONICAL: &str = "add : z -> z -> z => + $1 $2\n!^ =>\n    ! print add 20z 22z\n    ()\n";
const HISTORICAL: &str = "n := 42z;\n!^{ ! print n; };\n";

#[test]
fn source_entry_points_default_to_the_same_canonical_admission() {
    assert!(parser::parse(CANONICAL).is_ok());
    assert!(parser::parse_with_layout(CANONICAL).is_ok());
    assert!(check_source(CANONICAL).is_ok());
    assert_eq!(run_source(CANONICAL).unwrap().stdout, "42\n");
    assert!(format_source(CANONICAL).is_ok());

    let semicolon = HISTORICAL.find(';').unwrap();
    let options = RuntimeOptions {
        optimize: false,
        ..Default::default()
    };
    for error in [
        parser::parse(HISTORICAL).unwrap_err(),
        parser::parse_with_layout(HISTORICAL).unwrap_err(),
        parser::parse_module(HISTORICAL, 0, None, &[]).unwrap_err(),
        parser::discover_imports(HISTORICAL, 0).unwrap_err(),
        check_source(HISTORICAL).unwrap_err(),
        run_source(HISTORICAL).unwrap_err(),
        run_source_with_options(HISTORICAL, options).unwrap_err(),
        format_source(HISTORICAL).unwrap_err(),
    ] {
        assert_eq!(error.start, semicolon, "{error}");
        assert!(error.message.contains("reserved in Ordo"), "{error}");
    }

    assert!(parser::parse_type_annotation("array[z | 2]").is_ok());
    assert!(parser::parse_type_annotation("array[z; 2]").is_err());
}

#[test]
fn canonical_admission_applies_to_the_entire_graph_and_virtual_fragments() {
    let fixture = TempDir::with_script(
        "flux-syntax-graph",
        "main.flx",
        "<< \"dep.flx\" : d\n>> (result)\nresult:z := d.answer\n!^ =>\n    ! print result\n",
    );
    let root = fixture.join("main.flx");
    let declaration = ">> (answer);\nanswer:z := 42z;\n";
    fixture.write("dep.flx", declaration);
    let text = std::fs::read_to_string(&root).unwrap();
    let parts = [(root.clone(), text.clone())];
    let options = RuntimeOptions::default();
    let expected_diagnostic = check_path(&root).unwrap_err().diagnostic();
    assert!(
        expected_diagnostic.contains("dep.flx:1:"),
        "{expected_diagnostic}"
    );
    assert!(
        expected_diagnostic.contains("reserved in Ordo"),
        "{expected_diagnostic}"
    );
    for error in [
        run_path(&root).unwrap_err(),
        run_path_with_options(&root, options).unwrap_err(),
        interface_path(&root).unwrap_err(),
        format_path(&root).unwrap_err(),
    ] {
        assert_eq!(error.diagnostic(), expected_diagnostic);
    }
    for error in [
        modules::load(&root).unwrap_err(),
        modules::load_virtual(&root, &text).unwrap_err(),
        modules::load_virtual_parts(&root, &parts).unwrap_err(),
        modules::load_repl_parts(&root, &parts).unwrap_err(),
    ] {
        assert_eq!(error.diagnostic(), expected_diagnostic);
    }

    let cli = canonical_flux()
        .args(["check"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(!cli.status.success());
    assert_eq!(
        String::from_utf8(cli.stderr).unwrap().trim_end(),
        expected_diagnostic
    );

    fixture.write("dep.flx", ">> (answer)\nanswer:z := 42z\n");
    let public = interface_path(&root).unwrap();
    assert_eq!(public.exports[0].member.name, "result");
    assert_eq!(run_path(&root).unwrap().stdout, "42\n");
}

#[test]
fn canonical_cli_embedding_and_repl_agree_on_source() {
    let fixture = TempDir::with_script("flux-syntax-parity", "main.flx", CANONICAL);
    let root = fixture.join("main.flx");
    let checked = check_path(&root).unwrap();
    let prepared = prepare_modules(&checked.program, Mode::Script, &checked.module_inputs).unwrap();
    let hir = prepared.hir();
    flux_lang::hir::validate(hir).unwrap();
    assert_eq!(run_path(&root).unwrap().stdout, "42\n");
    assert_eq!(
        format_path(&root).unwrap(),
        format_source(CANONICAL).unwrap()
    );
    let cli = |mode: Option<&str>| canonical_flux().args(mode).arg(&root).output().unwrap();
    let check = cli(Some("check"));
    assert!(
        check.status.success() && check.stdout.is_empty() && check.stderr.is_empty(),
        "{check:?}"
    );
    for mode in [None, Some("run-hir")] {
        let run = cli(mode);
        assert!(
            run.status.success() && run.stderr.is_empty(),
            "{mode:?}: {run:?}"
        );
        assert_eq!(run.stdout, b"42\n", "{mode:?}");
    }
    let dump = cli(Some("hir"));
    assert!(dump.status.success() && dump.stderr.is_empty(), "{dump:?}");
    // HIR debug prints unordered constructor maps; compare the complete line
    // multiset without requiring the OS to assign the maps the same seed.
    let lines = |dump: &str| {
        let mut lines: Vec<_> = dump.lines().map(str::to_owned).collect();
        lines.sort_unstable();
        lines
    };
    assert_eq!(
        lines(&String::from_utf8(dump.stdout).unwrap()),
        lines(&format!("{hir:#?}"))
    );
    let repl = piped_output(
        &mut canonical_flux(),
        b"add : z -> z -> z => + $1 $2\n:type add 20z 22z\nadd 20z 22z\nrejected := 0z;\n:quit\n",
    );
    assert!(repl.status.success(), "{repl:?}");
    assert_eq!(repl.stdout, b"z\n42 : z\n");
    assert!(String::from_utf8(repl.stderr)
        .unwrap()
        .contains("reserved in Ordo"));
    let compatible = canonical_flux()
        .arg("--historical-syntax")
        .output()
        .unwrap();
    assert!(
        !compatible.status.success() && compatible.stdout.is_empty(),
        "{compatible:?}"
    );
    assert!(
        String::from_utf8_lossy(&compatible.stderr).contains("historical execution was retired")
    );
}

/// Ordinary language fixtures execute once in process. Keep route agreement
/// here for ordered input effects and independent HIR admission.
#[test]
fn source_hir_and_cli_preserve_ordered_input_effects() {
    const SOURCE: &str = r#"<< "io"
!^ =>
    ! print "before"
    left := ^? ! io.readln
    right := ^? ! io.readln
    ! print (left, right)
    ! print "after"
"#;
    const INPUT: &[u8] = b"alpha\nbeta\n";
    const EXPECTED: &[u8] = b"before\n(?1 alpha, ?1 beta)\nafter\n";
    let parsed = parser::parse(SOURCE).unwrap();
    let prepared = flux_lang::semantic::prepare(&parsed, Mode::Script).unwrap();
    let mut embedded = Vec::new();
    let result = prepared
        .run_with_host(
            &mut flux_lang::FsInput,
            &mut std::io::Cursor::new(INPUT),
            &[],
            &mut embedded,
        )
        .unwrap();
    assert_eq!(result.status, 0);
    assert_eq!(embedded, EXPECTED);
    let mut independent = Vec::new();
    let result = flux_lang::hir_eval::run_with_host(
        prepared.hir(),
        &mut flux_lang::FsInput,
        &mut std::io::Cursor::new(INPUT),
        &[],
        &mut independent,
    )
    .unwrap();
    assert_eq!(result.status, 0);
    assert_eq!(independent, EXPECTED);

    let fixture = TempDir::with_script("flux-route-input", "main.flx", SOURCE);
    let checked = canonical_flux()
        .current_dir(fixture.path())
        .args(["check", "main.flx"])
        .output()
        .unwrap();
    assert!(
        checked.status.success() && checked.stderr.is_empty(),
        "{checked:?}"
    );
    assert!(checked.stdout.is_empty(), "admission executed effects");
    for mode in [None, Some("run-hir")] {
        let output = piped_output(
            canonical_flux()
                .current_dir(fixture.path())
                .args(mode)
                .arg("main.flx"),
            INPUT,
        );
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{mode:?}: {output:?}"
        );
        assert_eq!(output.stdout, EXPECTED, "{mode:?}");
    }
}

#[test]
fn redundant_canonical_cli_flag_has_been_removed() {
    let fixture = TempDir::with_script("flux-retired-canonical-flag", "main.flx", CANONICAL);
    let root = fixture.join("main.flx");
    let plain = canonical_flux()
        .args(["check"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(plain.status.success(), "{plain:?}");
    let retired = canonical_flux()
        .args(["--canonical-syntax", "check"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(
        !retired.status.success() && retired.stdout.is_empty(),
        "{retired:?}"
    );
    assert!(String::from_utf8_lossy(&retired.stderr).contains("usage: flux"));
}

#[test]
fn canonical_type_errors_keep_the_same_span_in_cli_embedding_and_repl() {
    const BAD: &str = "bad := + 1z \"text\"\n";
    let fixture = TempDir::with_script("flux-syntax-diagnostics", "main.flx", BAD);
    let root = fixture.join("main.flx");
    let error = check_source(BAD).unwrap_err();
    assert_eq!(error.start, BAD.find('+').unwrap());
    assert!(error.message.contains("cannot unify z with s"), "{error}");

    let path_diagnostic = check_path(&root).unwrap_err().diagnostic();
    // File admission qualifies this root binding as main.bad. Source admission
    // has no owning module; every other span, category and detail must agree.
    let source_diagnostic = error.diagnostic(&root.display().to_string(), BAD);
    assert!(error.message.starts_with("E0200: bad: "), "{error:?}");
    let qualified_diagnostic = source_diagnostic.replacen("E0200: bad: ", "E0200: main.bad: ", 1);
    assert_eq!(path_diagnostic, qualified_diagnostic);
    let checked = canonical_flux().arg("check").arg(&root).output().unwrap();
    assert_eq!(checked.status.code(), Some(1));
    assert!(
        checked.stdout.is_empty(),
        "admission executed effects: {checked:?}"
    );
    assert_eq!(
        String::from_utf8(checked.stderr).unwrap().trim_end(),
        path_diagnostic
    );

    let repl = piped_output(&mut canonical_flux(), format!("{BAD}:quit\n").as_bytes());
    assert!(repl.stdout.is_empty(), "{repl:?}");
    let diagnostic = String::from_utf8(repl.stderr).unwrap();
    for expected in [":1:8:", "E0200", "cannot unify z with s", BAD.trim_end()] {
        assert!(path_diagnostic.contains(expected), "{path_diagnostic}");
        assert!(diagnostic.contains(expected), "{diagnostic}");
    }
}

#[test]
fn syntax_and_type_rejections_match_source_diagnostics_without_prior_effects() {
    for (source, hint) in [
        (
            "!^ =>\n    ! print \"must not execute\"\n    broken := + 1z\n",
            "missing operand",
        ),
        (
            "!^ =>\n    ! print \"must not execute\"\n    broken := + 1z \"text\"\n",
            "cannot unify",
        ),
    ] {
        let error = check_source(source).unwrap_err();
        assert!(error.message.contains(hint), "{error:?}");
        let fixture = TempDir::with_script("flux-source-rejection", "main.flx", source);
        let root = fixture.join("main.flx");
        let expected = error.diagnostic(&root.display().to_string(), source);
        assert_eq!(check_path(&root).unwrap_err().diagnostic(), expected);
        let checked = canonical_flux().arg("check").arg(&root).output().unwrap();
        assert_eq!(checked.status.code(), Some(1), "{checked:?}");
        assert!(
            checked.stdout.is_empty(),
            "admission executed effects: {checked:?}"
        );
        assert_eq!(
            String::from_utf8(checked.stderr).unwrap().trim_end(),
            expected
        );
    }
}

#[test]
fn formatting_preserves_attached_type_suffixes_without_joining_division() {
    let source = r#"box[~m/1, ~a] ::
    value : ~m[~a]
keep(x: array[z | ~frame... 2]): array[z | ~frame... 2] := x
half(x:z):q := / 1z x
"#;
    let formatted = format_source(source).unwrap();
    assert!(formatted.contains("box[~m/1, ~a]"), "{formatted}");
    assert!(formatted.contains("~frame... 2"), "{formatted}");
    assert!(formatted.contains("/ 1z x"), "{formatted}");
    assert!(check_source(&formatted).is_ok());
    assert_eq!(format_source(&formatted).unwrap(), formatted);
}

#[test]
fn comprehension_semicolons_roundtrip_without_reviving_statement_delimiters() {
    let src = r#"xs := [1z 2z 3z]
--- Keep this semicolon; it is comment text.
literal := "[. ; xs]"
items := [[* . .; .] ; [[2z] [3z]]]
"#;
    let canonical = format_source(src).unwrap();
    assert!(canonical.contains("[[* . . ; .] ;"), "{canonical}");
    assert!(
        canonical.contains("--- Keep this semicolon; it is comment text."),
        "{canonical}"
    );
    assert!(canonical.contains(r#""[. ; xs]""#), "{canonical}");
    assert_eq!(format_source(&canonical).unwrap(), canonical);
    assert!(check_source(&canonical).is_ok());

    // The same punctuation outside a comprehension is still historical.
    for historical in [
        "x := 1z;\n",
        "x := .{ a := 1z; b := 2z }\n",
        "id(x: array[z; 2]): array[z; 2] := x\n",
    ] {
        assert!(check_source(historical).is_err(), "{historical}");
    }
}

#[test]
fn comprehension_qualifiers_preserve_offside_and_nested_delimiters_when_formatted() {
    let source = r#"xs := [1z 2z 3z]
xss := [[1z] [2z 3z]]
result :=
    before := [
        (.1, .2) ; *: xs xs,
        --- Retain this comment across formatting.
        < .1 .2 ; > .2 2z,
        < .1 3z
    ]
    after := [[* . . ; .] ; xss]
    (before, after)
!^ =>
    ! print result
"#;
    let before = run_source(source).unwrap().stdout;
    let formatted = format_source(source).unwrap();
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    assert!(formatted.contains("--- Retain this comment across formatting."));
    assert_eq!(run_source(&formatted).unwrap().stdout, before);
    assert_eq!(before, "([(1, 3) (2, 3)], [[1] [4 9]])\n");
}

#[test]
fn collection_comprehension_formatter_preserves_literal_and_stage_punctuation() {
    let source = r##"xs := [1z 2z]
table := #[(.,* . .);xs]
dict := #{ . : * . .;xs }
raw := #"#{ . : . ; xs }"#
!^ =>
    ! print (:# table)
    ! print dict
    ! print raw
"##;
    let formatted = format_source(source).unwrap();
    assert!(formatted.contains("#[(., * . .) ; xs]"), "{formatted}");
    assert!(formatted.contains("* . . ; xs"), "{formatted}");
    assert!(
        formatted.contains(r##"#"#{ . : . ; xs }"#"##),
        "{formatted}"
    );
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    assert_eq!(
        run_source(&formatted).unwrap().stdout,
        run_source(source).unwrap().stdout
    );
}

#[test]
fn dictionary_stage_punctuation_does_not_reinterpret_historical_literals() {
    let source = r#"items := #{1z : 2z; 3z : 4z}
!^ =>
    ! print items
"#;
    assert!(check_source(source).is_err());
    assert_eq!(
        run_source(&source.replace("; 3z", ", 3z")).unwrap().stdout,
        "#{1 : 2; 3 : 4}\n"
    );
    let stage = "items := #{. : * . . ; [2z 3z]}\n";
    assert!(check_source(stage).is_ok());
}

#[test]
fn dictionary_comprehension_checks_duplicate_before_corresponding_value() {
    for source in [
        "bad := #{ 0z : / 1z . ; [1z 0z] }\n",
        "bad := #{ 0z : / 1z x ; x: [1z 0z] }\n",
    ] {
        let err = run_source(source).unwrap_err();
        assert!(err.message.contains("duplicate"), "{err}");
        assert!(!err.message.contains("zero"), "{err}");
    }
}
