use crate::support::{script_output, TempDir};
use flux_lang::lexer::lex;
use std::{fs, process::Output};

fn success(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("text output")
}

fn tokens(s: &str) -> Vec<String> {
    lex(s)
        .expect("lex fixture")
        .into_iter()
        .map(|token| token.text)
        .collect()
}

const MESSY: &str = r#"-- Preserve the comment; &. and { are text here.
square:z->z:=(& =>
    @* * . .
) -- attached to the preceding declaration
id:=&.
! =>
    (^ =>
        values:=@: square [2z 3z]
        label:=@ id "literal -- spaces  { } &. \""
        ^? ! print (label,values)
        ()
    )
"#;

#[test]
fn check_mode_detects_changes_and_never_rewrites() {
    let fixture = TempDir::new("layout");
    let before = MESSY.replace('\n', "\r\n");
    let original = fixture.write("source.flx", &before);
    let diff = script_output(fixture.path(), ["fmt", "--check"], &original);
    assert_eq!(diff.status.code(), Some(1), "{diff:?}");
    assert_eq!(fs::read(&original).unwrap(), before.as_bytes());

    let formatted = success(script_output(fixture.path(), ["fmt"], &original));
    assert_ne!(formatted, before);
    assert_eq!(fs::read(&original).unwrap(), before.as_bytes());
    assert!(formatted.ends_with('\n') && !formatted.contains('\r'));

    let canonical = fixture.write("canonical.flx", &formatted);
    assert!(
        script_output(fixture.path(), ["fmt", "--check"], &canonical)
            .status
            .success()
    );
    assert_eq!(fs::read(&canonical).unwrap(), formatted.as_bytes());
    assert_eq!(
        success(script_output(fixture.path(), ["fmt"], &canonical)),
        formatted
    );
}

#[test]
fn preserves_tokens_and_evaluation_across_reformatting() {
    let fixture = TempDir::new("layout");
    let original = fixture.write("source.flx", MESSY);
    let formatted = success(script_output(fixture.path(), ["fmt"], &original));
    assert_eq!(tokens(MESSY), tokens(&formatted));
    assert!(formatted.contains("id := &."), "{formatted}");
    assert!(
        formatted.contains("-- Preserve the comment; &. and { are text here."),
        "{formatted}"
    );
    assert!(
        formatted.contains("-- attached to the preceding declaration"),
        "{formatted}"
    );
    let staged = fixture.write("formatted.flx", formatted);
    for path in [&original, &staged] {
        success(script_output(fixture.path(), ["check"], path));
        assert_eq!(
            success(script_output(fixture.path(), ["run-hir"], path)),
            "(literal -- spaces  { } &. \", [4 9])\n"
        );
    }
}

#[test]
fn offside_preserves_margins_comments_and_run_results_in_lf_and_crlf() {
    let fixture = TempDir::new("offside-format");
    let source = concat!(
        "-- An arrow in a comment does not open another block: =>\n",
        "value:= =>\n",
        "   a:=2z -- Keep this note in the block.\n",
        "\n",
        "   + a   3z\n",
        "! =>\n",
        "  ^ =>\n",
        "        ^? ! print (value,\"literal =>\")\n",
        "        ()",
    );
    let expected = concat!(
        "-- An arrow in a comment does not open another block: =>\n",
        "value := =>\n",
        "   a := 2z -- Keep this note in the block.\n",
        "\n",
        "   + a 3z\n",
        "! =>\n",
        "  ^ =>\n",
        "        ^? ! print (value, \"literal =>\")\n",
        "        ()\n",
    );
    for input in [source.to_owned(), source.replace('\n', "\r\n")] {
        let input = fixture.write("offside.flx", input);
        let formatted = success(script_output(fixture.path(), ["fmt"], &input));
        assert_eq!(formatted, expected);
        assert_eq!(tokens(source), tokens(&formatted));
        let canonical = fixture.write("canonical.flx", &formatted);
        assert_eq!(
            success(script_output(fixture.path(), ["fmt"], &canonical)),
            formatted
        );
        success(script_output(
            fixture.path(),
            ["fmt", "--check"],
            &canonical,
        ));
        for path in [&input, &canonical] {
            success(script_output(fixture.path(), ["check"], path));
            assert_eq!(
                success(script_output(fixture.path(), ["run-hir"], path)),
                "(5, literal =>)\n"
            );
        }
    }
}

#[test]
fn arrows_inside_comments_and_literals_do_not_change_explicit_formatting() {
    let fixture = TempDir::new("layout-no-opt-in");
    let source = r#"! =>
    (^ =>
        ^? ! print "=>"
        ()
    ) -- =>"#;
    let path = fixture.write("explicit.flx", source);
    assert_eq!(
        success(script_output(fixture.path(), ["fmt"], &path)),
        "! =>\n    (^ =>\n        ^? ! print \"=>\"\n        ()\n    ) -- =>\n"
    );
}

#[test]
fn offside_format_retains_aligned_fields_guards_and_local_declarations() {
    let fixture = TempDir::new("offside-alignment");
    let source = concat!(
        "reading ::\n",
        "    station     : s\n",
        "    temperature : z\n",
        "\n",
        "sign(x: z): z := ? =>\n",
        "    < x 0z : -1z\n",
        "    = x 0z : 0z\n",
        "    _      : 1z\n",
        "\n",
        "!^ =>\n",
        "    negative := sign -3z\n",
        "    neutral  := sign 0z\n",
        "    ! print (negative, neutral)\n",
    );
    let path = fixture.write("alignment.flx", source);
    assert_eq!(
        success(script_output(fixture.path(), ["fmt"], &path)),
        source
    );
    success(script_output(fixture.path(), ["fmt", "--check"], &path));
    assert_eq!(
        success(script_output(fixture.path(), ["run-hir"], &path)),
        "(-1, 0)\n"
    );
}

#[test]
fn offside_declaration_only_module_keeps_indentation_without_an_arrow_token() {
    let fixture = TempDir::new("offside-module-format");
    let source = ">> (square)\nsquare(x:z):z :=\n   y:=* x x\n   y\n";
    let library = fixture.write("library.flx", source);
    let program = fixture.write(
        "script.flx",
        r#"<<"./library.flx":l
!^ =>
    ! print (l.square 7z)
"#,
    );
    let formatted_script = success(script_output(fixture.path(), ["fmt"], &program));
    assert!(
        formatted_script.contains("\n    ! print"),
        "{formatted_script}"
    );
    assert_eq!(fs::read_to_string(&library).unwrap(), source);

    let canonical = success(script_output(fixture.path(), ["fmt"], &library));
    assert_eq!(tokens(source), tokens(&canonical));
    assert!(canonical.contains("\n   y := * x x\n   y\n"), "{canonical}");
    fs::write(&library, canonical).unwrap();
    success(script_output(fixture.path(), ["fmt", "--check"], &library));
    assert_eq!(
        success(script_output(fixture.path(), ["run-hir"], &program)),
        "49\n"
    );
}

#[test]
fn expands_multi_statement_blocks_with_four_space_nesting() {
    let fixture = TempDir::new("layout");
    let source = r#"! =>
    (^ =>
        x:=2z
        y:=+ x 3z
        ^? ! print y
        ()
    )"#;
    let original = fixture.write("source.flx", source);
    let formatted = success(script_output(fixture.path(), ["fmt"], &original));
    assert_eq!(tokens(source), tokens(&formatted));
    let lines = formatted.lines().collect::<Vec<_>>();
    assert!(lines.contains(&"! =>"), "{formatted}");
    assert!(lines.contains(&"    (^ =>"), "{formatted}");
    for stmt in ["x := 2z", "y := + x 3z", "^? ! print y"] {
        assert!(
            lines.contains(&format!("        {stmt}").as_str()),
            "{formatted}"
        );
    }
    assert!(lines.contains(&"    )"), "{formatted}");
    let rewritten = fixture.write("expanded.flx", formatted);
    assert_eq!(
        success(script_output(fixture.path(), ["run-hir"], &rewritten)),
        "5\n"
    );
}

#[test]
fn multiline_tacit_and_guarded_cases_keep_nested_structure() {
    let fixture = TempDir::new("layout");
    let source = r#"square:z->z:=(& =>
    -- Compose the arithmetic beside the source comment.
    @* * . .
)
measure(x:z):z:=(? =>
    > x 10z : @ square x
    _ : x
)
! =>
    (^= ! print (measure 3z,measure 11z) =>
        _ : ()
    )
"#;
    let original = fixture.write("source.flx", source);
    let formatted = success(script_output(fixture.path(), ["fmt"], &original));
    assert_eq!(tokens(source), tokens(&formatted));
    assert!(formatted
        .lines()
        .any(|line| line.starts_with("    -- Compose")));
    assert!(
        formatted.lines().any(|line| line.starts_with("    @* *")),
        "{formatted}"
    );
    let rewritten = fixture.write("formatted.flx", formatted);
    assert_eq!(
        success(script_output(fixture.path(), ["run-hir"], &rewritten)),
        "(3, 121)\n"
    );
}

#[test]
fn preserves_comment_anchors_literals_and_adjacent_signs_in_lf_and_crlf() {
    // Lexing filters out comments; check each comment's original gap separately.
    fn anchors(source: &str) -> Vec<(usize, String)> {
        let lexed = lex(source).unwrap();
        let mut result = Vec::new();
        let mut previous = 0;
        for (index, next) in lexed
            .iter()
            .map(|t| t.start)
            .chain(std::iter::once(source.len()))
            .enumerate()
        {
            for line in source[previous..next].lines() {
                let line = line.trim_matches([' ', '\t']);
                if line.starts_with("--") {
                    result.push((index, line.to_owned()));
                }
            }
            if let Some(token) = lexed.get(index) {
                previous = token.end;
            }
        }
        result
    }

    let fixture = TempDir::new("layout");
    let source = r#"--- Difference
difference:= -    -2z 3z -- a negative operand, not a comment
a := .{
    note := "-- literal; [] {}"
    -- Stays above the record's closing margin.
}
! =>
    (^ =>
        ^? ! print (difference, .note a)
        ()
    )
-- End.
"#;
    for (name, bytes) in [
        ("lf.flx", source.to_owned()),
        ("crlf.flx", source.replace('\n', "\r\n")),
    ] {
        let path = fixture.write(name, &bytes);
        let before = script_output(fixture.path(), ["fmt", "--check"], &path);
        assert_eq!(before.status.code(), Some(1));
        assert!(before.stdout.is_empty());
        assert_eq!(fs::read(&path).unwrap(), bytes.as_bytes());
        let formatted = success(script_output(fixture.path(), ["fmt"], &path));
        assert_eq!(tokens(source), tokens(&formatted));
        assert_eq!(anchors(source), anchors(&formatted));
        assert!(formatted.contains("\n    -- Stays above"), "{formatted}");
        let formatted_path = fixture.write("canonical.flx", &formatted);
        assert!(
            script_output(fixture.path(), ["fmt", "--check"], &formatted_path)
                .status
                .success()
        );
        assert_eq!(
            success(script_output(fixture.path(), ["run-hir"], &formatted_path)),
            "(-5, -- literal; [] {})\n"
        );
    }
}

#[test]
fn keeps_small_tacit_forms_compact_and_divides_long_forks_into_branches() {
    let fixture = TempDir::new("layout");
    let original = fixture.write(
        "tacit.flx",
        r#"sq := (& =>
    @* * . .
)
point :: { x:q, y:q }
mag:point->q := (& =>
    @* +
        @. sq .x
        @. sq .y
)
"#,
    );
    let formatted = success(script_output(fixture.path(), ["fmt"], &original));
    assert!(
        formatted.contains("sq := (& =>\n    @* * . .\n)"),
        "{formatted}"
    );
    assert!(
        formatted.contains("    @* +\n        @. sq .x\n        @. sq .y"),
        "{formatted}"
    );
    let path = fixture.write("formatted.flx", &formatted);
    assert_eq!(
        success(script_output(fixture.path(), ["fmt"], &path)),
        formatted
    );
}

#[test]
fn tacit_declaration_headers_and_nested_operand_margins_round_trip() {
    let fixture = TempDir::new("tacit-tree-format");
    let source = r#"sq/1    => * . .  -- square
norm/2  : z -> z -> z =>
    +
        sq $1
        -- keep this branch at the sibling margin

        sq $2
!^ =>
    ! print norm 3z 4z
"#;
    let original = fixture.write("original.flx", source.replace('\n', "\r\n"));
    let formatted = success(script_output(fixture.path(), ["fmt"], &original));
    assert!(formatted.contains("sq/1    => * . ."), "{formatted}");
    assert!(formatted.contains("        sq $1"), "{formatted}");
    assert!(formatted.contains("        sq $2"), "{formatted}");
    assert_eq!(tokens(source), tokens(&formatted));
    let canonical = fixture.write("formatted.flx", &formatted);
    assert_eq!(
        success(script_output(fixture.path(), ["fmt"], &canonical)),
        formatted
    );
    assert_eq!(
        success(script_output(fixture.path(), None::<&str>, &canonical)),
        "25\n"
    );
}

#[test]
fn unchanged_formatting_and_changed_line_endings_share_the_same_result() {
    let directory = TempDir::new("format-identical");
    for (policy, clean) in [
        ("--canonical-syntax", "value := + 1z 2z\n"),
        (
            "--canonical-syntax",
            "increment : z -> z =>\n    +\n        .\n        1z\n",
        ),
    ] {
        let original = directory.write("clean.flx", clean);
        assert_eq!(
            success(script_output(directory.path(), [policy, "fmt"], &original)),
            clean
        );
        assert!(success(script_output(
            directory.path(),
            [policy, "fmt", "--check"],
            &original
        ))
        .is_empty());

        let dirty = clean.replace('\n', "  \r\n");
        let crlf = directory.write("dirty.flx", &dirty);
        assert_eq!(
            script_output(directory.path(), [policy, "fmt", "--check"], &crlf)
                .status
                .code(),
            Some(1)
        );
        assert_eq!(
            success(script_output(directory.path(), [policy, "fmt"], &crlf)),
            clean
        );
        assert_eq!(fs::read(&crlf).unwrap(), dirty.as_bytes());
    }
}
