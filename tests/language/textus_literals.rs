use crate::support::{canonical_flux, TempDir};
use flux_lang::{documentation_comments, format_source_with_syntax, parser::SyntaxPolicy};

fn script(source: &str, stdout: &str) {
    let fixture = TempDir::with_script("flux-textus-literals", "main.flx", source);
    for mode in ["", "run-hir"] {
        let output = canonical_flux()
            .current_dir(fixture.path())
            .args([mode].into_iter().filter(|mode| !mode.is_empty()))
            .arg("main.flx")
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(String::from_utf8(output.stdout).unwrap(), stdout, "{mode}");
    }
}

#[test]
fn raw_hashes_match_exactly_and_leave_slashes_alone() {
    script(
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
    script(source, expected);
    let format = |s| format_source_with_syntax(s, SyntaxPolicy::Canonical).unwrap();
    let formatted = format(source);
    assert!(formatted.contains("SELECT Καλημέρα  \r\n"));
    assert_eq!(format(&formatted), formatted);
    let comments = documentation_comments(&formatted).unwrap();
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].text, "actual docs");
    script(&formatted, expected);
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
