//! Terminal-friendly diagnostic excerpts. Script rendering is deliberately separate.
use super::{error::Error, Span};
use std::fmt::Write;

const EXCERPT_WIDTH: usize = 120;
const CONTEXT_BEFORE: usize = 48;
const ELLIPSIS: &str = "...";

pub(crate) fn terminal_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            ' '..='~' => out.push(c),
            _ => out.extend(c.escape_default()),
        }
    }
    out
}

fn display_width(c: char) -> usize {
    if c == '\t' {
        4
    } else if c.is_ascii() && !c.is_ascii_control() {
        1
    } else {
        c.escape_default().count()
    }
}

pub(crate) fn coordinates(source: &str, offset: usize) -> (usize, usize, usize) {
    let mut position = offset.min(source.len());
    while !source.is_char_boundary(position) {
        position -= 1;
    }
    let preceding = &source[..position];
    let line = preceding.bytes().filter(|c| *c == b'\n').count() + 1;
    let column = preceding.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (position, line, column)
}

fn excerpt(out: &mut String, source: &str, position: usize, end: usize) {
    let line_start = source[..position].rfind('\n').map_or(0, |at| at + 1);
    let line_end = source[position..]
        .find('\n')
        .map_or(source.len(), |at| position + at);
    let content_end = if source.as_bytes().get(line_end.wrapping_sub(1)) == Some(&b'\r') {
        (line_end - 1).max(line_start)
    } else {
        line_end
    };
    let position = position.min(content_end);
    let mut start = position;
    let mut left_width = 0;
    for c in source[line_start..position].chars().rev() {
        let width = display_width(c);
        if left_width + width > CONTEXT_BEFORE {
            break;
        }
        left_width += width;
        start -= c.len_utf8();
    }
    let preceding = if start > line_start { ELLIPSIS } else { "" };
    let remaining = EXCERPT_WIDTH - preceding.len() - left_width;
    let mut right_width = 0;
    let mut shown_end = position;
    let mut mark = 0;
    for c in source[position..content_end].chars() {
        let width = display_width(c);
        if right_width
            + width
            + if shown_end + c.len_utf8() < content_end {
                ELLIPSIS.len()
            } else {
                0
            }
            > remaining
        {
            break;
        }
        if shown_end < end {
            mark += width;
        }
        shown_end += c.len_utf8();
        right_width += width;
    }
    out.push_str("\n  ");
    out.push_str(preceding);
    for c in source[start..shown_end].chars() {
        match c {
            '\t' => out.push_str("    "),
            ' '..='~' => out.push(c),
            _ => out.extend(c.escape_default()),
        }
    }
    if shown_end != content_end {
        out.push_str(ELLIPSIS);
    }
    out.push_str("\n  ");
    out.push_str(&" ".repeat(preceding.len() + left_width));
    out.push_str(&"^".repeat(mark.max(1)));
}

pub(crate) fn interactive<'a>(
    error: &Error,
    locate: impl Fn(usize) -> Option<(&'a str, &'a str, usize)>,
) -> String {
    let Some((path, source, offset)) = locate(error.start) else {
        return terminal_text(&error.message);
    };
    let structured = error.structured();
    let context = error.context();
    let primary = context
        .map(|detail| detail.primary)
        .or_else(|| structured.map(|diagnostic| diagnostic.primary))
        .unwrap_or_else(|| Span::at(error.start));
    let (position, line, column) = coordinates(source, offset);
    let end = locate(primary.end)
        .filter(|(target_path, target_src, _)| {
            *target_path == path && std::ptr::eq(*target_src, source)
        })
        .map_or(position, |(_, _, end)| end);
    // A caller such as the REPL may map an inserted terminator or
    // closing delimiter to the real end of the user's source.
    let synthetic_eof = context.is_some()
        && primary.end > primary.start
        && end == position
        && position == source.len();
    let message = if synthetic_eof {
        context
            .and_then(|detail| detail.actual.as_deref())
            .and_then(|actual| error.message.strip_suffix(actual))
            .filter(|prefix| prefix.ends_with(", found "))
            .map_or_else(
                || terminal_text(&error.message),
                |prefix| format!("{}end of input", terminal_text(prefix)),
            )
    } else {
        terminal_text(&error.message)
    };
    let mut out = format!("{}:{line}:{column}: {message}", terminal_text(path));
    excerpt(&mut out, source, position, end);

    let expected = structured
        .and_then(|detail| detail.expected.as_deref())
        .or_else(|| context.and_then(|detail| detail.expected.as_deref()));
    let actual = structured
        .and_then(|detail| detail.actual.as_deref())
        .or_else(|| {
            context
                .and_then(|detail| detail.actual.as_deref())
                .map(|actual| {
                    if synthetic_eof {
                        "end of input"
                    } else {
                        actual
                    }
                })
        });
    for (kind, value) in [
        ("expected", expected),
        ("actual", actual),
        (
            "constraint",
            structured.and_then(|detail| detail.constraint.as_deref()),
        ),
    ] {
        if let Some(value) = value {
            let _ = write!(out, "\n  {kind}: {}", terminal_text(value));
        }
    }

    let related = structured
        .into_iter()
        .flat_map(|d| &d.related)
        .chain(context.into_iter().flat_map(|c| &c.related));
    for related in related {
        let label = terminal_text(&related.label);
        if let Some((path, source, offset)) = locate(related.span.start) {
            let (_, line, column) = coordinates(source, offset);
            let _ = write!(
                out,
                "\n  note: {}:{line}:{column}: {label}",
                terminal_text(path)
            );
        } else {
            let _ = write!(out, "\n  note: {label}");
        }
    }
    if let Some(suggestion) = structured
        .and_then(|d| d.suggestion.as_deref())
        .or_else(|| context.and_then(|c| c.suggestion.as_deref()))
    {
        let _ = write!(out, "\n  help: {}", terminal_text(suggestion));
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::{
        diagnostic::{Category, Diagnostic, Related, Span},
        Error,
    };

    #[test]
    fn escapes_control_and_directional_characters_in_all_fields() {
        let mut diagnostic = Diagnostic::new(Category::Type, Span::new(1, 4), "bad\n\u{1b}[2J");
        diagnostic.related.push(Related {
            span: Span::at(5),
            label: "note\r\x08".into(),
        });
        diagnostic.expected = Some("field\x07".into());
        diagnostic.actual = Some("value\u{202e}".into());
        let display = diagnostic
            .into_error()
            .diagnostic_interactive("input\n.flx", "\tx\u{202e}\r\n");
        assert!(
            display
                .lines()
                .all(|line| line.is_ascii() && !line.chars().any(char::is_control)),
            "{display:?}"
        );
        assert!(
            display.contains("input\\n.flx:1:2: E0200: bad\\n\\u{1b}[2J"),
            "{display}"
        );
        assert!(
            display.contains("\n      x\\u{202e}\n      ^^^^^^^^^"),
            "{display}"
        );
        assert!(
            display.contains("expected: field\\u{7}") && display.contains("actual: value\\u{202e}"),
            "{display}"
        );
    }

    #[test]
    fn crops_long_lines_around_the_error_and_keeps_mark_visible() {
        let source = format!("{}bad{}", "a".repeat(1000), "b".repeat(1000));
        let display = Error::new(1000, "problem")
            .with_excerpt(1003)
            .diagnostic_interactive("input.flx", &source);
        let lines = display.lines().collect::<Vec<_>>();
        assert_eq!(lines[0], "input.flx:1:1001: problem");
        assert!(lines[1].starts_with("  ...") && lines[1].ends_with("..."));
        assert!(lines[1].len() <= super::EXCERPT_WIDTH + 2);
        assert_eq!(lines[1].find("bad"), lines[2].find("^^^"));
    }

    #[test]
    fn mapped_endpoints_do_not_mark_synthetic_or_unrelated_source() {
        let display = Error::new(10, "problem")
            .with_excerpt(12)
            .with_note(Span::at(20), "other module")
            .diagnostic_interactive_with(|pos| match pos {
                10..=11 => Some(("entry.flx", "call", pos - 10)),
                12..=20 => Some(("module.flx", "\nvalue", pos.saturating_sub(19))),
                _ => None,
            });
        assert_eq!(
            display,
            "entry.flx:1:1: problem\n  call\n  ^\n  note: module.flx:2:1: other module"
        );
    }
}
