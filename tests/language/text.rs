//! Text literals, interpolation, formatting functions, concatenation and Unicode.
//! Resource fixtures retain CLI policy equivalence; ordinary semantics run in process.
use super::fixture::{canonical_execution_matrix, rejects_canonical, Fixture};
use crate::support::{canonical_flux, script_output, TempDir};
use flux_lang::{documentation_comments, format_source, lexer, parser};
use std::process::Output;

fn budgeted_executions(source: &str, limits: &[(&str, &str)], expect: impl FnMut(Output)) {
    let fixture = Fixture::new(source);
    let checked = fixture.cli("check", "");
    assert!(checked.status.success(), "{checked:?}");
    canonical_execution_matrix(&fixture, limits, expect);
}

// Formatting functions.
#[test]
fn format_literals_have_normal_curried_function_values() {
    Fixture::canonical(
        r#"
label := &"Hello, {:s}!"
contextual : z -> s := &"value {}"
tag/2 := &"{:s}: {:z}"
!^ =>
    ! print @ label "Ada"
    ! print @@ &"{:s}/{}" ("left", 9z)
    ! print @@ &"{2:s}, {1:s}; {1}" ("Ada", "Turing")
    ! print @ contextual 42z
    ! print tag "answer" 42z
    ! print @ ( @. &"Total: {:z}" &+/ ) [1z 2z 3z]
"#,
    )
    .accepts(
        "",
        "Hello, Ada!\nleft/9\nTuring, Ada; Ada\nvalue 42\nanswer: 42\nTotal: 6\n",
    );
}

#[test]
fn formatting_functions_work_as_ordinary_and_tacit_callbacks() {
    Fixture::canonical(
        r#"
greet => @: &"Hello, {:s}!"
!^ =>
    ! print @: &"number {:z}" [1z 2z]
    ! print greet ["Anna" "Marcus"]
    ! print $"nested {@ &"{:z}" 7z}"
"#,
    )
    .accepts(
        "",
        "[number 1 number 2]\n[Hello, Anna! Hello, Marcus!]\nnested 7\n",
    );
}

#[test]
fn formatting_rejects_invalid_numbering_and_unrenderable_annotations() {
    for (lit, message) in [
        ("\"text only\"", "requires a hole"),
        ("\"{} {1}\"", "cannot mix anonymous and indexed"),
        ("\"{0:s}\"", "format argument index"),
        ("\"{65:s}\"", "format argument index"),
        ("\"{2:s}\"", "missing argument 1"),
        ("\"{1:s} {1:z}\"", "conflicting types"),
        ("\"{:?z}\"", "must name a scalar type"),
        ("\"{oops}\"", "expected a decimal format index"),
        ("\"{} balanced {{}} \"", "no concrete scalar type"),
    ] {
        rejects_canonical(&format!("f := &{lit}\n"), &[message]);
    }
}

#[test]
fn bounded_format_options_support_type_context_and_unicode_scalar_width() {
    Fixture::canonical(
        r#"
!^ =>
    ! print @ &"|{:s:^6.2}|" "e\u{0301}é"
    ! print @ &"|{:r:>9.2}|" 1.125r
    ! print @ &"|{:<4}|" 'é'
    ! print @ &"{1:s:<4}/{1:>4}" "xy"
"#,
    )
    .accepts("", "|  é  |\n|     1.12|\n|é   |\nxy  /  xy\n");
}

#[test]
fn malformed_format_options_and_unsupported_precision_are_rejected() {
    for (hole, diagnostic) in [
        ("{:s:>4097}", "format width"),
        ("{:s:.1025}", "format precision"),
        ("{:s:>}", "requires a decimal width"),
        ("{:q:.2}", "precision expects s or r"),
    ] {
        rejects_canonical(&format!("f := &\"{hole}\"\n"), &[diagnostic]);
    }
}

// Interpolation.
#[test]
fn textual_parts_are_literal_and_fields_use_ordinary_pure_expressions() {
    Fixture::canonical(
        r##"
name := "Flux"
xs := [1z 2z 3z]
customer := .{ name := "Ada" }
!^ =>
    ! print $"{name} version {45n}"
    ! print $"Total: {+/ xs}; customer: {.name customer}"
    ! print $"{{name}}: {"}"}; escaped \u{7b}x\u{7d}"
    ! print "{name}"
    ! print $"raw: {#"inside } and a " quote"#}"
    ! print $""
"##,
    )
    .accepts(
        "",
        "Flux version 45\nTotal: 6; customer: Ada\n{name}: }; escaped {x}\n{name}\nraw: inside } and a \" quote\n\n",
    );
}

#[test]
fn multiline_is_opaque_to_layout_and_preserves_indented_content() {
    Fixture::canonical(
        r#"
label(x: z) := $"""
    SELECT {x}
           -- this is data, not a comment =>
    {$"nested: {+ x 1z}"}
    """
!^ =>
    ! print label 41z
    ! print "after"
"#,
    )
    .accepts(
        "",
        "SELECT 41\n       -- this is data, not a comment =>\nnested: 42\nafter\n",
    );
}

#[test]
fn multiline_fields_accept_local_pure_blocks_and_stay_opaque_to_the_formatter() {
    let source = r#"
!^ =>
    ! print $"""
        total: {=>
            value := 5z
            + value 1z
        }
        """
    ! print $"{{OK}}"
"#;
    let format = |text| flux_lang::format_source(text).unwrap();
    let formatted = format(source);
    assert_eq!(format(&formatted), formatted);
    for text in [source, &formatted] {
        Fixture::canonical(text).accepts("", "total: 6\n{OK}\n");
    }
}

#[test]
fn fields_share_ordinary_lexical_scope_including_pipeline_placeholders() {
    Fixture::canonical(
        r#"
describe(x: z) := | =>
    + x 1z
    $"pipeline: {$}"
!^ =>
    ! print describe 9z
"#,
    )
    .accepts("", "pipeline: 10\n");
}

#[test]
fn templates_do_not_execute_effects_or_render_aggregate_values() {
    for source in [
        r#"!^ =>
    ! print $"bad: {[1z]}"
"#,
        r#"!^ =>
    ! print $"bad: {?1 1z}"
"#,
        r#"!^ =>
    ! print $"bad: {&+}"
"#,
        r#"!^ =>
    act := ! =>
        1z
    ! print $"bad: {act}"
"#,
    ] {
        rejects_canonical(source, &["text hole expects a scalar"]);
    }
    rejects_canonical(
        r#"!^ =>
    ! print $"bad: {! print "no"}"
"#,
        &["action execution is only legal"],
    );
}

#[test]
fn malformed_fields_and_byte_spans_are_not_hidden_by_opaque_tokens() {
    for (source, diagnostic) in [
        (r#"x := $"{}""#, "empty interpolation field"),
        (r#"x := $"{1z 2z}""#, "exactly one expression"),
        (r#"x := $"unmatched }""#, "unmatched"),
        ("x := $\"a {1z\"\n", "unterminated interpolation field"),
        (r#"x := $"{1z"#, "unterminated interpolation field"),
        ("x := $\"\"\"\n x\n  \"\"\"\n", "underindented"),
    ] {
        rejects_canonical(source, &[diagnostic]);
    }
    let source = "x := $\"é {not_found}\"\n";
    let error = parser::parse(source).unwrap_err();
    assert_eq!(error.start, source.find("not_found").unwrap());
}

#[test]
fn opener_adjacency_uses_the_default_canonical_lexer() {
    let source = r#"$"literal""#;
    assert_eq!(lexer::lex(source).unwrap().len(), 1);
    assert_eq!(lexer::lex(r#"$ "literal""#).unwrap().len(), 2);
    assert!(parser::needs_continuation("x := $\"\"\"\n    SELECT"));
}

// Literals and formatter preservation.
#[test]
fn raw_hashes_match_exactly_and_leave_slashes_alone() {
    Fixture::canonical(
        r####"
nothing := #""#
pat := #"\d{4}-\d{2}-\d{2}"#
raw => ##"Japanese 日本語 with "# and "### inside."##
!^ =>
    ! print (# "abc", # nothing)
    ! print pat
    ! print raw ()
    ! print (# ["""a"], # [#"a"#])
"####,
    )
    .accepts(
        "",
        "(3, 0)\n\\d{4}-\\d{2}-\\d{2}\nJapanese 日本語 with \"# and \"### inside.\n(2, 1)\n",
    );
}

#[test]
fn multiline_literal_margins_are_opaque_across_compilation_and_formatting() {
    let source = concat!(
        "--- actual docs\r\n",
        "title  :=  \"\"\"\r\n",
        "    SELECT Καλημέρα  \r\n",
        "      --- not documentation\r\n",
        "\r\n",
        "      FROM data;\r\n",
        "    \"\"\"\r\n",
        "    \r\n",
        "!^ =>\r\n",
        "    ! print title\r\n",
        "    ! print (#\"\"\"\r\n",
        "        raw\\n [{=>;}\r\n",
        "        \"\"\"#, \"\"\"\r\n",
        "        cooked\\ntext\r\n",
        "        \"\"\")\r\n",
        "    ! print \"done\"\r\n",
    );
    let expected = concat!(
        "SELECT Καλημέρα  \r\n",
        "  --- not documentation\r\n",
        "\r\n",
        "  FROM data;\n",
        "(raw\\n [{=>;}, cooked\ntext)\n",
        "done\n",
    );
    Fixture::canonical(source).accepts("", expected);
    let format = |s| format_source(s).unwrap();
    let formatted = format(source);
    assert!(formatted.contains("SELECT Καλημέρα  \r\n"));
    assert_eq!(format(&formatted), formatted);
    let comments = documentation_comments(&formatted).unwrap();
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].text, "actual docs");
    Fixture::canonical(&formatted).accepts("", expected);
}

#[test]
fn multiline_delimiters_and_indent_diagnose_the_authored_failure() {
    for (source, expected) in [
        ("x := \"\"\"\n    line\n      \"\"\"\n", "underindented"),
        (
            "x := #\"\"\"\n    line\n    \"\"\"##\n",
            "unterminated multiline",
        ),
        ("x := #\"early\"\n", "separate cardinality"),
        ("x := #\"a\u{2067}b\"#\n", "bidirectional control"),
        ("<< \"\"\"\n    arr\n    \"\"\"\n", "quoted module path"),
    ] {
        let fixture = TempDir::with_script("flux-textus-bad-literals", "main.flx", source);
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(["check", "main.flx"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(expected),
            "{error}"
        );
    }
}

// Concatenation and resource admission.
#[test]
fn string_monoid_uses_checked_callables_and_an_empty_string_identity() {
    let source = r#"plain : s := + (+ "hello" " world") (+/ [])
empty : [s] := []
zero : s := +/ []
add : s -> s -> s := &+
join : [s] -> s := &+/
left := @ add "re"
append : s -> s => + . "!"
concat : [s] -> s => +/
join2 : [s] -> ?s := &(@/ +)
reals : [r] := [1e16r 1r -1e16r]
!^ =>
    ! print plain
    ! print (zero, +/ empty, @@ add ("a", "b"), @ left "ference")
    ! print (@ join ["x" "" "y"], concat ["y" "z"], append "ok")
    ! print (@ join2 ["L" "R"], @[] 2n &+/ ["a" "b" "c"])
    ! print (# (+ "\u{E9}" "e\u{301}"), == (+ "" "\u{E9}") "e\u{301}")
    ! print (+ 2n 4n, +/ [3z 4z], +/ reals)
"#;
    Fixture::canonical(source).accepts(
        "",
        "hello world\n(, , ab, reference)\n(xy, yz, ok!)\n(?1 LR, [ab bc])\n(3, 0b)\n(6, 7, 0)\n",
    );
}

#[test]
fn strings_do_not_coerce_or_lift_pointwise() {
    for rejected in [
        r#"+ 1z "x""#,
        r#"+ 'a' "b""#,
        r#"+ ["a"] ["b"]"#,
        r#"+ ["a"] "b""#,
        r#"+ (#* [1n] ["a"]) "b""#,
        r#"+/ (#* [1n] ["a"])"#,
        r#"+/ ["a" 1z]"#,
        r#"*/ ["a" "b"]"#,
    ] {
        let fixture = Fixture::new(&format!("bad := {rejected}\n"));
        let checked = script_output(fixture.path(), ["check"], "main.flx");
        let stderr = String::from_utf8_lossy(&checked.stderr);
        assert!(
            !checked.status.success() && stderr.contains("E0200"),
            "{rejected}: {stderr}"
        );
    }
}

#[test]
fn output_cap_and_live_memory_are_admitted_before_concatenation() {
    let long = "x".repeat(1024);
    let large = format!(
        r#"piece := "{long}"
each(i: z): s := piece
parts := @: &each (.. 1z 9000z)
!^ =>
    ! print "before"
    ! print # (+/ parts)
"#
    );
    let small = format!(
        r#"piece := "{long}"
!^ =>
    ! print "before"
    ! print # (+ piece piece)
"#
    );
    for (source, caps, reason) in [
        (
            &large,
            vec![],
            "concatenation result exceeds the text limit",
        ),
        (
            &small,
            vec![("FLUX_MAX_MEMORY", "3000")],
            "tracked runtime memory limit",
        ),
        (
            &small,
            vec![("FLUX_MAX_WORK", "30")],
            "execution limit exhausted",
        ),
    ] {
        budgeted_executions(source, &caps, |out| {
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success() && stderr.contains(reason), "{stderr}");
            assert_eq!(out.stdout, b"before\n", "{stderr}");
        });
    }
}

// Unicode scalar semantics and source diagnostics.
#[test]
fn utf8_literals_preserve_scalars_without_normalization() {
    let source = r#"
-- Καλημέρα, 日本語, Æternitas.
!^ =>
    ! print "Šventoji — 日本語"
    ! print 'é'
    ! print (# "é", # "e\u{0301}", = "é" "e\u{0301}")
    ! print "café\n日本語"
"#;
    Fixture::canonical(source).accepts("", "Šventoji — 日本語\né\n(1, 2, 0b)\ncafé\n日本語\n");
}

#[test]
fn unicode_is_restricted_to_payloads_and_never_implicitly_normalized() {
    for (source, expected) in [
        ("café := 1n", "non-ASCII source"),
        ("x := 1n\u{00a0}", "non-ASCII source"),
        ("x := 'e\u{0301}'", "exactly one Unicode scalar"),
        ("x := \"é\u{202e}\"", "bidirectional control"),
        ("-- café \u{200e}\nx := 1n", "bidirectional control"),
    ] {
        let fixture = TempDir::with_script("flux-textus-invalid-unicode", "main.flx", source);
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args(["check", "main.flx"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(expected),
            "{error}"
        );
    }
}
