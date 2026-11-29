use crate::Error;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub text: String,
    pub start: usize,
    /// Exclusive byte offset.
    pub end: usize,
}

/// Recognize the adjacent prefix of a parenthesized anonymous tacit
/// function. Keep its ordinary punctuation tokens so delimiter tracking,
/// source spans, and legacy symbol disambiguation need no new token kind.
/// The parser checks the arity value, including suffixes and bounds.
pub(crate) fn compact_tacit_prefix(amp: &Token, following: &[Token]) -> Option<usize> {
    let [first, rest @ ..] = following else {
        return None;
    };
    if amp.text != "&" || amp.end != first.start {
        return None;
    }
    if first.text == "(" {
        return Some(1);
    }
    let [colon, open, ..] = rest else {
        return None;
    };
    (first
        .text
        .trim_start_matches('-')
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_digit)
        && colon.text == ":"
        && first.end == colon.start
        && open.text == "("
        && colon.end == open.start)
        .then_some(3)
}

/// Is this particular opening parenthesis the end of a compact prefix?
pub(crate) fn compact_tacit_opening(tokens: &[Token], open: usize) -> bool {
    [1, 3].into_iter().any(|width| {
        open.checked_sub(width).is_some_and(|amp| {
            compact_tacit_prefix(&tokens[amp], &tokens[amp + 1..=open]) == Some(width)
        })
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delimiter {
    Brace,
    Bracket,
    Paren,
}

impl Delimiter {
    pub(crate) fn opening(text: &str) -> Option<Self> {
        match text {
            "{" | "!{" | "!^{" | "#{" | "{." | "?{" | ".{" | "|{" | "^{" | "&{" => {
                Some(Self::Brace)
            }
            "[" | "#[" => Some(Self::Bracket),
            "(" => Some(Self::Paren),
            _ => None,
        }
    }

    pub(crate) fn closing(text: &str) -> Option<Self> {
        match text {
            "}" => Some(Self::Brace),
            "]" => Some(Self::Bracket),
            ")" => Some(Self::Paren),
            _ => None,
        }
    }
}

pub(crate) fn is_ident(s: &str) -> bool {
    let mut bytes = s.bytes();
    bytes.next().is_some_and(ident_start) && bytes.all(ident_continue)
}

// Canonical candidates are longest-first within each first byte.
fn pre_signa_symbol_at(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"@>") {
        if let Some(previous) = crate::builtins::historical_modifier_at(bytes) {
            return Some(previous);
        }
    }
    let candidates: &[&str] = match bytes.first().copied()? {
        b'!' => &["!^{", "!>", "!{", "!"],
        b'#' => &["#:", "#[", "#{", "#"],
        b'$' => &["$"],
        b'%' => &["%"],
        b'&' => &["&&/", "&&", "&:", "&{", "&"],
        b'(' => &["("],
        b')' => &[")"],
        b'*' => &["*/", "*:", "*=", "*?", "*.", "**", "*"],
        b'+' => &["+//", "+/", "+:", "+"],
        b',' => &[",.", ","],
        b'-' => &["-:", "->", "-"],
        b'.' => &["..", ".:", ".{", "."],
        b'/' => &["//", "/:", "/=", "/"],
        b':' => &[":#", "::", ":=", ":]", ":"],
        b';' => &[";"],
        b'<' => &["</", "<:", "<<", "<=", "<@", "<"],
        b'=' => &["=.", "=:", "==", "=>", "="],
        b'>' => &[">/", ">:", ">=", ">>", ">"],
        b'?' => &["?!", "?+", "?/", "?0", "?1", "?:", "?=", "??", "?{", "?"],
        b'@' => &[
            "@::", "@>>", "@>/", "@:", "@>", "@@", "@.", "@*", "@?", "@/", "@,", "@&", "@",
        ],
        b'[' => &["[:", "["],
        b'\\' => &["\\:", "\\"],
        b']' => &["]"],
        b'^' => &["^{", "^:", "^?", "^=", "^/", "^0", "^1", "^+", "^"],
        b'{' => &["{.", "{"],
        b'|' => &["||/", "|{", "||", "|:", "|"],
        b'}' => &["}"],
        b'~' => &["~/", "~:", "~=", "~"],
        _ => return None,
    };
    candidates
        .iter()
        .copied()
        .find(|op| bytes.starts_with(op.as_bytes()))
}

fn canonical_symbol_at<const NEIGHBORHOODS: bool>(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"@") && matches!(bytes.get(1), Some(b'~' | b'*' | b'#')) {
        if let Some(modifier) = crate::builtins::signa_modifier_at(bytes) {
            return Some(modifier);
        }
    }
    if matches!(bytes, [b'@', b'[' | b'>', ..]) {
        if let Some(operator) = crate::builtins::VICINIA_SYMBOLS
            .iter()
            .copied()
            .find(|op| bytes.starts_with(op.as_bytes()))
        {
            return Some(operator);
        }
    }
    if NEIGHBORHOODS {
        if let Some(operator) = neighborhood_symbol_at(bytes) {
            return Some(operator);
        }
    }
    if matches!(bytes, [b'@', b'>' | b'/', ..]) {
        if let Some(operator) = crate::builtins::COMPOSITIO_SYMBOLS
            .iter()
            .copied()
            .find(|op| bytes.starts_with(op.as_bytes()))
        {
            return Some(operator);
        }
    }
    tensor_symbol_at(bytes).or_else(|| pre_signa_symbol_at(bytes))
}

fn neighborhood_symbol_at(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [b'@', b']', b'[', ..] => Some("@]["),
        [b'@', b']', ..] => Some("@]"),
        // @[] has already won longest match. Admit the shorter @[ only
        // at an operand boundary, preserving old @[1z] and the checked
        // tacit application @[: 1n (apply the take callback to 1n).
        [b'@', b'[', rest @ ..]
            if rest
                .first()
                .is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b')' | b'}' | b','))
                || rest.starts_with(b"--") =>
        {
            Some("@[")
        }
        _ => None,
    }
}

fn tensor_symbol_at(bytes: &[u8]) -> Option<&'static str> {
    // Admit new compounds only under canonical policy: a historical
    // `#.field` means cardinality applied to a projection, for example.
    // The attached structural table type `#.{ ... }` is not a compound.
    if bytes.starts_with(b"#.{") || !matches!(bytes, [b'#', ..] | [b'*', b'/', ..]) {
        return None;
    }
    crate::builtins::TENSOR_SYMBOLS
        .iter()
        .copied()
        .find(|op| bytes.starts_with(op.as_bytes()))
}

// The compatibility scanner recognizes older compact boundaries for migration.
// Outside the exceptions, use the pre-Signa inventory.
fn symbol_at(bytes: &[u8]) -> Option<&'static str> {
    Some(match bytes.first().copied()? {
        // Preserve compact multiplication followed by a selector, an
        // existing dot compound, or an existing star compound. Two bare
        // adjacent multiplications now need whitespace to distinguish `**`.
        b'*' if bytes.get(1) == Some(&b'.')
            && (symbol_at(&bytes[1..]).is_some_and(|op| op.len() > 1)
                || bytes
                    .get(2)
                    .is_some_and(|b| ident_start(*b) || b.is_ascii_digit())) =>
        {
            "*"
        }
        b'*' if bytes.get(1) == Some(&b'*')
            && matches!(bytes.get(2), Some(b'/' | b':' | b'=' | b'?')) =>
        {
            "*"
        }
        // A tuple comma may already be adjacent to a selector or an
        // existing dot compound; retain that lexical boundary.
        b',' if bytes.get(1) == Some(&b'.')
            && (symbol_at(&bytes[1..]).is_some_and(|op| op.len() > 1)
                || bytes
                    .get(2)
                    .is_some_and(|b| ident_start(*b) || b.is_ascii_digit())) =>
        {
            ","
        }
        // Preserve compact ordinary application to an existing compound
        // operand or selector: @.field, @.1, @?{, @?!, and similar forms.
        // New star compounds do not split old compact tacit `@**` or `@*.`.
        // Separate `@*` from the new builtin atom when using it in a fork.
        b'@' if matches!(bytes.get(1), Some(b'.' | b'?' | b'*' | b'/' | b','))
            && (symbol_at(&bytes[1..])
                .is_some_and(|op| op.len() > 1 && !matches!(op, "*." | "**"))
                || bytes[1] == b'.'
                    && bytes
                        .get(2)
                        .is_some_and(|b| ident_start(*b) || b.is_ascii_digit())) =>
        {
            "@"
        }
        // The new product sign is separated from its operands. Keep old
        // compact reference/application forms such as @&f, @&. and @&,.
        b'@' if bytes.get(1) == Some(&b'&') => {
            if bytes.get(2).is_none_or(|b| {
                b.is_ascii_whitespace()
                    || matches!(b, b';' | b')' | b']' | b'}')
                    || (*b == b',' && symbol_at(&bytes[2..]) == Some(","))
            }) {
                "@&"
            } else {
                "@"
            }
        }
        // Only reserve complete result constructor tokens. The prefix
        // exponentiation alias can still be adjacent to a larger numeral,
        // a suffixed literal or a pre-existing compound plus operator.
        b'^' if matches!(bytes.get(1), Some(b'0' | b'1'))
            && bytes
                .get(2)
                .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.')) =>
        {
            "^"
        }
        b'^' if bytes.get(1) == Some(&b'+')
            && symbol_at(&bytes[1..]).is_some_and(|op| op.len() > 1) =>
        {
            "^"
        }
        // Keep a conversion following the separator available without
        // whitespace, just as before `|:` became a callable spelling.
        b'|' if bytes.get(1) == Some(&b':')
            && (symbol_at(&bytes[1..]).is_some_and(|op| op.len() > 1)
                || matches!(bytes.get(2), Some(b'n' | b'z' | b'q' | b'd' | b'r'))
                    && bytes.get(3).is_none_or(|b| !ident_continue(*b))
                    && !(bytes.get(3) == Some(&b'.')
                        && bytes.get(4).is_some_and(|b| ident_start(*b)))) =>
        {
            "|"
        }
        _ => return pre_signa_symbol_at(bytes),
    })
}

/// An adjacent historical token pair needs a space to survive longest match.
pub(crate) fn legacy_boundary(source: &str, left: &Token, right: &Token) -> bool {
    migration_boundary(source, left, right, true)
}

pub(crate) fn migration_boundary(source: &str, left: &Token, right: &Token, signa: bool) -> bool {
    left.end == right.start && {
        let head = &source.as_bytes()[left.start..];
        let compound = if signa {
            canonical_symbol_at::<true>(head)
        } else {
            pre_signa_symbol_at(head)
        };
        compound.is_some_and(|canonical| canonical.len() > left.text.len())
    }
}

fn ident_start(b: u8) -> bool {
    b.is_ascii_lowercase()
}

fn ident_continue(b: u8) -> bool {
    ident_start(b) || b.is_ascii_digit() || b == b'_'
}

fn take_while(bytes: &[u8], mut i: usize, pred: impl Fn(u8) -> bool) -> usize {
    while bytes.get(i).copied().is_some_and(&pred) {
        i += 1;
    }
    i
}

pub(super) fn escape(bytes: &[u8], start: usize) -> Result<(usize, char), Error> {
    let code = bytes
        .get(start + 1)
        .copied()
        .ok_or_else(|| Error::new(start, "unterminated escape").with_excerpt(start + 1))?;
    match code {
        b'\\' | b'"' | b'\'' => Ok((start + 2, code as char)),
        b'n' => Ok((start + 2, '\n')),
        b'r' => Ok((start + 2, '\r')),
        b't' => Ok((start + 2, '\t')),
        b'0' => Ok((start + 2, '\0')),
        b'u' if bytes.get(start + 2) == Some(&b'{') => {
            let hex_start = start + 3;
            let i = take_while(bytes, hex_start, |b| b.is_ascii_hexdigit());
            if i == hex_start || bytes.get(i) != Some(&b'}') {
                return Err(Error::new(start, "expected Unicode escape \\u{hex}"));
            }
            let mut scalar = 0u32;
            for &digit in &bytes[hex_start..i] {
                scalar = scalar
                    .checked_mul(16)
                    .and_then(|n| n.checked_add((digit as char).to_digit(16).unwrap()))
                    .ok_or_else(|| Error::new(start, "Unicode escape does not encode a scalar"))?;
            }
            char::from_u32(scalar)
                .map(|c| (i + 1, c))
                .ok_or_else(|| Error::new(start, "Unicode escape does not encode a scalar"))
        }
        _ => {
            // The unknown escape's next scalar may use more than one byte.
            let end = take_while(bytes, start + 2, |b| b & 0xc0 == 0x80);
            Err(Error::new(start, "unknown escape").with_excerpt(end))
        }
    }
}

fn bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

fn bidi_error(start: usize, scalar: char) -> Error {
    Error::new(
        start,
        "unescaped bidirectional control character; use a Unicode escape in a string or character literal",
    )
    .with_excerpt(start + scalar.len_utf8())
}

pub(super) fn source_scalar(source: &str, start: usize) -> Result<char, Error> {
    let scalar = source[start..]
        .chars()
        .next()
        .expect("scanner is on a scalar");
    if bidi_control(scalar) {
        return Err(bidi_error(start, scalar));
    }
    if scalar.is_control() {
        return Err(Error::new(start, "unescaped control character in literal")
            .with_excerpt(start + scalar.len_utf8()));
    }
    Ok(scalar)
}

fn literal_end(source: &str, start: usize, quote: u8) -> Result<usize, Error> {
    let bytes = source.as_bytes();
    let mut i = start + 1;
    let mut count = 0;
    while let Some(&b) = bytes.get(i) {
        if b == quote {
            if quote == b'\'' && count != 1 {
                return Err(Error::new(
                    start,
                    "character literal must contain exactly one Unicode scalar",
                ));
            }
            return Ok(i + 1);
        }
        if b.is_ascii_control() {
            return Err(Error::new(i, "unescaped control character in literal").with_excerpt(i + 1));
        }
        i = if b == b'\\' {
            escape(bytes, i)?.0
        } else if b.is_ascii() {
            i + 1
        } else {
            i + source_scalar(source, i)?.len_utf8()
        };
        count += 1;
    }
    Err(Error::new(start, "unterminated literal"))
}

// The lexer already validated the UTF-8 spelling and scalar count.
pub(crate) fn decode_literal(token: &Token) -> Result<String, Error> {
    let text = &token.text[1..token.text.len() - 1];
    if !text.contains('\\') {
        return Ok(text.to_owned());
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(slash) = text[i..].find('\\') {
        let at = i + slash;
        out.push_str(&text[i..at]);
        let (next, c) =
            escape(text.as_bytes(), at).map_err(|err| err.offset_by(token.start + 1))?;
        out.push(c);
        i = next;
    }
    out.push_str(&text[i..]);
    Ok(out)
}

fn numeral_end(bytes: &[u8], start: usize) -> Result<usize, Error> {
    let digit_start = start + usize::from(bytes[start] == b'-');
    let digit_end = take_while(bytes, digit_start, |b| b.is_ascii_digit());
    let mut i = digit_end;
    let fractional =
        bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
    if fractional {
        i = take_while(bytes, i + 1, |b| b.is_ascii_digit());
    }
    let has_exponent = bytes.get(i) == Some(&b'e');
    if has_exponent {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exponent_start = i;
        i = take_while(bytes, i, |b| b.is_ascii_digit());
        if exponent_start == i || bytes.get(i) != Some(&b'r') {
            return Err(Error::new(
                start,
                "scientific notation requires an exponent and r suffix",
            ));
        }
    }
    if let Some(&suffix) = bytes.get(i) {
        if matches!(suffix, b'n' | b'z' | b'q' | b'd' | b'r' | b'b') {
            if (fractional && matches!(suffix, b'n' | b'z' | b'b'))
                || (suffix == b'b'
                    && (digit_start != start
                        || digit_end != start + 1
                        || !matches!(bytes[start], b'0' | b'1')))
                || (suffix == b'n' && digit_start != start)
            {
                return Err(
                    Error::new(start, "invalid numeric literal for suffix").with_excerpt(i + 1)
                );
            }
            i += 1;
        }
    }
    if bytes
        .get(i)
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        return Err(Error::new(i, "expected a token boundary after numeral"));
    }
    Ok(i)
}

pub fn lex(source: &str) -> Result<Vec<Token>, Error> {
    lex_with(source, symbol_at)
}

/// Scan using canonical longest-match punctuation; adjacent independent
/// operators must be separated explicitly. Historical source may require
/// migration before using this token stream.
pub fn lex_canonical(source: &str) -> Result<Vec<Token>, Error> {
    lex_with(source, canonical_symbol_at::<true>)
}

/// Keep the canonical 0.47 compounds, but not Vicinitas neighborhoods.
pub(crate) fn lex_vicinia(source: &str) -> Result<Vec<Token>, Error> {
    lex_with(source, canonical_symbol_at::<false>)
}

/// A legacy list opener would be subsumed by the new prefix operator.
/// Call only on adjacent token pairs from the canonical 0.47 scanner.
pub(crate) fn vicinitas_boundary(source: &str, left: &Token, right: &Token) -> bool {
    left.text == "@"
        && right.text == "["
        && left.end == right.start
        && canonical_symbol_at::<true>(&source.as_bytes()[left.start..]) == Some("@[")
}

/// The Ordo token stream is retained so migration never has to guess
/// whether an old adjacent span was a modifier or two separate tokens.
pub(crate) fn lex_ordo(source: &str) -> Result<Vec<Token>, Error> {
    lex_with(source, pre_signa_symbol_at)
}

fn lex_with(
    source: &str,
    symbol: impl Fn(&[u8]) -> Option<&'static str>,
) -> Result<Vec<Token>, Error> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"--") {
            let start = i + 2;
            i = take_while(bytes, start, |b| !matches!(b, b'\r' | b'\n'));
            let comment = &source[start..i];
            if !comment.is_ascii() {
                if let Some((offset, scalar)) =
                    comment.char_indices().find(|&(_, c)| bidi_control(c))
                {
                    return Err(bidi_error(start + offset, scalar));
                }
            }
            continue;
        }
        let start = i;
        i = match b {
            b'"' => literal_end(source, start, b'"')?,
            b'\'' => {
                if bytes.get(i + 1).is_some_and(|b| ident_start(*b)) {
                    let end = take_while(bytes, i + 2, ident_continue);
                    if bytes
                        .get(end)
                        .is_none_or(|b| b.is_ascii() && !matches!(b, b'\'' | b'\\'))
                    {
                        return Err(Error::new(
                            start,
                            format!(
                                "apostrophe-prefixed type variables are retired; use `~{}`",
                                &source[start + 1..end]
                            ),
                        )
                        .with_excerpt(end));
                    }
                }
                literal_end(source, i, b'\'')?
            }
            b'0'..=b'9' => numeral_end(bytes, i)?,
            b'-' if bytes.get(i + 1).is_some_and(u8::is_ascii_digit) => numeral_end(bytes, i)?,
            b'a'..=b'z' => {
                let mut end = take_while(bytes, i + 1, ident_continue);
                if bytes.get(end) == Some(&b'.') {
                    if bytes.get(end + 1).is_some_and(|b| ident_start(*b)) {
                        end = take_while(bytes, end + 2, ident_continue);
                    } else if bytes.get(end + 1) == Some(&b'@')
                        && symbol(&bytes[end + 1..]) == Some(crate::builtins::WINDOW_MAP)
                    {
                        // A symbolic native member is qualified exactly like a
                        // named one. Only the canonical scanner recognizes it;
                        // resolution still checks which namespace was imported.
                        end += 1 + crate::builtins::WINDOW_MAP.len();
                    }
                }
                end
            }
            b'_' => {
                if bytes.get(i + 1).is_some_and(|b| ident_continue(*b)) {
                    return Err(Error::new(i, "wildcard _ must stand alone"));
                }
                i + 1
            }
            b'.' if bytes.get(i + 1).is_some_and(|b| ident_start(*b)) => {
                take_while(bytes, i + 2, ident_continue)
            }
            b'.' if bytes.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                take_while(bytes, i + 2, |b| b.is_ascii_digit())
            }
            _ if !b.is_ascii() => {
                let scalar = source[start..]
                    .chars()
                    .next()
                    .expect("scanner is on a scalar");
                if bidi_control(scalar) {
                    return Err(bidi_error(start, scalar));
                }
                return Err(Error::new(
                    start,
                    "non-ASCII source is only permitted in literals and comments",
                )
                .with_excerpt(start + scalar.len_utf8()));
            }
            _ => {
                let op = symbol(&bytes[i..]).ok_or_else(|| {
                    Error::new(i, format!("unexpected byte {:?}", b as char)).with_excerpt(i + 1)
                })?;
                if matches!(op, "+//" | "?/" | "~/" | "~:") {
                    return Err(
                        Error::new(i, format!("retired operator {op}")).with_excerpt(i + op.len())
                    );
                }
                i + op.len()
            }
        };
        tokens.push(Token {
            text: source[start..i].to_owned(),
            start,
            end: i,
        });
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(s: &str) -> Vec<String> {
        lex(s).unwrap().into_iter().map(|t| t.text).collect()
    }

    #[test]
    fn result_tokens_preserve_existing_compact_compounds_and_longer_exponent_bases() {
        assert_eq!(
            parts("^12 ^1q ^0.5q ^1..3 ^+/ ^+: a^z ^0 ^1 ^+"),
            [
                "^", "12", "^", "1q", "^", "0.5q", "^", "1", "..", "3", "^", "+/", "^", "+:", "a",
                "^", "z", "^0", "^1", "^+"
            ],
        );
    }

    #[test]
    fn all_symbol_spellings_dispatch_without_truncation() {
        for op in [
            "&&/", "||/", "+//", "?/", "~/", "~:", "!^{", "!{", "?{", ".{", "|{", "{.", "@@", "<<",
            ">>", ":=", "::", "->", "&&", "||", "?:", "@:", "=:", ">:", "<:", "*=", "*?", "=.",
            "+:", ":#", "#:", "/:", "\\:", "!>", "<@", "@>", "//", "-:", "^/", "<=", ">=", "/=",
            "==", "~=", "..", "&:", "*:", "*.", "**", ".:", "[:", "+/", "*/", ">/", "</", "?0",
            "?1", "?+", "??", "?!", "?=", "#[", "#{", "(", ")", "{", "}", "[", "]", ",", ";", ":",
            "!", "?", "@", "&", "|", "+", "-", "*", "/", "%", "^", "<", ">", "=", "~", "#", "\\",
            "$",
        ] {
            assert_eq!(symbol_at(op.as_bytes()), Some(op), "{op}");
        }
    }

    #[test]
    fn star_compounds_preserve_established_compact_selector_and_operator_boundaries() {
        assert_eq!(
            parts("*.f *.1 *.. *.: *.{ **/ **: **= **?"),
            [
                "*", ".f", "*", ".1", "*", "..", "*", ".:", "*", ".{", "*", "*/", "*", "*:", "*",
                "*=", "*", "*?"
            ]
        );
        assert_eq!(
            parts("*. ** @** @*. @* ** @* *. @@&** @@&*. @&^/ z^?q"),
            [
                "*.", "**", "@*", "*", "@*", ".", "@*", "**", "@*", "*.", "@@", "&", "**", "@@",
                "&", "*.", "@", "&", "^/", "z", "^?", "q"
            ]
        );
    }

    #[test]
    fn maximal_munch_and_spans() {
        let s =
            "!{ ?{ .{ |{ $ {. @@ << := &&/ && ?: @: =: >: <: *= *? =. +: # :# #: /: \\: !> :: :n";
        let tokens = lex(s).unwrap();
        assert_eq!(
            parts(s),
            [
                "!{", "?{", ".{", "|{", "$", "{.", "@@", "<<", ":=", "&&/", "&&", "?:", "@:", "=:",
                ">:", "<:", "*=", "*?", "=.", "+:", "#", ":#", "#:", "/:", "\\:", "!>", "::", ":",
                "n"
            ]
        );
        assert!(tokens.iter().all(|t| t.text == s[t.start..t.end]));
    }

    #[test]
    fn tensor_compounds_only_change_canonical_token_boundaries() {
        let s = "#.field #.1 #* */. */: */# */ #. #* #.{";
        let canonical = lex_canonical(s).unwrap();
        let historical = lex(s).unwrap();
        assert_eq!(
            canonical
                .iter()
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>(),
            ["#.", "field", "#.", "1", "#*", "*/.", "*/:", "*/#", "*/", "#.", "#*", "#", ".{"]
        );
        assert_eq!(
            historical
                .iter()
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>(),
            [
                "#", ".field", "#", ".1", "#", "*", "*/", ".", "*/", ":", "*/", "#", "*/", "#",
                ".", "#", "*", "#", ".{"
            ]
        );
        assert!(canonical
            .iter()
            .chain(&historical)
            .all(|t| s[t.start..t.end] == t.text));
        for spelling in crate::builtins::TENSOR_SYMBOLS {
            let parts = lex_canonical(spelling).unwrap();
            assert_eq!(parts.len(), 1);
            assert_eq!(&parts[0].text, spelling);
        }
    }

    #[test]
    fn numbers_symbols_and_comments() {
        assert_eq!(
            parts("1..3 -2 - 2 1 -- comment\n// .2 0.2 12.50d 1e-3r 0b ?0"),
            [
                "1", "..", "3", "-2", "-", "2", "1", "//", ".2", "0.2", "12.50d", "1e-3r", "0b",
                "?0"
            ]
        );
        assert!(lex("1e-3").is_err());
        assert!(lex("2b").is_err());
        assert!(lex("+// [1 2]").is_err());
        assert!(lex("Upper").is_err());
        assert!(lex("-- Montréal").unwrap().is_empty());
    }

    #[test]
    fn raw_strings_characters_and_names() {
        let s = r#"~a 'x' '\n' "\u{e9}--" m.f .name _"#;
        assert_eq!(
            parts(s),
            [
                "~",
                "a",
                "'x'",
                r"'\n'",
                r#""\u{e9}--""#,
                "m.f",
                ".name",
                "_"
            ]
        );
        for bad in [r#""\u{d800}""#, r#""\x""#, "'xy'", "_name", "\"no close"] {
            assert!(lex(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn direct_unicode_and_escapes_keep_byte_spans_and_scalars() {
        let source = "-- Reykjavík\r\n\"é\\n日本語\" '𐐷' \"\\u{202e}\"";
        for tokens in [lex(source).unwrap(), lex_canonical(source).unwrap()] {
            assert_eq!(tokens.len(), 3);
            for token in &tokens {
                assert_eq!(token.text, source[token.start..token.end]);
            }
            for (token, decoded) in tokens.iter().zip(["é\n日本語", "𐐷", "\u{202e}"]) {
                assert_eq!(decode_literal(token).unwrap(), decoded);
            }
        }
        let error = lex("x := \"é\u{202e}\"").unwrap_err();
        assert_eq!(error.start, 8);
        assert_eq!(error.context().unwrap().primary.end, 11);
        let error = lex("x := \"\\é\"").unwrap_err();
        assert_eq!(error.context().unwrap().primary.end, 9);
    }

    #[test]
    fn caret_forms_preserve_power_root_and_spans() {
        let input = "^{ ^: ^? ^= ^/ ^0 ^1 ^+ ^";
        let t = lex(input).unwrap();
        assert_eq!(
            t.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
            ["^{", "^:", "^?", "^=", "^/", "^0", "^1", "^+", "^"]
        );
        assert!(t.iter().all(|t| input[t.start..t.end] == t.text));
    }
    #[test]
    fn wide_exact_literals_are_lossless_lexemes() {
        let source="170141183460469231731687303715884105728 -170141183460469231731687303715884105729z 1234567890123456789012345678901234567890.00000d 0.000d";
        let ts = lex(source).unwrap();
        assert_eq!(ts.len(), 4);
        assert!(ts.iter().all(|t| t.text == source[t.start..t.end]));
        assert_eq!(
            ts[2].text,
            "1234567890123456789012345678901234567890.00000d"
        );
        assert_eq!(ts[3].text, "0.000d");
        for malformed in [
            "340282366920938463463374607431768211456suffix",
            "-340282366920938463463374607431768211456n",
            "340282366920938463463374607431768211456e1q",
            "340282366920938463463374607431768211456.0z",
            "340282366920938463463374607431768211456_0",
            "340282366920938463463374607431768211456é",
        ] {
            assert!(lex(malformed).is_err(), "{malformed}");
        }
    }

    #[test]
    fn window_compounds_are_canonical_without_consuming_sequence_delimiters() {
        let source = "@[] @>[] arr.@[] a.@[] @[1z] @ [] &a.@[] a.@[1z]";
        let canonical = lex_canonical(source).unwrap();
        assert_eq!(
            canonical
                .iter()
                .map(|token| token.text.as_str())
                .collect::<Vec<_>>(),
            [
                "@[]", "@>[]", "arr.@[]", "a.@[]", "@", "[", "1z", "]", "@", "[", "]", "&",
                "a.@[]", "a", ".", "@", "[", "1z", "]",
            ]
        );
        for token in &canonical {
            assert_eq!(&source[token.start..token.end], token.text);
        }
        let old = "@[] @>[] arr.@[]";
        for legacy in [lex(old).unwrap(), lex_ordo(old).unwrap()] {
            assert_eq!(
                legacy
                    .iter()
                    .map(|token| token.text.as_str())
                    .collect::<Vec<_>>(),
                ["@", "[", "]", "@>", "[", "]", "arr", ".", "@", "[", "]"]
            );
            assert!(legacy_boundary(old, &legacy[0], &legacy[1]));
        }
    }

    #[test]
    fn neighborhood_symbols_respect_longest_match_and_old_bracket_adjacencies() {
        let source = "@[] @>[] @[ @] @][ @] [ @[1z] @[: &@[) &@[, &@[} @[-- comment\n&@[";
        let canonical = lex_canonical(source).unwrap();
        assert_eq!(
            canonical
                .iter()
                .map(|token| token.text.as_str())
                .collect::<Vec<_>>(),
            [
                "@[]", "@>[]", "@[", "@]", "@][", "@]", "[", "@", "[", "1z", "]", "@", "[:", "&",
                "@[", ")", "&", "@[", ",", "&", "@[", "}", "@[", "&", "@[",
            ]
        );
        assert!(canonical
            .iter()
            .all(|token| source[token.start..token.end] == token.text));

        let old = "@[ @] @][ @[:";
        for legacy in [lex(old).unwrap(), lex_ordo(old).unwrap()] {
            assert_eq!(
                legacy
                    .iter()
                    .map(|token| token.text.as_str())
                    .collect::<Vec<_>>(),
                ["@", "[", "@", "]", "@", "]", "[", "@", "[:"]
            );
            assert!(!legacy_boundary(old, &legacy[7], &legacy[8]));
        }
    }

    #[test]
    fn tacit_tokens_keep_projection_qualified_name_and_numeral_boundaries() {
        let source = "&{ @. (lib.f) . @* &.cost .1 @? .{ .: .. 1.20d } &.";
        let tokens = lex(source).unwrap();
        let terms: Vec<_> = tokens.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(
            terms,
            [
                "&{", "@.", "(", "lib.f", ")", ".", "@*", "&", ".cost", ".1", "@?", ".{", ".:",
                "..", "1.20d", "}", "&", "."
            ]
        );
        assert!(tokens.iter().all(|t| t.text == source[t.start..t.end]));
    }

    #[test]
    fn retired_type_marker_has_migration_hint_without_affecting_characters() {
        let error = lex("x:'key_2").unwrap_err();
        assert_eq!(error.start, 2);
        assert!(error.message.contains("use `~key_2`"));
        assert!(lex("'a' '\\n' '\\u{e9}'").is_ok());
        assert_eq!(parts("~n ~ n ~="), ["~", "n", "~", "n", "~="]);
    }

    #[test]
    fn symbolic_sequence_aliases_respect_existing_compact_token_boundaries() {
        assert_eq!(
            parts("[: :] sect ,. |: @/"),
            ["[:", ":]", "sect", ",.", "|:", "@/"]
        );
        assert_eq!(
            parts("(x,.field) (x,.1) (x,.{ y := 1; }) (x,..1z 3z) (x,.: 1n xs)"),
            [
                "(", "x", ",", ".field", ")", "(", "x", ",", ".1", ")", "(", "x", ",", ".{", "y",
                ":=", "1", ";", "}", ")", "(", "x", ",", "..", "1z", "3z", ")", "(", "x", ",",
                ".:", "1n", "xs", ")"
            ]
        );
        assert_eq!(
            parts("|:q |:n |:d |: q @// @/= @/: @ / @/"),
            [
                "|", ":", "q", "|", ":", "n", "|", ":", "d", "|:", "q", "@", "//", "@", "/=", "@",
                "/:", "@", "/", "@/"
            ]
        );
    }
}
