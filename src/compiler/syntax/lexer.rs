use super::text_template;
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
            "{" | "!{" | "!^{" | "#{" | "{." | "?{" | ".{" | "|{" | "|>{" | "|>>{" | "^{"
            | "&{" | ".={" | ".@{" => Some(Self::Brace),
            "[" | "#[" | "[|" => Some(Self::Bracket),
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

pub(crate) fn compact_pipeline_edge(left: &Token, right: &Token) -> bool {
    matches!(left.text.as_str(), "|" | "|>" | "|>>") && right.text == "("
}

/// Authored semicolons immediately inside a comprehension or compact
/// pipeline. Lexical candidates only: the parser checks stage grammar.
pub(crate) fn stage_separators(
    tokens: &[Token],
    canonical: bool,
    compact_pipelines: bool,
) -> std::collections::HashSet<usize> {
    let mut stack = Vec::new();
    let mut stages = std::collections::HashSet::new();
    for (i, token) in tokens.iter().enumerate() {
        if let Some(delimiter) = Delimiter::opening(&token.text) {
            let candidate = match token.text.as_str() {
                "#[" | "[|" => true,
                "#{" => canonical,
                "(" if canonical && compact_pipelines => i.checked_sub(1).is_some_and(|j| {
                    tokens[j].end == token.start && compact_pipeline_edge(&tokens[j], token)
                }),
                "[" => !i
                    .checked_sub(1)
                    .is_some_and(|j| tokens[j].text == "array" && tokens[j].end == token.start),
                _ => false,
            };
            stack.push((delimiter, candidate));
        } else if let Some(end) = Delimiter::closing(&token.text) {
            if stack.pop().is_none_or(|(open, _)| open != end) {
                stack.clear();
            }
        } else if token.text == ";" && stack.last().is_some_and(|(_, candidate)| *candidate) {
            stages.insert(token.start);
        }
    }
    stages
}

pub(crate) fn is_ident(s: &str) -> bool {
    let mut bytes = s.bytes();
    bytes.next().is_some_and(ident_start) && bytes.all(ident_continue)
}

pub(crate) const NOTATIO_SYMBOL: &str = "%%";

pub(crate) fn is_callable_name(name: &str) -> bool {
    is_ident(name) || name == NOTATIO_SYMBOL
}

/// A compound opener consumes its brace before a following minus can begin
/// a comment. The interpolation scanner must preserve that token boundary.
pub(super) fn interpolation_brace_opener(bytes: &[u8]) -> Option<usize> {
    let symbol = if bytes.starts_with(b".={") {
        ".={"
    } else if bytes.starts_with(b".@{") {
        ".@{"
    } else {
        canonical_symbol_at::<true, true>(bytes)?
    };
    (symbol != "{" && Delimiter::opening(symbol) == Some(Delimiter::Brace)).then_some(symbol.len())
}

// Group the reserved spelling only when it is the entire percent run.
// Longer compact sequences keep their independent primitive tokens.
fn notatio_at(bytes: &[u8], start: usize) -> bool {
    (start == 0 || bytes[start - 1] != b'%')
        && bytes.get(start..).is_some_and(|tail| {
            tail.starts_with(NOTATIO_SYMBOL.as_bytes())
                && tail.get(NOTATIO_SYMBOL.len()) != Some(&b'%')
        })
}

// Canonical candidates are longest-first within each first byte.
fn pre_signa_symbol_at(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"@>") {
        if let Some(previous) = crate::builtins::historical_modifier_at(bytes) {
            return Some(previous);
        }
    }
    // Keep adjacent larger or domain-suffixed numeric operands intact.
    if let [b'@', b'1', after @ ..] = bytes {
        if after
            .first()
            .is_none_or(|next| !next.is_ascii_alphanumeric() && !matches!(next, b'_' | b'.'))
        {
            return Some("@1");
        }
    }
    let candidates: &[&str] = match bytes.first().copied()? {
        b'!' => &["!^{", "!>", "!<", "!{", "!"],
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
        b'|' => &["|>>", "||/", "|>", "|{", "||", "|:", "|"],
        b'}' => &["}"],
        b'~' => &["~/", "~:", "~=", "~"],
        _ => return None,
    };
    candidates
        .iter()
        .copied()
        .find(|op| bytes.starts_with(op.as_bytes()))
}

fn canonical_symbol_at<const NEIGHBORHOODS: bool, const BLOCK_COMMENTS: bool>(
    bytes: &[u8],
) -> Option<&'static str> {
    crate::core::morphology::compound_at(bytes, NEIGHBORHOODS, BLOCK_COMMENTS)
        .or_else(|| pre_signa_symbol_at(bytes))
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
            canonical_symbol_at::<true, false>(head)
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

pub(super) fn literal_end(source: &str, start: usize, quote: u8) -> Result<usize, Error> {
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
fn decode_escapes(text: &str, base: usize) -> Result<String, Error> {
    if !text.contains('\\') {
        return Ok(text.to_owned());
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(slash) = text[i..].find('\\') {
        let at = i + slash;
        out.push_str(&text[i..at]);
        let (next, c) = escape(text.as_bytes(), at).map_err(|err| err.offset_by(base))?;
        out.push(c);
        i = next;
    }
    out.push_str(&text[i..]);
    Ok(out)
}

pub(super) const UNTERMINATED_MULTILINE_LITERAL: &str = "unterminated multiline string literal";

#[derive(Clone, Copy)]
struct StringFence {
    hashes: usize,
    quotes: usize,
}

impl StringFence {
    fn at(bytes: &[u8]) -> Option<Self> {
        let hashes = take_while(bytes, 0, |b| b == b'#');
        let quote = &bytes[hashes..];
        if quote.first() != Some(&b'"') {
            return None;
        }
        // Only a line-ending triple quote starts a block. In particular,
        // old adjacent ordinary strings such as ["""x"] remain unchanged.
        let quotes =
            if quote.starts_with(b"\"\"\"") && (quote.len() == 3 || line_break_len(quote, 3) > 0) {
                3
            } else if hashes > 0 {
                1
            } else {
                return None;
            };
        Some(Self { hashes, quotes })
    }

    fn width(self) -> usize {
        self.hashes + self.quotes
    }

    fn multiline(self) -> bool {
        self.quotes == 3
    }

    fn content_start(self, bytes: &[u8], start: usize) -> usize {
        let at = start + self.width();
        at + if self.multiline() {
            line_break_len(bytes, at)
        } else {
            0
        }
    }
}

pub(crate) fn line_break_len(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at..) {
        Some([b'\r', b'\n', ..]) => 2,
        Some([b'\r' | b'\n', ..]) => 1,
        _ => 0,
    }
}

/// Visit dedented text chunks without disturbing authored internal line breaks.
/// An empty line has no indentation requirement. Nonempty lines must have an
/// ASCII space prefix at least as wide as the closing fence's indentation.
pub(super) fn block_text(
    source: &str,
    start: usize,
    close: usize,
    mut each: impl FnMut(&str, usize) -> Result<(), Error>,
) -> Result<(), Error> {
    let closing_line = source[..close]
        .rfind(['\r', '\n'])
        .expect("block opener has a newline")
        + 1;
    let margin = close - closing_line;
    let end = closing_line
        - if source[..closing_line].ends_with("\r\n") {
            2
        } else {
            1
        };
    let mut at = start;
    while at < end {
        let line_end = source[at..end]
            .find(['\r', '\n'])
            .map_or(end, |offset| at + offset);
        let indent = take_while(source.as_bytes(), at, |b| b == b' ');
        if line_end > at && indent - at < margin {
            return Err(
                Error::new(indent, "multiline string content is underindented").with_excerpt(
                    source[indent..]
                        .chars()
                        .next()
                        .map_or(indent, |c| indent + c.len_utf8()),
                ),
            );
        }
        let chunk_start = line_end.min(at + margin);
        let chunk_end = if line_end < end {
            line_end + line_break_len(source.as_bytes(), line_end)
        } else {
            line_end
        };
        each(&source[chunk_start..chunk_end], chunk_start)?;
        at = chunk_end;
    }
    Ok(())
}

/// Canonical attached raw fences and line-ending triple quotes.
/// The returned span is contiguous and opaque to the offside translator.
pub(super) fn special_string_end(source: &str, start: usize) -> Option<Result<usize, Error>> {
    let bytes = source.as_bytes();
    let fence = StringFence::at(&bytes[start..])?;
    Some(scan_special_string(source, start, fence))
}

fn scan_special_string(source: &str, start: usize, fence: StringFence) -> Result<usize, Error> {
    let bytes = source.as_bytes();
    let content_start = fence.content_start(bytes, start);
    let mut i = content_start;
    let mut at_margin = true;
    let closing_quotes = &b"\"\"\""[..fence.quotes];
    while let Some(&b) = bytes.get(i) {
        if b == b'"' && (!fence.multiline() || at_margin) && bytes[i..].starts_with(closing_quotes)
        {
            let quoted = i + fence.quotes;
            let end = if fence.hashes == 0 {
                quoted
            } else {
                take_while(bytes, quoted, |b| b == b'#')
            };
            if end - quoted == fence.hashes {
                if fence.multiline() {
                    block_text(source, content_start, i, |_, _| Ok(()))?;
                }
                return Ok(end);
            }
        }
        let newline = line_break_len(bytes, i);
        if newline > 0 {
            if !fence.multiline() {
                break;
            }
            at_margin = true;
            i += newline;
            continue;
        }
        at_margin &= b == b' ';
        i = match b {
            b'\\' if fence.hashes == 0 => escape(bytes, i)?.0,
            b'\t' if fence.multiline() => i + 1,
            b if b.is_ascii() && !b.is_ascii_control() => i + 1,
            _ => i + source_scalar(source, i)?.len_utf8(),
        };
    }
    let message = if fence.multiline() {
        UNTERMINATED_MULTILINE_LITERAL
    } else {
        "unterminated raw string literal; use matching closing hashes or separate cardinality as `# \"…\"`"
    };
    Err(Error::new(start, message).with_excerpt(start + fence.width()))
}

pub(crate) fn is_string_literal(text: &str) -> bool {
    text.starts_with('"') || text.starts_with('#') && StringFence::at(text.as_bytes()).is_some()
}

pub(crate) fn is_ordinary_string_literal(text: &str) -> bool {
    text.starts_with('"') && StringFence::at(text.as_bytes()).is_none()
}

pub(crate) fn decode_literal(token: &Token) -> Result<String, Error> {
    let text = &token.text;
    let Some(fence) = StringFence::at(text.as_bytes()) else {
        return decode_escapes(&text[1..text.len() - 1], token.start + 1);
    };
    let close = text.len() - fence.width();
    let content_start = fence.content_start(text.as_bytes(), 0);
    if !fence.multiline() {
        return Ok(text[content_start..close].to_owned());
    }
    let mut result = String::with_capacity(close - content_start);
    block_text(text, content_start, close, |chunk, at| {
        if fence.hashes > 0 || !chunk.contains('\\') {
            result.push_str(chunk);
        } else {
            result.push_str(&decode_escapes(chunk, at)?);
        }
        Ok(())
    })
    .map_err(|error| error.offset_by(token.start))?;
    Ok(result)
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

pub(crate) fn lex_historical(source: &str) -> Result<Vec<Token>, Error> {
    lex_with::<false, false, false, false, false, false>(source, symbol_at)
}

/// Scan using canonical longest-match punctuation; adjacent independent
/// operators must be separated explicitly. Historical source may require
/// migration before using this token stream.
pub fn lex(source: &str) -> Result<Vec<Token>, Error> {
    lex_compact::<true, true, true, true>(source)
}

pub(crate) fn lex_pre_morphology(source: &str) -> Result<Vec<Token>, Error> {
    lex_compact::<false, false, false, false>(source)
}

/// Preserve the current operator vocabulary before multiline comment syntax.
pub(crate) fn lex_pre_comments(source: &str) -> Result<Vec<Token>, Error> {
    lex_compact::<true, false, false, false>(source)
}

/// Canonical vocabulary and comments before Applicatio's attachment rules.
pub(crate) fn lex_pre_applicatio(source: &str) -> Result<Vec<Token>, Error> {
    lex_compact::<true, true, false, false>(source)
}

pub(crate) fn lex_pre_economia(source: &str) -> Result<Vec<Token>, Error> {
    lex_compact::<true, true, true, false>(source)
}

/// Visit authored tokens in the whole file and each interpolation
/// expression. Literal template text, format holes and comments are opaque.
pub(crate) fn migration_token_scopes(
    tokens: &[Token],
    block_comments: bool,
    lex: impl Fn(&str) -> Result<Vec<Token>, Error>,
    mut visit: impl FnMut(&[Token], usize),
) -> Result<(), Error> {
    fn walk(
        tokens: &[Token],
        base: usize,
        block_comments: bool,
        lex: &impl Fn(&str) -> Result<Vec<Token>, Error>,
        visit: &mut impl FnMut(&[Token], usize),
    ) -> Result<(), Error> {
        visit(tokens, base);
        for token in tokens.iter().filter(|token| token.text.starts_with("$\"")) {
            let mut fields = Vec::new();
            text_template::scan(
                &token.text,
                0,
                text_template::Kind::Interpolation,
                block_comments,
                |part| {
                    if let text_template::Part::Field(range) = part {
                        fields.push(range);
                    }
                },
            )
            .map_err(|e| e.offset_by(base + token.start))?;
            for range in fields {
                let base = base + token.start + range.start;
                let inner = lex(&token.text[range]).map_err(|e| e.offset_by(base))?;
                walk(&inner, base, block_comments, lex, visit)?;
            }
        }
        Ok(())
    }
    walk(tokens, 0, block_comments, &lex, &mut visit)
}

fn lex_compact<
    const MORPHOLOGY: bool,
    const BLOCK_COMMENTS: bool,
    const APPLICATIO: bool,
    const ECONOMIA: bool,
>(
    source: &str,
) -> Result<Vec<Token>, Error> {
    lex_with::<true, true, MORPHOLOGY, BLOCK_COMMENTS, APPLICATIO, ECONOMIA>(source, |bytes| {
        // Do not consume the first bar of an existing sequence item
        // starting with transpose, disjunction, or a pipeline opener.
        let dense = bytes.strip_prefix(b"[|").is_some_and(|rest| {
            !matches!(rest.first(), Some(b':' | b'|' | b'>'))
                && !rest
                    .iter()
                    .position(|byte| !byte.is_ascii_whitespace())
                    .is_some_and(|at| rest[at..].starts_with(b"=>"))
        });
        if ECONOMIA && bytes.starts_with(b"&:[]") {
            Some("&")
        } else if ECONOMIA && bytes.starts_with(b":[]") {
            Some(":[]")
        } else if ECONOMIA && bytes.starts_with(b"::=") {
            Some("::=")
        } else if dense {
            Some("[|")
        } else if bytes.starts_with(b".=[") {
            Some(".=")
        } else if bytes.starts_with(b".@[") {
            // A structural update requires an attached selector, not an array
            // argument. Retain the old dot/application boundary for this form.
            Some(".")
        } else if bytes.starts_with(b".@") {
            Some(".@")
        } else {
            canonical_symbol_at::<true, BLOCK_COMMENTS>(bytes)
        }
    })
}

/// Explicit spelling of the current lexer, retained for callers that name it.
pub use lex as lex_canonical;

/// Textus literal tokens without Brevitas selector paths and counted operators.
pub(crate) fn lex_pre_brevitas(source: &str) -> Result<Vec<Token>, Error> {
    lex_with::<true, false, false, false, false, false>(source, canonical_symbol_at::<true, false>)
}

/// Keep canonical 0.51 boundaries when migrating to attached Textus fences.
pub(crate) fn lex_pre_textus(source: &str) -> Result<Vec<Token>, Error> {
    lex_with::<false, false, false, false, false, false>(source, canonical_symbol_at::<true, false>)
}

pub(crate) fn textus_boundary(left: &Token, right: &Token) -> bool {
    matches!(left.text.as_str(), "#" | "$")
        && left.end == right.start
        && is_ordinary_string_literal(&right.text)
}

/// Keep the canonical 0.47 compounds, but not Vicinitas neighborhoods.
pub(crate) fn lex_vicinia(source: &str) -> Result<Vec<Token>, Error> {
    lex_with::<false, false, false, false, false, false>(
        source,
        canonical_symbol_at::<false, false>,
    )
}

/// A legacy list opener would be subsumed by the new prefix operator.
/// Call only on adjacent token pairs from the canonical 0.47 scanner.
pub(crate) fn vicinitas_boundary(source: &str, left: &Token, right: &Token) -> bool {
    left.text == "@"
        && right.text == "["
        && left.end == right.start
        && canonical_symbol_at::<true, false>(&source.as_bytes()[left.start..]) == Some("@[")
}

/// The Ordo token stream is retained so migration never has to guess
/// whether an old adjacent span was a modifier or two separate tokens.
pub(crate) fn lex_ordo(source: &str) -> Result<Vec<Token>, Error> {
    lex_with::<false, false, false, false, false, false>(source, pre_signa_symbol_at)
}

/// Error used by interactive input to continue an open multiline comment.
#[doc(hidden)]
pub const UNTERMINATED_MULTILINE_COMMENT: &str = "unterminated multiline comment";

/// Return the exclusive byte end of a line or nested multiline comment.
/// `start` must point at an ASCII `--` or `{-` opener in `source`.
/// Line comments exclude the line break; multiline comments include `-}`.
#[doc(hidden)]
pub fn source_comment_end(source: &str, start: usize) -> Result<usize, Error> {
    let Some(tail) = source.as_bytes().get(start..) else {
        return Err(Error::new(start, "expected a comment opener"));
    };
    let content = start + 2;
    if tail.starts_with(b"--") {
        let end = take_while(source.as_bytes(), content, |b| !matches!(b, b'\r' | b'\n'));
        let comment = &source[content..end];
        if !comment.is_ascii() {
            if let Some((offset, scalar)) = comment.char_indices().find(|&(_, c)| bidi_control(c)) {
                return Err(bidi_error(content + offset, scalar));
            }
        }
        return Ok(end);
    }
    if !tail.starts_with(b"{-") {
        return Err(Error::new(start, "expected a comment opener"));
    }
    let bytes = source.as_bytes();
    let mut at = content;
    let mut depth = 1usize;
    while let Some(&byte) = bytes.get(at) {
        if bytes[at..].starts_with(b"{-") {
            depth += 1;
            at += 2;
        } else if bytes[at..].starts_with(b"-}") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return Ok(at);
            }
        } else if byte.is_ascii() {
            at += 1;
        } else {
            let scalar = source[at..].chars().next().expect("comment scalar");
            if bidi_control(scalar) {
                return Err(bidi_error(at, scalar));
            }
            at += scalar.len_utf8();
        }
    }
    Err(Error::new(start, UNTERMINATED_MULTILINE_COMMENT).with_excerpt(content))
}

fn lex_with<
    const TEXTUS: bool,
    const BREVITAS: bool,
    const MORPHOLOGY: bool,
    const BLOCK_COMMENTS: bool,
    const APPLICATIO: bool,
    const ECONOMIA: bool,
>(
    source: &str,
    symbol: impl Fn(&[u8]) -> Option<&'static str>,
) -> Result<Vec<Token>, Error> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut emit = |start: usize, end: usize| {
        tokens.push(Token {
            text: source[start..end].to_owned(),
            start,
            end,
        });
    };
    let mut i = 0;
    let mut hash_run_end = 0;
    while let Some(&b) = bytes.get(i) {
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"--") || BLOCK_COMMENTS && bytes[i..].starts_with(b"{-") {
            i = source_comment_end(source, i)?;
            continue;
        }
        let start = i;
        if BREVITAS {
            if ECONOMIA {
                if let Some(op) = crate::core::morphology::attached_join_variant(&bytes[i..]) {
                    i += op.len();
                    emit(start, i);
                    continue;
                }
            }
            if MORPHOLOGY && b == b'%' && notatio_at(bytes, start) {
                i += NOTATIO_SYMBOL.len();
                emit(start, i);
                continue;
            }
            if let Some(op) = [".={", ".@{", ".=", "*=:", "*?:", "=:/"]
                .into_iter()
                .find(|op| {
                    (MORPHOLOGY || !matches!(*op, ".={" | ".@{"))
                        && bytes[i..].starts_with(op.as_bytes())
                })
            {
                i += op.len();
                emit(start, i);
                continue;
            }
        }
        let template = if TEXTUS {
            text_template::kind(&bytes[start..])
        } else {
            None
        };
        let special = if let Some(kind) = template {
            Some(
                text_template::scan(source, start, kind, BLOCK_COMMENTS, |_| {})
                    .map(|template| template.end),
            )
        } else if TEXTUS && b == b'"' {
            special_string_end(source, start)
        } else if TEXTUS && b == b'#' && start >= hash_run_end {
            // Unattached hash runs remain independent cardinality operators.
            // Do not rescan the whole remaining suffix at each hash.
            hash_run_end = take_while(bytes, start + 1, |b| b == b'#');
            if bytes.get(hash_run_end) == Some(&b'"') {
                special_string_end(source, start)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(end) = special {
            i = end?;
            emit(start, i);
            continue;
        }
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
                    } else if MORPHOLOGY && notatio_at(bytes, end + 1) {
                        end += 1 + NOTATIO_SYMBOL.len();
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
            b'@' if BREVITAS => {
                if let Some((head, _)) =
                    crate::core::applicatio::ApplicationForm::attached(&bytes[i..], APPLICATIO)
                {
                    numeral_end(bytes, i + head.len())?
                } else {
                    i + symbol(&bytes[i..])
                        .expect("canonical application symbol")
                        .len()
                }
            }
            b'_' => {
                if bytes.get(i + 1).is_some_and(|b| ident_continue(*b)) {
                    return Err(Error::new(i, "wildcard _ must stand alone"));
                }
                i + 1
            }
            b'.' if bytes
                .get(i + 1)
                .is_some_and(|b| ident_start(*b) || b.is_ascii_digit()) =>
            {
                let mut end = i;
                loop {
                    end = if ident_start(bytes[end + 1]) {
                        take_while(bytes, end + 2, ident_continue)
                    } else {
                        take_while(bytes, end + 2, |b| b.is_ascii_digit())
                    };
                    // An explicit optional boundary only exists when both
                    // the question mark and the next selector are attached.
                    if ECONOMIA
                        && bytes.get(end..end + 2) == Some(b"?.")
                        && bytes
                            .get(end + 2)
                            .is_some_and(|b| ident_start(*b) || b.is_ascii_digit())
                    {
                        end += 1;
                        continue;
                    }
                    if !BREVITAS
                        || bytes.get(end) != Some(&b'.')
                        || !bytes
                            .get(end + 1)
                            .is_some_and(|b| ident_start(*b) || b.is_ascii_digit())
                    {
                        break end;
                    }
                }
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
                let end = i + op.len();
                if ECONOMIA
                    && matches!(op, "*." | "*:")
                    && bytes.get(end).is_some_and(u8::is_ascii_digit)
                {
                    numeral_end(bytes, end)?
                } else {
                    end
                }
            }
        };
        emit(start, i);
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    #[test]
    fn application_widths_require_attached_decimal_spelling() {
        let source = "@:2 @.3 @>.4 @,5 @&6 @*7 @*:2 @@8 @::9 @: 2 @ .2 @:[1]";
        let words = |tokens: Vec<super::Token>| {
            tokens
                .into_iter()
                .map(|token| token.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            words(super::lex(source).unwrap()),
            [
                "@:2", "@.3", "@>.4", "@,5", "@&6", "@*7", "@*:2", "@@8", "@::9", "@:", "2", "@",
                ".2", "@:", "[", "1", "]"
            ],
        );
        assert_eq!(
            words(super::lex_pre_comments("@:2 @.3 @@8 @::9").unwrap()),
            ["@:", "2", "@.", "3", "@@8", "@::9"],
        );
    }

    #[test]
    fn migration_reader_preserves_retired_token_boundaries() {
        let words = |source: &str| {
            super::lex_historical(source)
                .unwrap()
                .into_iter()
                .map(|token| token.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(words("@>. @// @>"), ["@>", ".", "@", "//", "@>"]);
        assert_eq!(words("%% % % %%%"), ["%", "%", "%", "%", "%", "%", "%"]);
        assert_eq!(
            words("@[] @[ @] @]["),
            ["@", "[", "]", "@", "[", "@", "]", "@", "]", "["]
        );
        assert_eq!(words(r#"$"literal""#), ["$", r#""literal""#]);
        assert_eq!(
            words("@&f @&. @(& =>\n    .\n) @&,. @& &f &g @, f g @,. @.field @.1"),
            [
                "@", "&", "f", "@", "&", ".", "@", "(", "&", "=>", ".", ")", "@", "&", ",.", "@&",
                "&", "f", "&", "g", "@,", "f", "g", "@", ",.", "@", ".field", "@", ".1",
            ],
        );
    }

    use super::*;

    fn parts(s: &str) -> Vec<String> {
        lex(s).unwrap().into_iter().map(|t| t.text).collect()
    }

    fn historical_parts(source: &str) -> Vec<String> {
        lex_historical(source)
            .unwrap()
            .into_iter()
            .map(|t| t.text)
            .collect()
    }

    #[test]
    fn result_tokens_preserve_existing_compact_compounds_and_longer_exponent_bases() {
        assert_eq!(
            historical_parts("^12 ^1q ^0.5q ^1..3 ^+/ ^+: a^z ^0 ^1 ^+"),
            [
                "^", "12", "^", "1q", "^", "0.5q", "^", "1", "..", "3", "^", "+/", "^", "+:", "a",
                "^", "z", "^0", "^1", "^+"
            ],
        );
    }

    #[test]
    fn contextual_unit_leaves_larger_adjacent_numeric_tokens_intact() {
        assert_eq!(
            parts("@1 5z &@1 @12 @1z @1.5q"),
            ["@1", "5z", "&", "@1", "@", "12", "@", "1z", "@", "1.5q"]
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
            historical_parts("*.f *.1 *.. *.: *.{ **/ **: **= **?"),
            [
                "*", ".f", "*", ".1", "*", "..", "*", ".:", "*", ".{", "*", "*/", "*", "*:", "*",
                "*=", "*", "*?"
            ]
        );
        assert_eq!(
            historical_parts("*. ** @** @*. @* ** @* *. @@&** @@&*. @&^/ z^?q"),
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
        let historical = lex_historical(s).unwrap();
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
    fn nested_multiline_comments_are_trivia_with_original_spans() {
        let source = "1z{- Montréal\r\n{- nested } [ => -- \" -} tail\r-}2z";
        let tokens = lex(source).unwrap();
        assert_eq!(
            tokens.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
            ["1z", "2z"]
        );
        assert_eq!(tokens[1].start, source.rfind("2z").unwrap());
        assert!(tokens.iter().all(|t| t.text == source[t.start..t.end]));
        assert_eq!(parts("@[{- inline -}xs"), ["@[", "xs"]);
        assert_eq!(parts("-- {- not nested\n1z"), ["1z"]);
        assert_eq!(
            parts("!{-1z} ! {- ignored -} x"),
            ["!{", "-1z", "}", "!", "x"]
        );
        assert_eq!(parts(r#""{-" "-}" '#'"#), [r#""{-""#, r#""-}""#, "'#'"]);
    }

    #[test]
    fn multiline_comment_errors_keep_outer_opener_and_unicode_policy() {
        for source in ["{-", "1z {- body", "{- {- nested -}"] {
            let error = lex(source).unwrap_err();
            assert_eq!(error.start, source.find("{-").unwrap());
            assert_eq!(error.message, UNTERMINATED_MULTILINE_COMMENT);
            assert_eq!(error.context().unwrap().primary.end, error.start + 2);
        }
        let source = "{- café \u{202e} -}";
        let error = lex(source).unwrap_err();
        assert_eq!(error.start, source.find('\u{202e}').unwrap());
        assert!(error.message.contains("bidirectional control"));
        // Nesting is iterative and has no parser stack dependency.
        let source = format!("{}{}", "{-".repeat(20_000), "-}".repeat(20_000));
        assert!(lex(&source).unwrap().is_empty());
    }

    #[test]
    fn pinned_migration_readers_do_not_swallow_multiline_comments() {
        let source = "{-1z-}";
        assert!(lex(source).unwrap().is_empty());
        for reader in [
            lex_historical,
            lex_ordo,
            lex_vicinia,
            lex_pre_textus,
            lex_pre_brevitas,
            lex_pre_morphology,
            lex_pre_comments,
        ] {
            let tokens = reader(source).unwrap();
            assert_eq!(
                tokens.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
                ["{", "-1z", "-", "}"]
            );
        }
    }

    #[test]
    fn interpolation_fields_skip_nested_comments_before_tracking_braces() {
        let source = r#"$"{+ 1z {- } { \" -- {- nested -} -} 2z}""#;
        let tokens = lex(source).unwrap();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].text, source);
        let source = r#"$"{!{-1z}}""#;
        assert_eq!(lex(source).unwrap()[0].text, source);
        let source = r#"$"{1z {- unterminated}""#;
        let error = lex(source).unwrap_err();
        assert_eq!(error.start, source.find("{-").unwrap());
        assert_eq!(error.message, UNTERMINATED_MULTILINE_COMMENT);
        assert!(lex("$\"{1z {- line\n-}}\"")
            .unwrap_err()
            .message
            .contains("line break"));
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
        for tokens in [lex_historical(source).unwrap(), lex(source).unwrap()] {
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
    fn non_fence_hash_runs_keep_linear_token_boundaries() {
        let run = 65_536;
        let source = format!("{} @##\"x\"#", "#".repeat(run));
        let tokens = lex_canonical(&source).unwrap();
        assert_eq!(tokens.len(), run + 2);
        assert!(tokens[..run].iter().all(|token| token.text == "#"));
        assert_eq!(tokens[run].text, "@#");
        assert_eq!(tokens[run + 1].text, "#\"x\"#");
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
    fn structural_over_does_not_consume_compact_sequence_application() {
        let source = ".@ .field f row .@.field f row a.@[1z]";
        let tokens = lex_canonical(source).unwrap();
        assert_eq!(
            tokens
                .iter()
                .map(|token| token.text.as_str())
                .collect::<Vec<_>>(),
            [
                ".@", ".field", "f", "row", ".@", ".field", "f", "row", "a", ".", "@", "[", "1z",
                "]"
            ]
        );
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
        for legacy in [lex_historical(old).unwrap(), lex_ordo(old).unwrap()] {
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
        for legacy in [lex_historical(old).unwrap(), lex_ordo(old).unwrap()] {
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
            historical_parts("[: :] sect ,. |: @/"),
            ["[:", ":]", "sect", ",.", "|:", "@/"]
        );
        assert_eq!(
            historical_parts("(x,.field) (x,.1) (x,.{ y := 1; }) (x,..1z 3z) (x,.: 1n xs)"),
            [
                "(", "x", ",", ".field", ")", "(", "x", ",", ".1", ")", "(", "x", ",", ".{", "y",
                ":=", "1", ";", "}", ")", "(", "x", ",", "..", "1z", "3z", ")", "(", "x", ",",
                ".:", "1n", "xs", ")"
            ]
        );
        assert_eq!(
            historical_parts("|:q |:n |:d |: q @// @/= @/: @ / @/"),
            [
                "|", ":", "q", "|", ":", "n", "|", ":", "d", "|:", "q", "@", "//", "@", "/=", "@",
                "/:", "@", "/", "@/"
            ]
        );
    }
}
