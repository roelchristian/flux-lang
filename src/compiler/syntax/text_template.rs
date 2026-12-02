//! Scanner for an opaque text template token and its authored part ranges.

use super::lexer::{
    block_text, escape, interpolation_brace_opener, line_break_len, literal_end,
    source_comment_end, source_scalar, special_string_end,
};
use crate::Error;
use std::ops::Range;

// Nested templates rescan their bodies on parsing. Bound both that work and
// the scanner's recursion independently of ordinary expression depth.
const MAX_NESTED_TEMPLATES: usize = 16;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Kind {
    Interpolation,
    Formatting,
}

pub(super) enum Part {
    Text(Range<usize>),
    Field(Range<usize>),
}

pub(super) struct Template {
    pub(super) end: usize,
    pub(super) margin: Option<usize>,
}

pub(super) fn kind(bytes: &[u8]) -> Option<Kind> {
    match bytes {
        [b'$', b'"', ..] => Some(Kind::Interpolation),
        [b'&', b'"', ..] => Some(Kind::Formatting),
        _ => None,
    }
}

fn line_start(bytes: &[u8], before: usize) -> usize {
    bytes[..before]
        .iter()
        .rposition(|&byte| matches!(byte, b'\r' | b'\n'))
        .map_or(0, |index| index + 1)
}

fn line_break_before(bytes: &[u8], before: usize) -> usize {
    if before >= 2 && &bytes[before - 2..before] == b"\r\n" {
        before - 2
    } else {
        before - 1
    }
}

const UNTERMINATED_MULTILINE_TEMPLATE: &str = "unterminated multiline text template";
const UNTERMINATED_MULTILINE_FIELD: &str = "unterminated field in multiline text template";

pub(super) fn is_unterminated_multiline(error: &Error) -> bool {
    matches!(
        error.message.as_str(),
        UNTERMINATED_MULTILINE_TEMPLATE | UNTERMINATED_MULTILINE_FIELD
    )
}

fn unclosed(start: usize, length: usize, multiline: bool) -> Error {
    let meaning = if multiline {
        UNTERMINATED_MULTILINE_TEMPLATE
    } else {
        "unterminated text template"
    };
    Error::new(start, meaning).with_excerpt(start + length)
}

// Migration scanners keep their pinned comment grammar, including inside fields.
pub(super) fn scan(
    source: &str,
    start: usize,
    kind: Kind,
    block_comments: bool,
    mut emit: impl FnMut(Part),
) -> Result<Template, Error> {
    scan_inner(source, start, kind, block_comments, 0, &mut emit)
}

fn scan_inner(
    source: &str,
    start: usize,
    kind: Kind,
    block_comments: bool,
    level: usize,
    emit: &mut dyn FnMut(Part),
) -> Result<Template, Error> {
    let bytes = source.as_bytes();
    let opening = if bytes[start + 1..].starts_with(b"\"\"\"") {
        4
    } else {
        2
    };
    let multiline = opening == 4;
    if level >= MAX_NESTED_TEMPLATES {
        return Err(
            Error::new(start, "nested text template limit exceeded").with_excerpt(start + opening)
        );
    }
    let mut pos = start + opening;
    if multiline {
        if pos == bytes.len() {
            return Err(unclosed(start, opening, true));
        }
        let newline = line_break_len(bytes, pos);
        if newline == 0 {
            return Err(
                Error::new(pos, "multiline text template must start with a newline")
                    .with_excerpt(pos),
            );
        }
        pos += newline;
    }

    let body_start = pos;
    let mut text_start = pos;
    let close = if multiline {
        b"\"\"\"".as_slice()
    } else {
        b"\"".as_slice()
    };
    let mut at_margin = true;
    while let Some(&byte) = bytes.get(pos) {
        if (!multiline || at_margin) && bytes[pos..].starts_with(close) {
            let mut body_end = pos;
            let margin = if multiline {
                let first = line_start(bytes, pos);
                let indent = &bytes[first..pos];
                body_end = if first == body_start {
                    body_start
                } else {
                    line_break_before(bytes, first)
                };
                block_text(source, body_start, pos, |_, _| Ok(()))?;
                Some(indent.len())
            } else {
                None
            };
            if text_start < body_end {
                emit(Part::Text(text_start..body_end));
            }
            return Ok(Template {
                end: pos + close.len(),
                margin,
            });
        }
        if multiline {
            let newline = line_break_len(bytes, pos);
            if newline > 0 {
                pos += newline;
                at_margin = true;
                continue;
            }
            at_margin &= byte == b' ';
        }
        match byte {
            b'\\' => pos = escape(bytes, pos)?.0,
            b'{' if bytes.get(pos + 1) == Some(&b'{') => pos += 2,
            b'}' if bytes.get(pos + 1) == Some(&b'}') => pos += 2,
            b'{' => {
                if text_start < pos {
                    emit(Part::Text(text_start..pos));
                }
                let field = pos + 1;
                pos = field_end(source, pos, kind, multiline, block_comments, level)? + 1;
                emit(Part::Field(field..pos - 1));
                text_start = pos;
            }
            b'}' => {
                return Err(Error::new(
                    pos,
                    "unmatched `}` in text template; write `}}` for a literal brace",
                )
                .with_excerpt(pos + 1))
            }
            b'\t' if multiline => pos += 1,
            b if b.is_ascii_control() => {
                return Err(
                    Error::new(pos, "unescaped control character in text template")
                        .with_excerpt(pos + 1),
                );
            }
            _ => pos += source_scalar(source, pos)?.len_utf8(),
        }
    }
    Err(unclosed(start, opening, multiline))
}

fn unclosed_field(start: usize, multiline: bool) -> Error {
    let message = if multiline {
        UNTERMINATED_MULTILINE_FIELD
    } else {
        "unterminated interpolation field"
    };
    Error::new(start, message).with_excerpt(start + 1)
}

fn field_end(
    source: &str,
    start: usize,
    kind: Kind,
    multiline: bool,
    block_comments: bool,
    level: usize,
) -> Result<usize, Error> {
    let bytes = source.as_bytes();
    let mut pos = start + 1;
    if kind == Kind::Formatting {
        while let Some(&b) = bytes.get(pos) {
            match b {
                b'}' => return Ok(pos),
                b'{' | b'"' | b'\r' | b'\n' => break,
                _ => pos += source_scalar(source, pos)?.len_utf8(),
            }
        }
        return Err(
            Error::new(start, "invalid or unterminated format hole").with_excerpt(start + 1)
        );
    }
    let mut braces = 0usize;
    while let Some(&b) = bytes.get(pos) {
        if let Some(width) = block_comments
            .then(|| interpolation_brace_opener(&bytes[pos..]))
            .flatten()
        {
            braces += 1;
            pos += width;
            continue;
        }
        let next = match b {
            _ if bytes[pos..].starts_with(b"--")
                || block_comments && bytes[pos..].starts_with(b"{-") =>
            {
                source_comment_end(source, pos)?
            }
            b'}' if braces == 0 => return Ok(pos),
            b'}' => {
                braces -= 1;
                pos + 1
            }
            b'{' => {
                braces += 1;
                pos + 1
            }
            _ if self::kind(&bytes[pos..]).is_some() => {
                let nested = self::kind(&bytes[pos..]).expect("recognized text prefix");
                scan_inner(source, pos, nested, block_comments, level + 1, &mut |_| {})?.end
            }
            b'#' => {
                // A hash run without a quote cannot hide an expression brace.
                // Skip such runs once, not once per hash.
                let hashes = bytes[pos..].iter().take_while(|&&b| b == b'#').count();
                if let Some(end) = special_string_end(source, pos) {
                    end?
                } else {
                    pos + hashes
                }
            }
            b'"' if !multiline
                && bytes[pos + 1..]
                    .iter()
                    .copied()
                    .find(|&byte| !matches!(byte, b' ' | b'\t'))
                    .is_none_or(|byte| matches!(byte, b'\r' | b'\n')) =>
            {
                // A trailing apparent outer quote cannot introduce a
                // complete inner literal on this line. Point at the field
                // opener, rather than blaming the line break or EOF.
                return Err(unclosed_field(start, false));
            }
            b'"' => match special_string_end(source, pos) {
                Some(end) => end?,
                None => literal_end(source, pos, b)?,
            },
            b'\'' => literal_end(source, pos, b)?,
            b'\r' | b'\n' => pos + line_break_len(bytes, pos),
            b'\t' => pos + 1,
            _ => pos + source_scalar(source, pos)?.len_utf8(),
        };
        if !multiline && source[pos..next].contains(['\r', '\n']) {
            return Err(
                Error::new(pos, "single-line text template cannot contain a line break")
                    .with_excerpt(pos + 1),
            );
        }
        pos = next;
    }
    Err(unclosed_field(start, multiline))
}

pub(super) fn decode_text(
    source: &str,
    part: Range<usize>,
    margin: Option<usize>,
) -> Result<String, Error> {
    let bytes = source.as_bytes();
    let mut result = String::with_capacity(part.len());
    let mut pos = part.start;
    while pos < part.end {
        if let Some(margin) = margin {
            if pos > 0 && matches!(bytes[pos - 1], b'\r' | b'\n') {
                let start = pos;
                while pos < part.end && pos - start < margin && bytes[pos] == b' ' {
                    pos += 1;
                }
                if pos == part.end {
                    break;
                }
            }
        }
        match bytes[pos] {
            b'\\' => {
                let (next, ch) = escape(bytes, pos)?;
                result.push(ch);
                pos = next;
            }
            b'\t' | b'\n' | b'\r' => {
                result.push(char::from(bytes[pos]));
                pos += 1;
            }
            brace @ (b'{' | b'}') => {
                result.push(char::from(brace));
                pos += 2;
            }
            _ => {
                let ch = source_scalar(source, pos)?;
                result.push(ch);
                pos += ch.len_utf8();
            }
        }
    }
    Ok(result)
}
