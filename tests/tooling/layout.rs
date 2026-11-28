use crate::support::{flux, TempDir};
use flux_lang::lexer::lex;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Output,
};

fn write(dir: &Path, name: &str, data: impl AsRef<[u8]>) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, data).expect("write fixture");
    path
}

fn cli(dir: &Path, args: &[&str], path: &Path) -> Output {
    flux()
        .current_dir(dir)
        .args(args)
        .arg(path)
        .output()
        .expect("invoke Flux")
}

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
square:z->z:=&{@* * . .}; -- attached to the preceding declaration
id:=&.;
!{ ^{
    values:=@: square [2z 3z];
label:=@ id "literal -- spaces  { } &. \"";
^? ! print (label,values);
() } };
"#;

#[test]
fn check_mode_detects_changes_and_never_rewrites() {
    let fixture = TempDir::new("layout");
    let before = MESSY.replace('\n', "\r\n");
    let original = write(fixture.path(), "source.flx", &before);
    let diff = cli(fixture.path(), &["fmt", "--check"], &original);
    assert_eq!(diff.status.code(), Some(1), "{diff:?}");
    assert_eq!(fs::read(&original).unwrap(), before.as_bytes());

    let formatted = success(cli(fixture.path(), &["fmt"], &original));
    assert_ne!(formatted, before);
    assert_eq!(fs::read(&original).unwrap(), before.as_bytes());
    assert!(formatted.ends_with('\n') && !formatted.contains('\r'));

    let canonical = write(fixture.path(), "canonical.flx", &formatted);
    assert!(cli(fixture.path(), &["fmt", "--check"], &canonical)
        .status
        .success());
    assert_eq!(fs::read(&canonical).unwrap(), formatted.as_bytes());
    assert_eq!(
        success(cli(fixture.path(), &["fmt"], &canonical)),
        formatted
    );
}

#[test]
fn preserves_tokens_and_evaluation_across_reformatting() {
    let fixture = TempDir::new("layout");
    let original = write(fixture.path(), "source.flx", MESSY);
    let formatted = success(cli(fixture.path(), &["fmt"], &original));
    assert_eq!(tokens(MESSY), tokens(&formatted));
    assert!(formatted.contains("id := &.;"), "{formatted}");
    assert!(
        formatted.contains("-- Preserve the comment; &. and { are text here."),
        "{formatted}"
    );
    assert!(
        formatted.contains("-- attached to the preceding declaration"),
        "{formatted}"
    );
    let staged = write(fixture.path(), "formatted.flx", formatted);
    for path in [&original, &staged] {
        success(cli(fixture.path(), &["check"], path));
        assert_eq!(
            success(cli(fixture.path(), &["run-hir"], path)),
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
        let input = write(fixture.path(), "offside.flx", input);
        let formatted = success(cli(fixture.path(), &["fmt"], &input));
        assert_eq!(formatted, expected);
        assert_eq!(tokens(source), tokens(&formatted));
        let canonical = write(fixture.path(), "canonical.flx", &formatted);
        assert_eq!(
            success(cli(fixture.path(), &["fmt"], &canonical)),
            formatted
        );
        success(cli(fixture.path(), &["fmt", "--check"], &canonical));
        for path in [&input, &canonical] {
            success(cli(fixture.path(), &["check"], path));
            assert_eq!(
                success(cli(fixture.path(), &["run-hir"], path)),
                "(5, literal =>)\n"
            );
        }
    }
}

#[test]
fn arrows_inside_comments_and_literals_do_not_change_explicit_formatting() {
    let fixture = TempDir::new("layout-no-opt-in");
    let source = r#"!{ ^{ ^? ! print "=>"; () } }; -- =>"#;
    let path = write(fixture.path(), "explicit.flx", source);
    assert_eq!(
        success(cli(fixture.path(), &["fmt"], &path)),
        "!{\n    ^{\n        ^? ! print \"=>\";\n        ()\n    }\n}; -- =>\n"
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
    let path = write(fixture.path(), "alignment.flx", source);
    assert_eq!(success(cli(fixture.path(), &["fmt"], &path)), source);
    success(cli(fixture.path(), &["fmt", "--check"], &path));
    assert_eq!(
        success(cli(fixture.path(), &["run-hir"], &path)),
        "(-1, 0)\n"
    );
}

#[test]
fn offside_declaration_only_module_keeps_indentation_without_an_arrow_token() {
    let fixture = TempDir::new("offside-module-format");
    let source = ">> (square)\nsquare(x:z):z :=\n   y:=* x x\n   y\n";
    let library = write(fixture.path(), "library.flx", source);
    let program = write(
        fixture.path(),
        "script.flx",
        r#"<<"./library.flx":l; !^{ ! print (l.square 7z); };"#,
    );
    let formatted_script = success(cli(fixture.path(), &["fmt"], &program));
    assert!(
        formatted_script.contains("\n    ! print"),
        "{formatted_script}"
    );
    assert_eq!(fs::read_to_string(&library).unwrap(), source);

    let canonical = success(cli(fixture.path(), &["fmt"], &library));
    assert_eq!(tokens(source), tokens(&canonical));
    assert!(canonical.contains("\n   y := * x x\n   y\n"), "{canonical}");
    fs::write(&library, canonical).unwrap();
    success(cli(fixture.path(), &["fmt", "--check"], &library));
    assert_eq!(success(cli(fixture.path(), &["run-hir"], &program)), "49\n");
}

#[test]
fn expands_multi_statement_blocks_with_four_space_nesting() {
    let fixture = TempDir::new("layout");
    let source = r#"!{ ^{ x:=2z; y:=+ x 3z; ^? ! print y; () } };"#;
    let original = write(fixture.path(), "source.flx", source);
    let formatted = success(cli(fixture.path(), &["fmt"], &original));
    assert_eq!(tokens(source), tokens(&formatted));
    let lines = formatted.lines().collect::<Vec<_>>();
    assert!(lines.contains(&"!{"), "{formatted}");
    assert!(lines.contains(&"    ^{"), "{formatted}");
    for stmt in ["x := 2z;", "y := + x 3z;", "^? ! print y;"] {
        assert!(
            lines.contains(&format!("        {stmt}").as_str()),
            "{formatted}"
        );
    }
    assert!(
        lines.contains(&"    }") && lines.contains(&"};"),
        "{formatted}"
    );
    let rewritten = write(fixture.path(), "expanded.flx", formatted);
    assert_eq!(
        success(cli(fixture.path(), &["run-hir"], &rewritten)),
        "5\n"
    );
}

#[test]
fn multiline_tacit_and_guarded_cases_keep_nested_structure() {
    let fixture = TempDir::new("layout");
    let source = r#"square:z->z:=&{
-- Compose the arithmetic beside the source comment.
@* * . .
};
measure(x:z):z:=?{ > x 10z : @ square x; _ : x; };
!{ ^= ! print (measure 3z,measure 11z) { _ : (); }; };
"#;
    let original = write(fixture.path(), "source.flx", source);
    let formatted = success(cli(fixture.path(), &["fmt"], &original));
    assert_eq!(tokens(source), tokens(&formatted));
    assert!(formatted
        .lines()
        .any(|line| line.starts_with("    -- Compose")));
    assert!(
        formatted.lines().any(|line| line.starts_with("    @* *")),
        "{formatted}"
    );
    let rewritten = write(fixture.path(), "formatted.flx", formatted);
    assert_eq!(
        success(cli(fixture.path(), &["run-hir"], &rewritten)),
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
difference := - -2z 3z; -- a negative operand, not a comment
a := .{
    note := "-- literal; [] {}";
    -- Stays above the record's closing margin.
};
!{ ^{ ^? ! print (difference,.note a); () } };
-- End.
"#;
    for (name, bytes) in [
        ("lf.flx", source.to_owned()),
        ("crlf.flx", source.replace('\n', "\r\n")),
    ] {
        let path = write(fixture.path(), name, &bytes);
        let before = cli(fixture.path(), &["fmt", "--check"], &path);
        assert_eq!(before.status.code(), Some(1));
        assert!(before.stdout.is_empty());
        assert_eq!(fs::read(&path).unwrap(), bytes.as_bytes());
        let formatted = success(cli(fixture.path(), &["fmt"], &path));
        assert_eq!(tokens(source), tokens(&formatted));
        assert_eq!(anchors(source), anchors(&formatted));
        assert!(formatted.contains("\n    -- Stays above"), "{formatted}");
        let formatted_path = write(fixture.path(), "canonical.flx", &formatted);
        assert!(cli(fixture.path(), &["fmt", "--check"], &formatted_path)
            .status
            .success());
        assert_eq!(
            success(cli(fixture.path(), &["run-hir"], &formatted_path)),
            "(-5, -- literal; [] {})\n"
        );
    }
}

#[test]
fn keeps_small_tacit_forms_compact_and_divides_long_forks_into_branches() {
    let fixture = TempDir::new("layout");
    let original = write(
        fixture.path(),
        "tacit.flx",
        r#"sq := &{ @* * . . };
point :: { x:q; y:q; };
mag:point->q := &{
    @* +
        @. sq .x
        @. sq .y
};
"#,
    );
    let formatted = success(cli(fixture.path(), &["fmt"], &original));
    assert!(formatted.contains("sq := &{ @* * . . };"), "{formatted}");
    assert!(
        formatted.contains("    @* +\n        @. sq .x\n        @. sq .y"),
        "{formatted}"
    );
    let path = write(fixture.path(), "formatted.flx", &formatted);
    assert_eq!(success(cli(fixture.path(), &["fmt"], &path)), formatted);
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
    let original = write(fixture.path(), "original.flx", source.replace('\n', "\r\n"));
    let formatted = success(cli(fixture.path(), &["fmt"], &original));
    assert!(formatted.contains("sq/1    => * . ."), "{formatted}");
    assert!(formatted.contains("        sq $1"), "{formatted}");
    assert!(formatted.contains("        sq $2"), "{formatted}");
    assert_eq!(tokens(source), tokens(&formatted));
    let canonical = write(fixture.path(), "formatted.flx", &formatted);
    assert_eq!(
        success(cli(fixture.path(), &["fmt"], &canonical)),
        formatted
    );
    assert_eq!(success(cli(fixture.path(), &[], &canonical)), "25\n");
}
