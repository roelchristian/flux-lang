use crate::fixture::{rejects_canonical, Fixture};
use flux_lang::{lexer, parser, parser::SyntaxPolicy};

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
    let format =
        |text| flux_lang::format_source_with_syntax(text, SyntaxPolicy::Canonical).unwrap();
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
    let error = parser::parse_with_syntax(source, SyntaxPolicy::Canonical).unwrap_err();
    assert_eq!(error.start, source.find("not_found").unwrap());
}

#[test]
fn opener_adjacency_is_canonical_without_reclassifying_old_tokens() {
    let source = r#"$"literal""#;
    assert_eq!(lexer::lex(source).unwrap().len(), 2);
    assert_eq!(SyntaxPolicy::Canonical.lex(source).unwrap().len(), 1);
    assert_eq!(
        SyntaxPolicy::Canonical.lex(r#"$ "literal""#).unwrap().len(),
        2
    );
    assert!(parser::needs_continuation_with_syntax(
        "x := $\"\"\"\n    SELECT",
        SyntaxPolicy::Canonical
    ));
}
