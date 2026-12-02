use crate::fixture::Fixture;
use flux_lang::{documentation_comments, format_source, lexer, parser};

fn accepts_and_formats(source: &str, expected: &str) {
    Fixture::canonical(source).accepts("", expected);
    let formatted = format_source(source).expect("format block comments");
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    let lexemes = |text| {
        lexer::lex(text)
            .unwrap()
            .into_iter()
            .map(|token| token.text)
            .collect::<Vec<_>>()
    };
    assert_eq!(lexemes(source), lexemes(&formatted));
    Fixture::canonical(&formatted).accepts("", expected);
}

#[test]
fn nested_comments_hide_imports_delimiters_and_offside_items() {
    accepts_and_formats(
        r#"{- Καλημέρα 日本語
<< "does-not-exist.flx"
fake/3 => [ ) :: :=
{- nested => !^ ( -}
-}
answer :=
    + 20z {- first operand -} 22z
!^ =>
    {- comment-only lines carry no layout items
--- not documentation
=> ] ) }
        {- another level -}
    -}
    ! print answer
"#,
        "42\n",
    );
}

#[test]
fn adjacent_comments_separate_lexemes_and_do_not_change_line_comments() {
    accepts_and_formats(
        "-- An unclosed {- inside a line comment is text.\n\
         value := +{- left -}20z{- right -}22z\n\
         {- -- does not hide the block terminator -}\n\
         !^ =>\n    ! print (value,1z{- separate -},2z)\n",
        "(42, 1, 2)\n",
    );
    let tokens = lexer::lex("1{- gap -}2").unwrap();
    assert_eq!(tokens.len(), 2);
    assert_eq!((&tokens[0].text[..], &tokens[1].text[..]), ("1", "2"));
    assert_eq!(tokens[1].start, "1{- gap -}".len());
}

#[test]
fn literal_text_is_opaque_and_interpolation_fields_skip_comments() {
    accepts_and_formats(
        r###"plain := "{- literal -}"
raw := #"{- raw -}"#
block := """
    {- multiline literal -}
    """
!^ =>
    ! print (plain,raw,block,'{','-')
    ! print $"literal {{- -}}; value {+ 20z {- } \" => {- nested -} -} 22z}"
    ! print $"""
        multiline {+ 20z {- comment
        } => ] {- nested -}
        -} 22z}
        """
"###,
        "({- literal -}, {- raw -}, {- multiline literal -}, {, -)\n\
         literal {- -}; value 42\nmultiline 42\n",
    );
}

#[test]
fn imported_modules_use_the_same_comment_rules() {
    let fixture = Fixture::canonical(
        "{- << \"missing.flx\" -}\n\
         << {- module path follows -} \"library.flx\" : lib\n\
         !^ =>\n    ! print lib.add 20z 22z\n",
    );
    fixture.write(
        "library.flx",
        "{- module header {- nested -} -}\n\
         >> (add)\n\
         add(x:z,y:z):z := + x {- operand -} y\n",
    );
    fixture.accepts("", "42\n");
}

#[test]
fn comment_contents_do_not_change_logical_lines_or_indentation() {
    let source = concat!(
        "answer :=\n",
        "    {- leading comment\n",
        "\t=> ] \"\n",
        "-}+ 20z {- inline comment\n",
        "ignored indentation\n",
        "-}22z\n",
        "!^ =>\n",
        "    ! print answer\n",
    );
    for source in [source.to_owned(), source.replace('\n', "\r\n")] {
        accepts_and_formats(&source, "42\n");
    }
}

#[test]
fn malformed_comments_report_authored_offsets_and_reject_bidi_controls() {
    let source = "-- 日本語\nvalue := 1z\n{- outer\n{- closed -}\n";
    for error in [
        lexer::lex(source).unwrap_err(),
        parser::parse(source).unwrap_err(),
        format_source(source).unwrap_err(),
    ] {
        assert_eq!(error.start, source.find("{- outer").unwrap());
        assert!(error.message.contains("unterminated"), "{error:?}");
    }
    let source = "{- Unicode is allowed, direct bidi \u{202e} is not -}";
    let error = lexer::lex(source).unwrap_err();
    assert_eq!(error.start, source.find('\u{202e}').unwrap());
    assert!(error.message.contains("bidirectional control"));
    let docs = documentation_comments("{-\n--- hidden\n-}\n--- visible\nx := 1z\n").unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].text, "visible");
}
