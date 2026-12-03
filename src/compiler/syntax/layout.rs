//! Lower offside structure into parser-only groups and item boundaries.
//!
//! Only authored delimiters suspend a surrounding margin. Virtual tokens use
//! zero-width anchors in the original source; neither text nor offsets shift.

use crate::{
    lexer::{compact_tacit_opening, is_ident, is_string_literal, Delimiter, Token},
    parser::SyntaxPolicy,
    Error,
};

/// Internal encoding shared with the prefix parser and its token comparison
/// in the formatter. Source lexing cannot produce this marker. In particular,
/// an authored semicolon in a type annotation never denotes layout.
pub(crate) const ITEM_BOUNDARY: &str = "\0layout-item";
pub(crate) const ITEM_BOUNDARIES: &[&str] = &[ITEM_BOUNDARY, ";"];

pub(crate) fn is_item_boundary(text: &str) -> bool {
    matches!(text, ITEM_BOUNDARY | ";")
}

#[derive(Clone, Copy)]
enum Part {
    Source(usize),
    Virtual { text: &'static str, at: usize },
    ItemBoundary { at: usize },
}

#[derive(Clone, Copy)]
struct Lexeme<'a> {
    text: &'a str,
    start: usize,
    end: usize,
}

impl<'a> From<&'a Token> for Lexeme<'a> {
    fn from(token: &'a Token) -> Self {
        Self {
            text: &token.text,
            start: token.start,
            end: token.end,
        }
    }
}

/// Layout only needs borrowed lexemes while identifying margins. Authored
/// tokens are moved once afterwards; virtual punctuation needs no allocation
/// when probing REPL continuation.
struct Translated<'a> {
    source: &'a [Token],
    parts: Vec<Part>,
}
impl Translated<'_> {
    fn view(&self, part: Part) -> Lexeme<'_> {
        match part {
            Part::Source(i) => (&self.source[i]).into(),
            Part::Virtual { text, at } => Lexeme {
                text,
                start: at,
                end: at,
            },
            Part::ItemBoundary { at } => Lexeme {
                text: ITEM_BOUNDARY,
                start: at,
                end: at,
            },
        }
    }
    fn len(&self) -> usize {
        self.parts.len()
    }
    fn last(&self) -> Option<Lexeme<'_>> {
        self.parts.last().copied().map(|part| self.view(part))
    }
    fn get(&self, i: usize) -> Option<Lexeme<'_>> {
        self.parts.get(i).copied().map(|part| self.view(part))
    }
    fn suffix(&self, i: usize) -> impl DoubleEndedIterator<Item = Lexeme<'_>> + Clone {
        self.parts[i..].iter().copied().map(|part| self.view(part))
    }
    fn push(&mut self, part: Part) {
        self.parts.push(part);
    }
    fn truncate(&mut self, len: usize) {
        self.parts.truncate(len);
    }
}

#[derive(Clone, Copy)]
struct Line {
    start: usize,
    indent: usize,
    first: usize,
    end: usize,
    tab: Option<usize>,
}

fn lines(source: &str, tokens: &[Token]) -> Vec<Line> {
    let bytes = source.as_bytes();
    // Comments occupy lexer gaps. Keep block interiors opaque to layout,
    // just as the interiors of multiline literal tokens are opaque below.
    let mut blocks = Vec::new();
    let mut gap_start = 0;
    for token in tokens {
        let mut at = gap_start;
        while at < token.start {
            if bytes[at..].starts_with(b"--") || bytes[at..].starts_with(b"{-") {
                let end = crate::lexer::source_comment_end(source, at)
                    .expect("lexer gaps contain complete comments");
                if bytes[at..].starts_with(b"{-") {
                    blocks.push(at..end);
                }
                at = end;
            } else {
                at += 1;
            }
        }
        gap_start = token.end;
    }
    let mut blocks = blocks.into_iter().peekable();
    let mut breaks = bytes
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            if !(*b == b'\n' || (*b == b'\r' && bytes.get(i + 1) != Some(&b'\n'))) {
                return None;
            }
            while blocks.peek().is_some_and(|block| block.end <= i) {
                blocks.next();
            }
            (!blocks.peek().is_some_and(|block| block.contains(&i))).then_some(i + 1)
        })
        .peekable();
    let mut start = 0;
    let mut result: Vec<Line> = Vec::new();
    let mut previous_end = 0;
    for (i, token) in tokens.iter().enumerate() {
        while breaks.peek().is_some_and(|&next| next <= token.start) {
            let next = breaks.next().unwrap();
            // A multiline literal occupies one logical line. In particular,
            // punctuation following its closing quote is on that same line.
            if next > previous_end {
                start = next;
            }
        }
        previous_end = token.end;
        if let Some(line) = result.last_mut().filter(|line| line.start == start) {
            line.end = i + 1;
        } else {
            let leading = &source[start..token.start];
            let indent = leading
                .bytes()
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count();
            result.push(Line {
                start,
                indent,
                first: i,
                end: i + 1,
                tab: leading[..indent]
                    .bytes()
                    .position(|b| b == b'\t')
                    .map(|at| start + at),
            });
        }
    }
    result
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Pure,
    Cases,
    Clausal,
    Pipeline,
    TacitPipelineSource,
    TacitPipeline,
    Action,
    Fallible,
    Combined,
    Tacit,
    GeneralTacit,
    ModernTacit,
    AnonymousLegacy,
    ModernBranches,
    Fork,
    Record,
    Schema,
}

impl Mode {
    fn declarations(self) -> bool {
        matches!(
            self,
            Self::Pure | Self::Action | Self::Fallible | Self::Combined
        )
    }

    fn modern(self) -> bool {
        matches!(
            self,
            Self::ModernTacit | Self::ModernBranches | Self::TacitPipeline
        )
    }

    fn closes_statement(self, item: Item) -> bool {
        matches!(self, Self::Cases | Self::Clausal | Self::Schema)
            || matches!(
                self,
                Self::Pure | Self::Action | Self::Fallible | Self::Combined
            ) && item == Item::Declaration
            || self == Self::Combined && item == Item::Execute
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Value,
    Declaration,
    Execute,
}

fn item<'a>(mut tokens: impl Iterator<Item = Lexeme<'a>> + Clone) -> Item {
    let original = tokens.clone();
    let Some(first) = tokens.next() else {
        return Item::Value;
    };
    if first.text == "!" {
        return if marked_entry(original) || tokens.next().is_some_and(|t| t.text == "{") {
            Item::Value
        } else {
            Item::Execute
        };
    }
    let pattern = matches!(first.text, "(" | ".{");
    if !pattern && !is_ident(first.text) {
        return Item::Value;
    }
    let mut depth = usize::from(pattern);
    while let Some(token) = tokens.next() {
        if Delimiter::opening(token.text).is_some() {
            depth += 1;
        } else if Delimiter::closing(token.text).is_some() {
            let Some(next) = depth.checked_sub(1) else {
                break;
            };
            depth = next;
            if pattern && depth == 0 {
                return if tokens.next().is_some_and(|next| next.text == ":=") {
                    Item::Declaration
                } else {
                    Item::Value
                };
            }
        } else if depth == 0 {
            match token.text {
                ":=" | "::" | "::=" => return Item::Declaration,
                ";" | ITEM_BOUNDARY | "=>" => break,
                _ => {}
            }
        }
    }
    Item::Value
}

fn grouped_ends(tokens: &[Token]) -> Vec<usize> {
    // A match is always after its opener and thus never at index zero.
    let mut ends = vec![0; tokens.len()];
    let mut stack = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if let Some(open) = Delimiter::opening(&token.text) {
            stack.push((open, i));
        } else if let Some(close) = Delimiter::closing(&token.text) {
            if let Some((_, boundary)) = stack.pop().filter(|&(open, _)| open == close) {
                ends[boundary] = i;
            }
        }
    }
    ends
}

fn declaration_head(
    tokens: &[Token],
    rows: &[Line],
    first: usize,
    mut line: usize,
    groups: &[usize],
) -> Option<usize> {
    if !crate::lexer::is_callable_name(&tokens[first].text)
        || (tokens[first].text == crate::lexer::NOTATIO_SYMBOL
            && tokens.get(first + 1).is_none_or(|next| next.text != "/"))
    {
        return None;
    }
    // An instance body uses schema layout, but is not itself a type or value.
    if matches!(tokens[first].text.as_str(), "instance" | "traversal")
        || crate::core::operation::ContextMethod::declaration(&tokens[first].text).is_some()
    {
        match &tokens[first..rows[line].end] {
            [_, _, scope] if scope.text == "::" => return Some(first + 2),
            [_, _, left, _, right, scope]
                if left.text == "[" && right.text == "]" && scope.text == "::" =>
            {
                return Some(first + 5);
            }
            _ => {}
        }
    }
    let next = tokens.get(first + 1)?.text.as_str();
    if !matches!(
        next,
        ":=" | "::" | "::=" | ":" | ":#" | "(" | "[" | "/" | "=>"
    ) {
        return None;
    }
    if next == "=>" {
        let arrow = first + 1;
        // A nominal record's first field is an assignment, which never
        // starts a tacit root. Keep this in expression layout, where the
        // parser still requires a lexically resolved nominal constructor.
        let fields = arrow + 1 == rows[line].end
            && rows.get(line + 1).is_some_and(|body| {
                body.indent > rows[line].indent
                    && matches!(&tokens[body.first..body.end], [field, assignment, ..]
                        if is_ident(&field.text) && assignment.text == ":=")
            });
        return (!fields).then_some(arrow);
    }
    let modern = matches!(next, ":" | ":#")
        || matches!(tokens.get(first..first + 4), Some([name, slash, count, tail])
        if slash.text == "/" && name.end == slash.start && slash.end == count.start
            && count.text.trim_start_matches('-').as_bytes().first().is_some_and(u8::is_ascii_digit)
            && matches!(tail.text.as_str(), "=>" | ":" | ":#" | "|"));
    let original_margin = rows[line].indent;
    let mut limit = rows[line].end;
    let mut cursor = first + 1;
    loop {
        if cursor == limit {
            if !modern {
                return None;
            }
            line += 1;
            let next = rows.get(line);
            let continuation = next.filter(|row| {
                row.indent > original_margin
                    && matches!(tokens[row.first].text.as_str(), "=>" | "|" | "->")
            });
            limit = continuation?.end;
        }
        let end = groups[cursor];
        if end != 0 {
            if end >= limit {
                line += rows[line..].partition_point(|row| row.end <= end);
                limit = rows[line].end;
            }
            cursor = end + 1;
            continue;
        }
        let text = tokens[cursor].text.as_str();
        match text {
            ":=" | "::" | "::=" => return Some(cursor),
            "=>" if modern => return Some(cursor),
            ";" | "=>" => return None,
            _ if Delimiter::opening(text).is_some() || Delimiter::closing(text).is_some() => {
                return None
            }
            _ => cursor += 1,
        }
    }
}

struct Frame {
    margin: usize,
    header: usize,
    depth: usize,
    mode: Mode,
    item: Option<Item>,
    pending_case: Option<usize>,
    inline_declaration: bool,
    operands: Vec<usize>,
}

struct Delimited {
    end: Delimiter,
    edit_entry_start: Option<usize>,
    inline: Option<Mode>,
    tacit: Option<TacitStyle>,
    declarations: bool,
    item_start: usize,
    pending_case: Option<usize>,
}

fn bare_edit_path(tokens: &[Token]) -> bool {
    let Some((first, rest)) = tokens.split_first() else {
        return false;
    };
    first.text.split('.').all(is_ident)
        && tokens.iter().zip(rest).all(|(left, right)| {
            left.end == right.start
                && right
                    .text
                    .strip_prefix('.')
                    .is_some_and(|path| path.split('.').all(is_ident))
        })
}

fn virtual_token(text: &'static str, at: usize) -> Part {
    Part::Virtual { text, at }
}

fn separate(out: &mut Translated<'_>) {
    if let Some(last) = out.last().filter(|token| !is_item_boundary(token.text)) {
        out.push(Part::ItemBoundary { at: last.end });
    }
}

fn close_operands(
    out: &mut Translated<'_>,
    frame: &mut Frame,
    margin: usize,
    at: usize,
) -> Option<usize> {
    let mut closed = None;
    while frame
        .operands
        .last()
        .is_some_and(|operand| *operand >= margin)
    {
        closed = frame.operands.pop();
        out.push(virtual_token(")", at));
    }
    closed
}

fn close(out: &mut Translated<'_>, mut frame: Frame, at: usize) {
    let _ = close_operands(out, &mut frame, 0, at);
    if frame
        .item
        .is_some_and(|item| frame.mode.closes_statement(item))
    {
        separate(out);
    }
    out.push(virtual_token("}", at));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TacitStyle {
    Unary,
    Extended,
    Modern,
    ModernLegacy,
    // Ordinary expression syntax inside the parenthesized operand of @=.
    OrdinaryCapture,
}

fn tacit_mode(mode: Mode) -> Option<TacitStyle> {
    match mode {
        Mode::Tacit => Some(TacitStyle::Unary),
        Mode::GeneralTacit | Mode::Fork => Some(TacitStyle::Extended),
        Mode::ModernTacit | Mode::ModernBranches | Mode::TacitPipeline => Some(TacitStyle::Modern),
        Mode::AnonymousLegacy => Some(TacitStyle::ModernLegacy),
        _ => None,
    }
}

fn current_tacit(frames: &[Frame], explicit: &[Delimited]) -> Option<TacitStyle> {
    let virtual_mode = frames
        .iter()
        .rev()
        .find_map(|frame| tacit_mode(frame.mode).map(|kind| (frame.depth, kind)));
    let real_mode = explicit
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, entry)| entry.tacit.map(|kind| (i + 1, kind)));
    match (virtual_mode, real_mode) {
        (Some((virtual_depth, kind)), Some((real_depth, inner))) => {
            Some(if virtual_depth >= real_depth {
                kind
            } else {
                inner
            })
        }
        (Some((_, kind)), None) | (None, Some((_, kind))) => Some(kind),
        _ => None,
    }
    .filter(|style| *style != TacitStyle::OrdinaryCapture)
}

fn capture_before(tokens: &[Token], start: usize) -> bool {
    start >= 2
        && tokens[start - 2].text == "@"
        && tokens[start - 1].text == "="
        && tokens[start - 2].end == tokens[start - 1].start
}

fn explicit_tacit_head(first: Option<&Token>) -> bool {
    first.is_some_and(|t| matches!(t.text.as_str(), "@*" | "@?" | "@." | "@," | "@&" | "@"))
}

fn opener(previous: &[Token]) -> (Mode, &'static str, usize) {
    let last = previous.last().map_or("", |t| &t.text);
    let n = previous.len();
    if last == ":"
        && n >= 3
        && previous[n - 3].text == "&"
        && previous[n - 3].end == previous[n - 2].start
        && previous[n - 2].end == previous[n - 1].start
    {
        return (Mode::GeneralTacit, "&{", 3);
    }
    match last {
        "?" => (Mode::Cases, "?{", 1),
        "|" => (Mode::Pipeline, "|{", 1),
        "|>" => (Mode::TacitPipeline, "|>{", 1),
        "|>>" => (Mode::TacitPipeline, "|>>{", 1),
        "!" => (Mode::Action, "!{", 1),
        "^" if n >= 2
            && previous[n - 2].text == "!"
            && previous[n - 2].end == previous[n - 1].start =>
        {
            (Mode::Combined, "!^{", 2)
        }
        "^" => (Mode::Fallible, "^{", 1),
        "&" => (Mode::Tacit, "&{", 1),
        "@" => (Mode::Fork, "{", 0),
        "::" => (Mode::Schema, "{", 0),
        _ => (Mode::Pure, "{", 0),
    }
}

fn at_margin<'a>(
    frames: &'a mut [Frame],
    explicit: &'a mut [Delimited],
    root: &'a mut Option<usize>,
) -> &'a mut Option<usize> {
    let depth = explicit.len();
    if let Some(frame) = frames.last_mut().filter(|frame| frame.depth == depth) {
        &mut frame.pending_case
    } else if let Some(delimiter) = explicit.last_mut() {
        &mut delimiter.pending_case
    } else {
        root
    }
}

fn authored_cases(tokens: &[Token], groups: &[usize], open: usize) -> bool {
    let end = groups[open];
    if end == 0 {
        return false;
    }
    let mut at = open + 1;
    let mut colon = false;
    while at < end {
        let close = groups[at];
        if close != 0 {
            at = close + 1;
        } else {
            match tokens[at].text.as_str() {
                ":" => colon = true,
                ":=" | "::" => return false,
                ";" => return colon,
                _ => {}
            }
            at += 1;
        }
    }
    false
}

fn bare_entry(tokens: &[Token]) -> bool {
    matches!(tokens.first().map(|t| t.text.as_str()), Some("!{" | "!^{"))
}

fn marked_entry<'a>(mut tokens: impl Iterator<Item = Lexeme<'a>>) -> bool {
    let (Some(first), Some(next)) = (tokens.next(), tokens.next()) else {
        return false;
    };
    first.text == "!"
        && (next.text == "=>"
            || next.text == "^"
                && first.end == next.start
                && tokens.next().is_some_and(|token| token.text == "=>"))
}

fn clear_root_tail<'a>(tokens: impl DoubleEndedIterator<Item = Lexeme<'a>> + Clone) -> bool {
    // Mixing a new omitted separator with a legacy explicit entry is safe
    // after literals, complete explicit operand groups, known prelude calls,
    // and declarations ending in a virtual block. Unknown names could still
    // consume the action as a prefix operand; require a semicolon then.
    if tokens
        .clone()
        .next_back()
        .is_some_and(|t| t.text == "}" && t.start == t.end)
    {
        return true;
    }
    if matches!(tokens.clone().next().map(|t| t.text), Some("<<" | ">>")) {
        return true;
    }
    let mut depth = 0usize;
    let mut body = tokens.clone();
    for (i, token) in tokens.enumerate() {
        if Delimiter::opening(token.text).is_some() {
            depth += 1;
        } else if Delimiter::closing(token.text).is_some() {
            depth = depth.saturating_sub(1);
        } else if token.text == ":=" && depth == 0 {
            for _ in 0..=i {
                body.next();
            }
            break;
        }
    }
    let mut debt = 1usize;
    let mut delimiters = Vec::new();
    let has_body = body.clone().next().is_some();
    for token in body {
        if let Some(open) = Delimiter::opening(token.text) {
            if delimiters.is_empty() {
                let Some(remain) = debt.checked_sub(1) else {
                    return false;
                };
                debt = remain;
            }
            delimiters.push(open);
        } else if let Some(close) = Delimiter::closing(token.text) {
            if delimiters.pop() != Some(close) {
                return false;
            }
        } else if delimiters.is_empty() {
            let Some(remain) = debt.checked_sub(1) else {
                return false;
            };
            let text = token.text;
            let literal = is_string_literal(text)
                || text
                    .as_bytes()
                    .first()
                    .is_some_and(|b| b.is_ascii_digit() || *b == b'\'')
                || text.starts_with('-') && text.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
            if literal {
                debt = remain;
            } else if let Some(arity) =
                crate::builtins::prelude_arity(text).filter(|_| !is_ident(text))
            {
                let Some(next) = remain.checked_add(arity) else {
                    return false;
                };
                debt = next;
            } else {
                return false;
            }
        }
    }
    has_body && debt == 0 && delimiters.is_empty()
}

// A clausal body begins with what can lexically be a match pattern,
// then a top-level colon. Do not treat a postfix scalar cast as a clause.
fn clause_colon(tokens: &[Token], matched: &[usize], row: &Line) -> Option<usize> {
    let head = tokens[row.first].text.as_str();
    if !matches!(head, "(" | "[" | ".{" | "_" | "0b" | "1b" | "?0" | "?1")
        && !is_ident(head)
        && !head
            .split_once('.')
            .is_some_and(|(a, b)| is_ident(a) && is_ident(b))
    {
        return None;
    }
    let mut index = row.first;
    while index < row.end {
        if tokens[index].text == ":" {
            let conversion = tokens
                .get(index + 1)
                .filter(|_| index + 1 < row.end)
                .is_some_and(|token| matches!(token.text.as_str(), "n" | "z" | "q" | "d" | "r"));
            return (index > row.first && !conversion).then_some(index);
        }
        if matches!(tokens[index].text.as_str(), "=>" | ":=" | "|" | ";") {
            return None;
        }
        let end = matched[index];
        index = if end > index { end + 1 } else { index + 1 };
    }
    None
}

fn process<'a>(
    source: &str,
    tokens: &'a [Token],
    syntax: SyntaxPolicy,
) -> Result<(Translated<'a>, bool), Error> {
    let rows = lines(source, tokens);
    let matched = grouped_ends(tokens);
    let headers: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(line, row)| declaration_head(tokens, &rows, row.first, line, &matched))
        .collect();
    let mut declarations = vec![false; tokens.len()];
    let mut modern = vec![None; tokens.len()];
    for &head in headers.iter().flatten() {
        declarations[head] = true;
    }
    let row_item = |idx: usize| {
        if headers[idx].is_some() {
            Item::Declaration
        } else {
            item(
                tokens[rows[idx].first..rows[idx].end]
                    .iter()
                    .map(Lexeme::from),
            )
        }
    };
    let mut out = Translated {
        source: tokens,
        parts: Vec::with_capacity(tokens.len()),
    };
    let mut explicit: Vec<Delimited> = Vec::new();
    let mut frames: Vec<Frame> = Vec::new();
    let mut root_margin = rows.first().map_or(0, |row| row.indent);
    let mut root_first = 0usize;
    let mut root_kind = Item::Value;
    let mut root_at = None;
    let mut root_case = None;
    let mut hanging = None;
    let mut seen_layout = false;
    for (at_row, line) in rows.iter().enumerate() {
        let row = &tokens[line.first..line.end];
        let next = rows.get(at_row + 1);
        let offset = row[0].start;
        if let Some(tab) = line.tab.filter(|_| {
            frames
                .last()
                .is_some_and(|frame| frame.depth == explicit.len())
        }) {
            return Err(Error::new(
                tab,
                "tabs are not allowed in layout indentation",
            ));
        }
        let mut popped = None;
        if hanging.is_some_and(|margin| line.indent < margin) {
            hanging = None;
        }
        while frames.last().is_some_and(|f| {
            f.depth == explicit.len()
                && (line.indent < f.margin || f.inline_declaration && line.indent == f.margin)
        }) {
            let finished = frames.pop().unwrap();
            popped = Some(finished.header);
            close(&mut out, finished, offset);
        }
        if popped.is_some_and(|header| line.indent > header)
            && !matches!(row[0].text.as_str(), ";" | "}" | "]" | ")")
        {
            return Err(Error::new(
                offset,
                "inconsistent layout dedent; align with the enclosing margin",
            ));
        }
        if let Some(frame) = frames
            .last_mut()
            .filter(|frame| frame.depth == explicit.len())
        {
            if frame.mode.modern() {
                let closed = close_operands(&mut out, frame, line.indent, offset);
                if line.indent > frame.margin
                    && !matches!(row[0].text.as_str(), "}" | "]" | ")" | ";")
                {
                    if closed.is_some_and(|indent| indent > line.indent) {
                        return Err(Error::new(
                            offset,
                            "inconsistent tacit operand dedent; align with a preceding margin",
                        ));
                    }
                    out.push(virtual_token("(", offset));
                    frame.operands.push(line.indent);
                }
            }
            if frame.margin == line.indent {
                if frame.item.is_some() && row[0].text != ";" {
                    if matches!(
                        frame.mode,
                        Mode::Tacit
                            | Mode::GeneralTacit
                            | Mode::ModernTacit
                            | Mode::AnonymousLegacy
                    ) {
                        return Err(Error::new(
                            offset,
                            "tacit layout has one expression; indent its operands",
                        ));
                    }
                    separate(&mut out);
                    if frame.mode == Mode::TacitPipelineSource {
                        frame.mode = Mode::TacitPipeline;
                    }
                }
                frame.item = Some(row_item(at_row));
                frame.pending_case = None;
                if let Some(marker) =
                    headers[at_row].filter(|&m| frame.mode.declarations() && tokens[m].text == "=>")
                {
                    modern[marker] = Some(line.indent);
                }
            }
        } else if explicit.is_empty() {
            let kind = row_item(at_row);
            let separator_before = kind == Item::Declaration
                || matches!(row[0].text.as_str(), "<<" | ">>")
                || marked_entry(row.iter().map(Lexeme::from))
                || (line.indent == root_margin
                    && bare_entry(row)
                    && clear_root_tail(out.suffix(root_first)));
            let prior = out
                .last()
                .is_some_and(|token| !is_item_boundary(token.text));
            if root_at.is_none() || !prior || separator_before && line.indent == root_margin {
                if root_at.is_some() && prior {
                    separate(&mut out);
                }
                root_at = Some(offset);
                root_first = out.len();
                root_kind = kind;
                root_case = None;
                if at_row == 0 {
                    root_margin = line.indent;
                }
                if let Some(marker) = headers[at_row].filter(|&m| tokens[m].text == "=>") {
                    modern[marker] = Some(line.indent);
                }
            }
        }
        let mut i = 0;
        while i < row.len() {
            let tok = &row[i];
            let position = line.first + i;
            // An authored brace body can start a declaration after its opener
            // or a same-depth authored semicolon, including inline scopes.
            if crate::lexer::is_callable_name(&tok.text)
                && row
                    .get(i + 1)
                    .is_some_and(|token| matches!(token.text.as_str(), "/" | "=>" | ":" | ":#"))
            {
                let explicit_declaration = frames
                    .last()
                    .is_none_or(|frame| frame.depth < explicit.len())
                    && explicit
                        .last()
                        .is_some_and(|entry| entry.declarations && entry.item_start == out.len());
                let root_after_item = explicit.is_empty()
                    && frames.is_empty()
                    && out.last().is_some_and(|token| is_item_boundary(token.text));
                if explicit_declaration || root_after_item {
                    if let Some(marker) =
                        declaration_head(tokens, &rows, position, at_row, &matched)
                            .filter(|&m| tokens[m].text == "=>")
                    {
                        modern[marker] = Some(line.indent);
                    }
                }
            }

            if tok.text == ";"
                && frames
                    .last()
                    .is_some_and(|frame| frame.inline_declaration && frame.depth == explicit.len())
            {
                close(&mut out, frames.pop().unwrap(), tok.start);
            }

            if tok.text == "=>"
                && explicit
                    .last()
                    .and_then(|frame| frame.edit_entry_start)
                    .is_some_and(|entry| bare_edit_path(&tokens[entry..position]))
            {
                out.parts.push(Part::Source(position));
                i += 1;
                continue;
            }
            if tok.text == "=>" {
                seen_layout = true;
                if let Some(tab) = line.tab {
                    return Err(Error::new(
                        tab,
                        "tabs are not allowed in layout indentation",
                    ));
                }
                if let Some(header) = modern[position] {
                    let inline = i + 1 < row.len();
                    let margin = if inline {
                        line.indent
                    } else {
                        next.filter(|child| child.indent > header)
                            .ok_or_else(|| {
                                Error::new(tok.start, "expected an indented tacit body after `=>`")
                                    .with_excerpt(tok.end)
                            })?
                            .indent
                    };
                    let clausal = syntax == SyntaxPolicy::Canonical
                        && !inline
                        && next
                            .is_some_and(|child| clause_colon(tokens, &matched, child).is_some());
                    out.push(Part::Source(line.first + i));
                    out.push(virtual_token("{", tok.end));
                    if clausal {
                        out.push(virtual_token(super::parser::CLAUSAL_BODY, tok.end));
                    }
                    frames.push(Frame {
                        margin,
                        header,
                        depth: explicit.len(),
                        mode: if clausal {
                            Mode::Clausal
                        } else {
                            Mode::ModernTacit
                        },
                        item: inline.then_some(Item::Value),
                        pending_case: None,
                        inline_declaration: inline,
                        operands: Vec::new(),
                    });
                    i += 1;
                    continue;
                }
                let (mut mode, spelling, mut pop) = opener(&row[..i]);
                if mode == Mode::TacitPipeline {
                    // An ordinary source is a normal prefix expression. Do
                    // not synthesize the tacit operand groups until stages
                    // begin; reusable pipelines have no written source.
                    if capture_before(tokens, position - 1)
                        || current_tacit(&frames, &explicit).is_none()
                    {
                        mode = Mode::TacitPipelineSource;
                    }
                }
                let generalized = mode == Mode::GeneralTacit;
                if matches!(mode, Mode::Tacit | Mode::GeneralTacit) {
                    // Explicit legacy heads already delimited all operands by
                    // prefix arity. Their hanging lines may contain several
                    // operands (e.g. `@* *` followed by `. .`); leave those
                    // lines as token whitespace rather than making a group.
                    let first = row
                        .get(i + 1)
                        .or_else(|| next.map(|next| &tokens[next.first]));
                    mode = if explicit_tacit_head(first) {
                        Mode::AnonymousLegacy
                    } else {
                        Mode::ModernTacit
                    };
                }
                let mut spelling = spelling;
                let tape = i > 0 && matches!(row[i - 1].text.as_str(), "@," | "@.");
                let tacit = (tape || mode == Mode::Fork)
                    .then(|| current_tacit(&frames, &explicit))
                    .flatten();
                if tacit == Some(TacitStyle::Modern) && (tape || mode == Mode::Fork)
                    || tape && tacit == Some(TacitStyle::ModernLegacy)
                {
                    mode = Mode::ModernBranches;
                    spelling = "{";
                }
                let mut header = line.indent;
                if mode == Mode::Pure {
                    let pending = at_margin(&mut frames, &mut explicit, &mut root_case);
                    if let Some(case) = *pending {
                        // An arrow immediately after the keyword starts a
                        // subject block, not that match's arms.
                        if out.last().is_some_and(|token| token.start != case) {
                            *pending = None;
                            mode = Mode::Cases;
                            let case_line = rows.partition_point(|row| row.start <= case) - 1;
                            header = rows[case_line].indent;
                        }
                    }
                    // After the case-subject check: `?= . =>` still opens
                    // its arms. A bare line-ending dot in expression
                    // position is the structural record opener. Nominal
                    // records reuse the ordinary synthesized brace, which
                    // the parser consumes only for a resolved record name.
                    if mode == Mode::Pure && i + 1 == row.len() && i > 0 && row[i - 1].text == "." {
                        mode = Mode::Record;
                        spelling = ".{";
                        pop = 1;
                    }
                }
                let start = if matches!(mode, Mode::Fork | Mode::ModernBranches) {
                    if matches!(tacit, None | Some(TacitStyle::Unary)) {
                        return Err(Error::new(
                            tok.start,
                            "`@ =>` is only allowed inside generalized tacit layout",
                        )
                        .with_excerpt(tok.end));
                    }
                    // The existing fork grammar tests adjacency of `@` and
                    // `{`. The virtual brace starts where `@` ends.
                    row[i - 1].end
                } else {
                    row[i - pop].start
                };
                out.truncate(out.len() - pop);
                out.push(virtual_token(spelling, start));
                if generalized {
                    out.parts.extend([
                        Part::Source(line.first + i - 2),
                        Part::Source(line.first + i - 1),
                    ]);
                }
                if let Some(body) = row.get(i + 1) {
                    if body.text != "(" {
                        return Err(Error::new(body.start, "write an indented body after `=>` or delimit an inline body with `(...)`").with_excerpt(body.end));
                    }
                    if syntax == SyntaxPolicy::Canonical {
                        return Err(Error::new(
                            tok.start,
                            "legacy inline computational scope; write `=>` followed by an indented body",
                        ).with_excerpt(body.end));
                    }
                    explicit.push(Delimited {
                        end: Delimiter::Paren,
                        edit_entry_start: None,
                        inline: Some(mode),
                        tacit: tacit_mode(mode),
                        declarations: mode.declarations(),
                        item_start: out.len(),
                        pending_case: None,
                    });
                    i += 2;
                } else {
                    let next = next.filter(|child| child.indent > header).ok_or_else(|| {
                        Error::new(tok.start, "expected an indented body after `=>`")
                            .with_excerpt(tok.end)
                    })?;
                    frames.push(Frame {
                        margin: next.indent,
                        header,
                        depth: explicit.len(),
                        mode,
                        item: None,
                        pending_case: None,
                        inline_declaration: false,
                        operands: Vec::new(),
                    });
                    i += 1;
                }
            } else {
                if let Some(end) = Delimiter::closing(&tok.text) {
                    while frames
                        .last()
                        .is_some_and(|frame| frame.depth == explicit.len())
                    {
                        close(&mut out, frames.pop().unwrap(), tok.start);
                    }
                    if explicit.last().is_some_and(|op| op.end == end) {
                        let closed = explicit.pop().unwrap();
                        if let Some(mode) = closed.inline {
                            if mode.closes_statement(item(out.suffix(closed.item_start))) {
                                separate(&mut out);
                            }
                            out.push(virtual_token("}", tok.start));
                            i += 1;
                            continue;
                        }
                    }
                } else if let Some(end) = Delimiter::opening(&tok.text) {
                    if tok.text == "{" {
                        let pending = at_margin(&mut frames, &mut explicit, &mut root_case);
                        if pending.is_some_and(|offset| {
                            out.last().is_some_and(|token| token.start != offset)
                        }) && authored_cases(tokens, &matched, line.first + i)
                        {
                            *pending = None;
                        }
                    }
                    let tacit = if tok.text == "&{" {
                        if tokens
                            .get(position + 2)
                            .is_some_and(|token| token.text == ":")
                        {
                            Some(TacitStyle::Extended)
                        } else {
                            Some(TacitStyle::Unary)
                        }
                    } else if tok.text == "(" && compact_tacit_opening(tokens, position) {
                        if explicit_tacit_head(tokens.get(position + 1)) {
                            Some(TacitStyle::ModernLegacy)
                        } else {
                            Some(TacitStyle::Modern)
                        }
                    } else if tok.text == "(" && capture_before(tokens, position) {
                        Some(TacitStyle::OrdinaryCapture)
                    } else {
                        None
                    };
                    explicit.push(Delimited {
                        end,
                        edit_entry_start: (tok.text == ".={" && syntax == SyntaxPolicy::Canonical)
                            .then_some(position + 1),
                        inline: None,
                        tacit,
                        declarations: matches!(tok.text.as_str(), "{" | "!{" | "!^{" | "^{"),
                        item_start: out.len() + 1,
                        pending_case: None,
                    });
                } else if tok.text == "," {
                    if let Some(start) = explicit
                        .last_mut()
                        .and_then(|frame| frame.edit_entry_start.as_mut())
                    {
                        *start = position + 1;
                    }
                } else if matches!(tok.text.as_str(), "?=" | "^=" | ";" | ":" | ":=" | "::") {
                    let pending = at_margin(&mut frames, &mut explicit, &mut root_case);
                    let conversion = tok.text == ":"
                        && tokens.get(line.first + i + 1).is_some_and(|next| {
                            matches!(next.text.as_str(), "n" | "z" | "q" | "d" | "r")
                        });
                    if !conversion {
                        *pending = matches!(tok.text.as_str(), "?=" | "^=").then_some(tok.start);
                    }
                    if tok.text == ";"
                        && frames
                            .last()
                            .is_none_or(|frame| frame.depth != explicit.len())
                    {
                        if let Some(delimiter) = explicit.last_mut() {
                            delimiter.item_start = out.len() + 1;
                        }
                    }
                }
                out.push(Part::Source(line.first + i));
                if tok.text == ":"
                    && i + 1 == row.len()
                    && frames.last().is_some_and(|frame| {
                        frame.mode == Mode::Clausal
                            && frame.margin == line.indent
                            && frame.depth == explicit.len()
                    })
                    && clause_colon(tokens, &matched, line) == Some(position)
                {
                    let child =
                        next.filter(|child| child.indent > line.indent)
                            .ok_or_else(|| {
                                Error::new(tok.start, "expected an indented clause body after `:`")
                                    .with_excerpt(tok.end)
                            })?;
                    out.push(virtual_token("{", tok.end));
                    frames.push(Frame {
                        margin: child.indent,
                        header: line.indent,
                        depth: explicit.len(),
                        mode: Mode::Pure,
                        item: None,
                        pending_case: None,
                        inline_declaration: false,
                        operands: Vec::new(),
                    });
                }
                if i + 1 == row.len()
                    && matches!(tok.text.as_str(), ":=" | "::")
                    && declarations[line.first + i]
                    && (explicit.is_empty()
                        || frames
                            .last()
                            .is_some_and(|frame| frame.depth == explicit.len()))
                {
                    if let Some(child) = next.filter(|child| child.indent > line.indent) {
                        let child_tokens = &tokens[child.first..child.end];
                        let schema = tok.text == "::" && child_tokens[0].text != "{";
                        let locals = tok.text == ":=" && row_item(at_row + 1) == Item::Declaration;
                        if schema || locals {
                            seen_layout = true;
                            if let Some(tab) = line.tab {
                                return Err(Error::new(
                                    tab,
                                    "tabs are not allowed in layout indentation",
                                ));
                            }
                            out.push(virtual_token("{", tok.end));
                            frames.push(Frame {
                                margin: child.indent,
                                header: line.indent,
                                depth: explicit.len(),
                                mode: if schema { Mode::Schema } else { Mode::Pure },
                                item: None,
                                pending_case: None,
                                inline_declaration: false,
                                operands: Vec::new(),
                            });
                        } else if tok.text == ":="
                            && Delimiter::opening(&child_tokens[0].text).is_none()
                        {
                            hanging = Some(child.indent);
                        }
                    }
                }
                i += 1;
            }
            if frames.len() > 128 {
                return Err(Error::new(tok.start, "layout nesting limit exceeded"));
            }
        }
    }
    let awaiting = frames.iter().any(|frame| !frame.inline_declaration) || hanging.is_some();
    // If an explicit delimiter remains unclosed, preserve that error rather
    // than inventing a dedent across it. Explicit-parser diagnostics follow.
    if explicit.is_empty() {
        while let Some(frame) = frames.pop() {
            close(&mut out, frame, source.len());
        }
        if seen_layout
            || root_kind == Item::Declaration
            || out
                .get(root_first)
                .is_some_and(|t| matches!(t.text, "<<" | ">>"))
        {
            separate(&mut out);
        }
    }
    Ok((out, awaiting))
}

#[cfg(test)]
fn translate(source: &str, tokens: Vec<Token>) -> Result<Vec<Token>, Error> {
    translate_with_syntax(source, tokens, SyntaxPolicy::Historical)
}

pub(crate) fn translate_with_syntax(
    source: &str,
    tokens: Vec<Token>,
    syntax: SyntaxPolicy,
) -> Result<Vec<Token>, Error> {
    let (out, _) = process(source, &tokens, syntax)?;
    if out.len() == tokens.len() && out.parts.iter().all(|part| matches!(part, Part::Source(_))) {
        return Ok(tokens);
    }
    let parts = out.parts;
    let mut originals = tokens.into_iter();
    let mut consumed = 0;
    Ok(parts
        .into_iter()
        .map(|part| match part {
            Part::Source(i) => {
                let next = originals
                    .nth(i - consumed)
                    .expect("authored tokens retain order");
                consumed = i + 1;
                next
            }
            Part::Virtual { text, at } => Token {
                text: text.to_owned(),
                start: at,
                end: at,
            },
            Part::ItemBoundary { at } => Token {
                text: ITEM_BOUNDARY.to_owned(),
                start: at,
                end: at,
            },
        })
        .collect())
}

pub(crate) fn needs_continuation(source: &str, tokens: &[Token], syntax: SyntaxPolicy) -> bool {
    let Some(last) = tokens.last() else {
        return false;
    };
    if matches!(last.text.as_str(), "=>" | ":=" | "::") {
        return true;
    }
    let blank_trailer = source
        .rsplit_once(['\r', '\n'])
        .is_some_and(|(_, last)| last.trim().is_empty());
    !blank_trailer && process(source, tokens, syntax).is_ok_and(|(_, awaiting)| awaiting)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex_historical as lex;

    fn spell(source: &str) -> Vec<String> {
        translate(source, lex(source).unwrap())
            .unwrap()
            .into_iter()
            .map(|t| {
                // Compare the effective grammatical structure of authored
                // delimiters and layout; below we check that the two token
                // spellings remain distinct in the translated input.
                if t.text == ITEM_BOUNDARY {
                    ";".to_owned()
                } else {
                    t.text
                }
            })
            .collect()
    }

    #[test]
    fn layout_boundaries_are_not_authored_semicolons() {
        let source = "f(x:array[z; 2]):array[z; 2] :=\n    v := x\n    v\nn := 6z;\n";
        let authored = lex(source).unwrap();
        assert!(authored.iter().all(|token| token.text != ITEM_BOUNDARY));
        assert!(lex(ITEM_BOUNDARY).is_err());
        let translated = translate(source, authored.clone()).unwrap();
        let written: Vec<_> = authored.iter().filter(|token| token.text == ";").collect();
        assert_eq!(
            translated
                .iter()
                .filter(|token| token.text == ";")
                .collect::<Vec<_>>(),
            written
        );
        let boundaries: Vec<_> = translated
            .iter()
            .filter(|token| token.text == ITEM_BOUNDARY)
            .collect();
        assert_eq!(boundaries.len(), 2);
        assert!(boundaries.iter().all(|token| token.start == token.end));
        assert_eq!(boundaries[0].start, source.find("\n    v\n").unwrap());
    }

    #[test]
    fn declarative_tacit_arity_and_vertical_branches_share_existing_delimiters() {
        let source = "sq/1 : ~a->~a\n    | num ~a => * . .\nmag/2 =>\n    math.sqrt\n        +\n            sq $1\n            sq $2\n";
        let expected = "sq/1 : ~a->~a | num ~a => { * . . }; mag/2 => { math.sqrt ( + ( sq $1 ) ( sq $2 ) ) };";
        let expected = lex(expected)
            .unwrap()
            .into_iter()
            .map(|t| t.text)
            .collect::<Vec<_>>();
        assert_eq!(spell(source), expected);
    }

    #[test]
    fn anonymous_tacit_offside_also_groups_vertical_operands() {
        let source = "fn0 := &2: =>\n    +\n        sq $1\n        sq $2\n";
        let expected = lex("fn0 := &{2: + (sq $1) (sq $2)};")
            .unwrap()
            .into_iter()
            .map(|t| t.text)
            .collect::<Vec<_>>();
        assert_eq!(spell(source), expected);
    }

    #[test]
    fn anonymous_explicit_tacit_keeps_multiple_legacy_operands_on_a_hanging_line() {
        assert_eq!(
            spell("f := & =>\n    @* *\n        . .\n"),
            spell("f := &{ @* * . . };"),
        );
        assert_eq!(
            spell(
                "f := &2: =>\n    @ =>\n        +\n        @* *\n            $1 $2\n        $2\n"
            ),
            spell("f := &{2: @{ +; @* * $1 $2; $2 } };"),
        );
    }

    #[test]
    fn declaration_arrows_do_not_capture_grouped_ordinary_layout() {
        let source = "f(x:q) := x;\na := (f/1 => (2z));\n";
        assert_eq!(spell(source), spell("f(x:q) := x; a := (f / 1 { 2z });"));
    }

    #[test]
    fn an_ordinary_pairing_operand_can_still_use_inline_layout() {
        assert_eq!(
            spell("pair := @, => (&.1) &.2;"),
            spell("pair := @, { &.1 } &.2;"),
        );
    }

    #[test]
    fn inline_tacit_declaration_ends_before_the_authored_separator() {
        let source = "a := => (sq/1 => * . .; sq 7z);";
        let expected = lex("a := { sq/1 => { * . . }; sq 7z };")
            .unwrap()
            .into_iter()
            .map(|t| t.text)
            .collect::<Vec<_>>();
        assert_eq!(spell(source), expected);
    }

    #[test]
    fn mixed_explicit_cases_are_not_reused_as_pending_case_headers() {
        let offside = "value := + ?= 1b { 1b : 3z; _ : 0z; } =>\n    x := 4z\n    x\n";
        let explicit = "value := + ?= 1b { 1b : 3z; _ : 0z; } { x := 4z; x };";
        assert_eq!(spell(offside), spell(explicit));
    }

    #[test]
    fn multiline_cases_keep_logical_header_margins_and_numeric_conversions() {
        let source = "f(x:q):z := ?=\n    ?1 : z x =>\n    ?0 : 0z\n    ?1 y : y\n";
        let explicit = "f(x:q):z := ?= ?1 : z x { ?0 : 0z; ?1 y : y; };";
        assert_eq!(spell(source), spell(explicit));
    }

    #[test]
    fn missing_root_semicolon_before_multiline_compact_type_is_unambiguous() {
        let offside = "<< \"df\"\nempty:#.{\n    value : z;\n} := #[]\n";
        let explicit = "<< \"df\"; empty:#.{ value : z; } := #[];";
        assert_eq!(spell(offside), spell(explicit));
    }

    #[test]
    fn an_immediate_inline_match_subject_remains_a_plain_block() {
        let offside = "f(x:z):z := ?= => (?1 x) =>\n    ?0 : 0z\n    ?1 n : n\n";
        let explicit = "f(x:z):z := ?= { ?1 x } { ?0 : 0z; ?1 n : n; };";
        assert_eq!(spell(offside), spell(explicit));
    }

    #[test]
    fn wrapped_first_local_definition_activates_the_implicit_scope() {
        let offside = "f(x:z):z :=\n    g(\n        y:z\n    ):z := + y 1z\n    g x\n";
        let explicit = "f(x:z):z := { g(y:z):z := + y 1z; g x };";
        assert_eq!(spell(offside), spell(explicit));
    }

    #[test]
    fn legacy_shadowed_identifier_call_does_not_split_its_action_operand() {
        let source = "rev(x:z,y:!z):z := x;\nv := rev 2z\n!{ 9z };\n!^{ ! print v; };";
        let raw = lex(source).unwrap();
        assert_eq!(translate(source, raw.clone()).unwrap(), raw);
    }

    #[test]
    fn translation_moves_retained_authored_lexemes_and_anchors_virtual_tokens() {
        let source = "square/1 =>\n    *\n        .\n        .\nplus := &1: =>\n    @* + . .\n";
        let tokens = lex(source).unwrap();
        let allocation: std::collections::HashMap<_, _> = tokens
            .iter()
            .map(|token| (token.start, token.text.as_ptr()))
            .collect();
        let translated = translate(source, tokens).unwrap();
        assert!(translated.iter().any(|token| token.start == token.end));
        for token in translated.iter().filter(|token| token.start != token.end) {
            assert_eq!(token.text, source[token.start..token.end]);
            assert_eq!(token.text.as_ptr(), allocation[&token.start]);
        }
    }

    #[test]
    fn many_same_line_inline_scopes_have_independent_virtual_anchors() {
        let count = 8192;
        let source = format!("xs := [{}];", "=> (1z) ".repeat(count));
        let output = translate(&source, lex(&source).unwrap()).unwrap();
        assert_eq!(output.len(), 5 + 3 * count);
        for (opening, closing) in output
            .iter()
            .filter(|token| matches!(token.text.as_str(), "{" | "}"))
            .collect::<Vec<_>>()
            .chunks_exact(2)
            .map(|pair| (pair[0], pair[1]))
        {
            assert_eq!(opening.start, opening.end);
            assert_eq!(closing.start, closing.end);
            assert!(source[opening.start..].starts_with("=>"));
            assert!(source[closing.start..].starts_with(')'));
        }
    }
}
