//! Presentation-only colouring from canonical lexer spans. No extra grammar
//! or validation is introduced here; incomplete input retains a useful prefix.
use flux_lang::{builtins, lexer};
use std::{borrow::Cow, ffi::OsStr};

const RESET: &str = "\x1b[0m";
const MAX_SOURCE_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Style {
    Number,
    Literal,
    Comment,
    Operation,
    Type,
    Projection,
    Command,
}

impl Style {
    fn sgr(self) -> &'static str {
        match self {
            Self::Number => "\x1b[36m",
            Self::Literal => "\x1b[32m",
            Self::Comment => "\x1b[90m",
            Self::Operation => "\x1b[33m",
            Self::Type => "\x1b[35m",
            Self::Projection => "\x1b[34m",
            Self::Command => "\x1b[1;35m",
        }
    }
}

pub(super) fn colour_enabled() -> bool {
    colour_policy(
        std::env::var_os("NO_COLOR").as_deref(),
        std::env::var_os("TERM").as_deref(),
    )
}

fn colour_policy(no_colour: Option<&OsStr>, term: Option<&OsStr>) -> bool {
    no_colour.is_none() && term != Some(OsStr::new("dumb"))
}

fn literal(text: &str) -> bool {
    let rest = text.trim_start_matches('#');
    rest.starts_with(['"', '\'']) || text.starts_with("$\"") || text.starts_with("&\"")
}

fn style(text: &str) -> Option<Style> {
    if literal(text) {
        Some(Style::Literal)
    } else if text.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || text
            .strip_prefix('-')
            .is_some_and(|tail| tail.as_bytes().first().is_some_and(u8::is_ascii_digit))
    {
        Some(Style::Number)
    } else if matches!(text, "n" | "z" | "q" | "d" | "r" | "b" | "c" | "s" | "cx") {
        Some(Style::Type)
    } else if text.starts_with('.')
        && text
            .as_bytes()
            .get(1)
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
    {
        Some(Style::Projection)
    } else if builtins::lookup(text).is_some()
        || text
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_punctuation())
            && !matches!(text, "(" | ")" | "[" | "]" | "{" | "}" | ";" | ",")
    {
        Some(Style::Operation)
    } else {
        None
    }
}

fn paint(out: &mut String, text: &str, style: Option<Style>) {
    if text.is_empty() {
        return;
    }
    if let Some(style) = style {
        out.push_str(style.sgr());
        out.push_str(text);
        out.push_str(RESET);
    } else {
        out.push_str(text);
    }
}

// Gaps in a successful token stream contain only whitespace and comments.
// Inspect those gaps, never literal contents, for comment openers.
fn gap(out: &mut String, mut text: &str) {
    while !text.is_empty() {
        let margin = text.len() - text.trim_start_matches([' ', '\t', '\r', '\n']).len();
        out.push_str(&text[..margin]);
        text = &text[margin..];
        if text.is_empty() {
            break;
        }
        let Ok(end) = lexer::source_comment_end(text, 0) else {
            // Do not lose source bytes if a future lexer admits other trivia.
            out.push_str(text);
            return;
        };
        paint(out, &text[..end], Some(Style::Comment));
        text = &text[end..];
    }
}

/// Keep recovery linear by making at most three canonical scans. The first
/// error can fall inside a numeral, escape or nested template; shortening at
/// that error can expose its opening token on the next pass. Any remaining
/// unrecognised tail stays plain rather than inventing a parallel lexer.
fn prefix(source: &str) -> (Vec<lexer::Token>, usize, Option<usize>) {
    let mut end = source.len();
    let mut comment_start = None;
    for attempt in 0..3 {
        match lexer::lex_canonical(&source[..end]) {
            Ok(tokens) => return (tokens, end, comment_start),
            Err(error) if error.start < end && source.is_char_boundary(error.start) => {
                // Only the original scan certifies an actual open comment.
                // Truncating on a different error can create a spurious one.
                if attempt == 0 && error.message == lexer::UNTERMINATED_MULTILINE_COMMENT {
                    comment_start = Some(error.start);
                }
                end = error.start;
            }
            Err(_) => break,
        }
    }
    (Vec::new(), 0, comment_start)
}

fn flux(out: &mut String, source: &str) {
    let (tokens, end, comment_start) = prefix(source);
    let mut at = 0;
    for token in tokens {
        gap(out, &source[at..token.start]);
        paint(out, &source[token.start..token.end], style(&token.text));
        at = token.end;
    }
    gap(out, &source[at..end]);
    let tail_end = comment_start.unwrap_or(source.len());
    let tail = &source[end..tail_end];
    paint(out, tail, literal(tail).then_some(Style::Literal));
    if let Some(start) = comment_start {
        paint(out, &source[start..], Some(Style::Comment));
    }
}

pub(super) fn source(source: &str) -> Cow<'_, str> {
    // The reader rejects oversized submissions; avoid spending editor work
    // colouring a paste that will be rejected on submission.
    if source.is_empty() || source.len() > MAX_SOURCE_BYTES {
        return Cow::Borrowed(source);
    }
    let mut out = String::with_capacity(source.len());
    if let Some((command, expression)) = super::super::commands::highlight_parts(source) {
        out.push_str(&source[..command.start]);
        paint(&mut out, &source[command.clone()], Some(Style::Command));
        if let Some(start) = expression {
            flux(&mut out, &source[start..]);
        } else {
            out.push_str(&source[command.end..]);
        }
    } else {
        flux(&mut out, source);
    }
    if out == source {
        Cow::Borrowed(source)
    } else {
        Cow::Owned(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unpaint(text: &str) -> String {
        let mut text = text.to_owned();
        for sequence in [
            RESET,
            "\x1b[36m",
            "\x1b[32m",
            "\x1b[90m",
            "\x1b[33m",
            "\x1b[35m",
            "\x1b[34m",
            "\x1b[1;35m",
        ] {
            text = text.replace(sequence, "");
        }
        text
    }

    #[test]
    fn canonical_tokens_keep_numeric_suffixes_and_compound_operators() {
        let input = "x := @::2 + .price .tax 12.50d -3z 1e-3r ?0";
        let painted = source(input);
        assert_eq!(unpaint(&painted), input);
        for token in ["@::2", ":=", "+", "?0"] {
            assert!(
                painted.contains(&format!("\x1b[33m{token}{RESET}")),
                "{painted:?}"
            );
        }
        for token in ["12.50d", "-3z", "1e-3r"] {
            assert!(painted.contains(&format!("\x1b[36m{token}{RESET}")));
        }
        assert!(painted.contains("\x1b[34m.price\x1b[0m"));
    }

    #[test]
    fn comments_are_found_only_outside_all_canonical_literals() {
        for input in [
            "\"é--日本語\" -- fin\r\n1z",
            "#\"raw -- \\\"# -- fin\n2z",
            "\"\"\"\n    -- text\n    \"\"\" -- fin\n3z",
            "$\"text {+ 1z 2z} -- content\" -- fin",
            "&\"{:z} -- content\" -- fin",
            "'𐐷' -- fin",
        ] {
            let painted = source(input);
            assert_eq!(unpaint(&painted), input, "{painted:?}");
            assert_eq!(painted.matches("\x1b[90m").count(), 1, "{painted:?}");
            assert!(painted.contains("\x1b[90m-- fin\x1b[0m"));
        }
    }

    #[test]
    fn nested_block_comments_use_one_span_and_preserve_adjacent_token_styles() {
        let outer = "{- café {- 日本語 -} -- still block\r\nend -}";
        let input = format!("+ 1z{outer}{{- second -}}2z -- last\r\n# [1z]");
        let painted = source(&input);
        assert_eq!(unpaint(&painted), input);
        assert!(painted.contains(&format!("\x1b[90m{outer}{RESET}")));
        assert!(painted.contains("\x1b[90m{- second -}\x1b[0m\x1b[36m2z\x1b[0m"));
        assert!(painted.contains("\x1b[90m-- last\x1b[0m\r\n"));
        assert_eq!(painted.matches("\x1b[90m").count(), 3);
    }

    #[test]
    fn comment_markers_in_literals_are_not_comment_spans() {
        for literal in [
            r#""{- ordinary -}""#,
            r##"#"{- raw -}"#"##,
            "\"\"\"\n    {- multiline -}\n    \"\"\"",
            "'{'",
            r#"$"{{- text -}} {+ 1z {- genuine nested {- comment -} -} 2z}""#,
            r#"&"{{- formatting text -}} {:z}""#,
        ] {
            let input = format!("{literal}{{- outside -}}");
            let painted = source(&input);
            assert_eq!(unpaint(&painted), input);
            // An admitted interpolation template stays one literal token.
            assert!(painted.starts_with(&format!("\x1b[32m{literal}{RESET}")));
            assert_eq!(painted.matches("\x1b[90m").count(), 1, "{painted:?}");
            assert!(painted.ends_with("\x1b[90m{- outside -}\x1b[0m"));
        }
    }

    #[test]
    fn unfinished_block_comments_are_coloured_from_the_outer_opener() {
        for (before, comment) in [
            ("", "{-"),
            ("+ 1z ", "{- café {- 日本語 -}\r\n  {- inner"),
            (":type + 1z ", "{- 日本語\n  nested"),
            (r#"x := $"{{- text -}} {+ 1z "#, "{- genuine {- nested"),
        ] {
            let input = format!("{before}{comment}");
            let painted = source(&input);
            assert_eq!(unpaint(&painted), input);
            assert!(
                painted.ends_with(&format!("\x1b[90m{comment}{RESET}")),
                "{painted:?}"
            );
            assert_eq!(painted.matches("\x1b[90m").count(), 1);
        }
    }

    #[test]
    fn recovery_is_bounded_and_does_not_invent_comments_after_errors() {
        for input in [
            "+ 1z \"unfinished {- literal",
            "+ 1z {- invalid \u{202e}",
            "+ 1z Upper {- not reached",
        ] {
            let painted = source(input);
            assert_eq!(unpaint(&painted), input);
            assert!(!painted.contains("\x1b[90m"), "{painted:?}");
        }
        let nested = format!("{}{}", "{-".repeat(12_000), "-}".repeat(12_000));
        let painted = source(&nested);
        assert_eq!(unpaint(&painted), nested);
        assert_eq!(painted.matches("\x1b[90m").count(), 1);
        let oversized = "{-".repeat(MAX_SOURCE_BYTES / 2 + 1);
        assert!(matches!(source(&oversized), Cow::Borrowed(_)));
    }

    #[test]
    fn incomplete_input_retains_lexical_prefix_and_literal_colours() {
        for input in [
            "+ 1z \"é",
            "x := #\"raw --",
            "x := $\"{+ 1z",
            "x := \"\\u{",
            "+ 1z 1e-",
        ] {
            let painted = source(input);
            assert_eq!(unpaint(&painted), input);
            assert!(painted.contains("\x1b[33m"), "{painted:?}");
        }
        assert!(source("+ 1z \"é").contains("\x1b[32m\"é\x1b[0m"));
        for input in ["é", "x := Upper", "\"\\é\"", "\"", "'", "##", "😀 --"] {
            assert_eq!(unpaint(&source(input)), input);
        }
    }

    #[test]
    fn command_arguments_follow_the_dispatch_catalogue() {
        let painted = source("  :type + 1z 2z");
        assert!(painted.starts_with("  \x1b[1;35m:type\x1b[0m"));
        assert!(painted.contains("\x1b[36m1z\x1b[0m"));
        assert_eq!(
            source(":load some-path--raw.flx"),
            "\x1b[1;35m:load\x1b[0m some-path--raw.flx"
        );
        assert!(!source(":q 1z").contains("\x1b[1;35m"));
        assert!(source(":q").contains("\x1b[1;35m:q\x1b[0m"));
    }

    #[test]
    fn colour_controls_and_input_preservation() {
        assert!(colour_policy(None, None));
        assert!(colour_policy(None, Some(OsStr::new("xterm-256color"))));
        assert!(!colour_policy(Some(OsStr::new("")), None));
        assert!(!colour_policy(Some(OsStr::new("1")), None));
        assert!(!colour_policy(None, Some(OsStr::new("dumb"))));
        for input in [
            "",
            " ",
            "\t\n",
            "[1z\n 2z]",
            "a\u{301}",
            "-- λ\r\n",
            "x\x1b[2J",
            "\"\u{202e}\"",
        ] {
            assert_eq!(unpaint(&source(input)), input);
        }
        let oversized = "1".repeat(MAX_SOURCE_BYTES + 1);
        assert!(matches!(source(&oversized), Cow::Borrowed(_)));
    }
}
