//! Layout over original lexemes, with parser-supplied prefix expression boundaries.
//! Never render a reconstructed AST: even filtered punctuation and comments
//! belong to the user's original source.
use crate::{
    lexer::{
        compact_tacit_opening, comprehension_separators, is_ident, legacy_boundary, Delimiter,
        Token,
    },
    parser::{FormattingApplication, SyntaxPolicy},
    Error,
};

const INDENT: usize = 4;
const COMPLEX_WIDTH: usize = 64;

#[derive(Default)]
struct Layout {
    before: bool,
    after: bool,
    pad: usize,
}

struct Group {
    start: usize,
    end: usize,
    delimiter: Delimiter,
    direct: Vec<usize>,
}

fn groups(tokens: &[Token]) -> Vec<Group> {
    let mut stack: Vec<Group> = vec![];
    let mut found = vec![];
    for (i, token) in tokens.iter().enumerate() {
        if let Some(close) = Delimiter::closing(&token.text) {
            if stack.last().is_some_and(|group| group.delimiter == close) {
                let mut group = stack.pop().unwrap();
                group.end = i;
                found.push(group);
            }
        } else {
            if let Some(parent) = stack.last_mut() {
                parent.direct.push(i);
            }
            if let Some(delimiter) = Delimiter::opening(&token.text) {
                stack.push(Group {
                    start: i,
                    end: 0,
                    delimiter,
                    direct: vec![],
                });
            }
        }
    }
    found
}

fn original_gap<'a>(source: &'a str, tokens: &[Token], i: usize) -> &'a str {
    let prev = i.checked_sub(1).map_or(0, |p| tokens[p].end);
    &source[prev..tokens.get(i).map_or(source.len(), |t| t.start)]
}

fn blank_line(gap: &str) -> bool {
    // CRLF is one logical break; bare CR also functions as a lexer break.
    let mut breaks = 0;
    let mut cr = false;
    for b in gap.bytes() {
        if b == b'\r' || b == b'\n' && !cr {
            breaks += 1;
            if breaks == 2 {
                return true;
            }
        }
        cr = b == b'\r';
    }
    false
}

fn line_break(gap: &str) -> bool {
    gap.contains(['\n', '\r'])
}

/// A slash in a callable header is lexical punctuation, not division.
fn callable_header(tokens: &[Token]) -> bool {
    let [name, slash, arity, next, ..] = tokens else {
        return false;
    };
    slash.text == "/"
        && crate::lexer::is_callable_name(&name.text)
        && arity.text.bytes().all(|b| b.is_ascii_digit())
        && matches!(next.text.as_str(), ":" | ":#" | ":=" | "=>")
}

fn header_edge(tokens: &[Token], i: usize) -> bool {
    i.checked_sub(1)
        .is_some_and(|head| callable_header(&tokens[head..]))
        || i.checked_sub(2)
            .is_some_and(|head| callable_header(&tokens[head..]))
}

// Tilde variables are adjacent tokens interpreted in type contexts by
// the parser. Preserve both spellings in expressions without re-lexing.
fn tilde_identifier(left: &Token, right: &Token) -> bool {
    left.text == "~" && is_ident(&right.text)
}

// These type suffixes are several tokens wide but significant only when
// the entire variable and suffix are attached in the authored source.
fn attached_type_suffix(tokens: &[Token], i: usize, suffix: [&str; 2]) -> bool {
    let back = match tokens[i].text.as_str() {
        text if text == suffix[0] => 2,
        text if text == suffix[1] => 3,
        _ => return false,
    };
    i.checked_sub(back)
        .and_then(|start| tokens.get(start..start + 4))
        .is_some_and(|group| {
            tilde_identifier(&group[0], &group[1])
                && group[2].text == suffix[0]
                && group[3].text == suffix[1]
                && group.windows(2).all(|pair| pair[0].end == pair[1].start)
        })
}

fn spacing(
    source: &str,
    tokens: &[Token],
    stages: &[bool],
    i: usize,
    syntax: SyntaxPolicy,
) -> usize {
    if stages[i] {
        return 1;
    }
    let a = &tokens[i - 1].text;
    let b = &tokens[i].text;
    let first = a.as_str();
    let second = b.as_str();
    let adjacent = tokens[i - 1].end == tokens[i].start;
    if attached_type_suffix(tokens, i, ["..", "."]) {
        return 0;
    }
    if legacy_boundary(source, &tokens[i - 1], &tokens[i]) {
        return 1;
    }
    if first == "[|" && matches!(second.as_bytes()[0], b':' | b'|' | b'>') {
        return 1;
    }
    // A standalone prefix-window reference can sit directly before the
    // end of a sequence. That boundary must not become the `@[]` operator.
    if first == "@[" && second == "]" {
        return 1;
    }

    // Nested record selectors and multi-token edit paths need their
    // authored adjacency preserved, like ordinary attached projections.
    if adjacent
        && (is_ident(first) && second == ".{"
            || (first.trim_start_matches('.').split('.').all(is_ident))
                && second
                    .strip_prefix('.')
                    .is_some_and(|path| path.split('.').all(is_ident)))
    {
        return 0;
    }

    // Never fuse or separate reference/type punctuation whose parse may
    // depend on raw source adjacency, or manufacture a composite lexeme.
    if adjacent
        && (matches!(first, "&" | "#" | "!" | "?" | ":#")
            || crate::parser::attached_operator_edge(tokens, i, syntax == SyntaxPolicy::Canonical)
            || header_edge(tokens, i)
            || attached_type_suffix(tokens, i, ["/", "1"])
            || tilde_identifier(&tokens[i - 1], &tokens[i])
            // The tacit parser recognizes these adjacent pairs contextually.
            || first == "@" && matches!(second, "{" | "=")
            || first == "$" && second.bytes().all(|b| b.is_ascii_digit()))
    {
        return 0;
    }
    if matches!(second, ";" | "," | ")" | "]") || matches!(first, "(" | "[" | "#[" | "[|") {
        return usize::from(!adjacent && !original_gap(source, tokens, i).trim().is_empty());
    }
    if matches!(second, ":" | ":#") && adjacent {
        return 0;
    }
    if Delimiter::opening(first) == Some(Delimiter::Brace) && second == "}" {
        return usize::from(!adjacent);
    }
    if second == "(" && compact_tacit_opening(tokens, i) {
        return 0;
    }
    if matches!(second, "(" | "[") && adjacent && first.as_bytes()[0].is_ascii_lowercase() {
        return 0; // A declaration's parameter list or a nominal type application.
    }
    1
}

fn nominal_bracket(left: &Token, right: &Token) -> bool {
    right.text == "[" && left.text.as_bytes()[0].is_ascii_lowercase()
}

fn logical_lines(mut text: &str, mut each: impl FnMut(&str, bool)) {
    while let Some(i) = text.find(['\r', '\n']) {
        each(&text[..i], true);
        let skip = usize::from(text[i..].starts_with("\r\n")) + 1;
        text = &text[i + skip..];
    }
    each(text, false);
}

struct Output {
    text: String,
    line: bool,
}

impl Output {
    fn newline(&mut self) {
        if !self.text.is_empty() && !self.line {
            self.text.push('\n');
        }
        self.line = true;
    }
    fn blank(&mut self) {
        self.newline();
        if !self.text.is_empty() && !self.text.ends_with("\n\n") {
            self.text.push('\n');
        }
    }
    fn write(&mut self, text: &str, depth: usize, pad: usize) {
        let n = if self.line {
            self.line = false;
            depth * INDENT
        } else {
            pad
        };
        self.text.extend(std::iter::repeat_n(' ', n));
        self.text.push_str(text);
    }
}

fn has_comments(gap: &str) -> bool {
    !gap.trim_matches([' ', '\t', '\r', '\n']).is_empty()
}

fn comments(output: &mut Output, gap: &str, from_depth: usize, to_depth: usize) {
    let mut at = 0;
    let mut first_line = true;
    while at < gap.len() {
        let start = at
            + gap.as_bytes()[at..]
                .iter()
                .take_while(|byte| byte.is_ascii_whitespace())
                .count();
        let whitespace = &gap[at..start];
        if blank_line(whitespace) {
            output.blank();
        } else if line_break(whitespace) {
            output.newline();
        }
        if line_break(whitespace) {
            first_line = false;
        }
        if start == gap.len() {
            break;
        }
        // The lexer has already validated every gap. A complete block is
        // copied as one span, preserving nested fences and interior bytes.
        let end = crate::lexer::source_comment_end(gap, start)
            .expect("validated lexer gap contains a complete comment");
        let block = gap[start..].starts_with("{-");
        let text = if block {
            &gap[start..end]
        } else {
            gap[start..end].trim_end_matches([' ', '\t'])
        };
        output.write(text, if first_line { from_depth } else { to_depth }, 1);
        if !block {
            output.newline();
        }
        at = end;
    }
}

fn token_start(tokens: &[Token], byte: usize, base: usize) -> Option<usize> {
    tokens
        .binary_search_by_key(&byte.checked_sub(base)?, |t| t.start)
        .ok()
}

fn apply_prefix(
    source: &str,
    tokens: &[Token],
    widths: &[usize],
    base: usize,
    applications: &[FormattingApplication],
    layout: &mut [Layout],
    delta: &mut [isize],
) {
    let mut seen = std::collections::BTreeSet::new();
    for application in applications {
        let Some(head) = token_start(tokens, application.operator.start, base) else {
            continue;
        };
        if !seen.insert((head, application.operands.last().map(|r| r.end))) {
            continue;
        }
        let Some(last) = application.operands.last() else {
            continue;
        };
        let Some(end) = last.end.checked_sub(base) else {
            continue;
        };
        if end > tokens.last().map_or(0, |t| t.end) {
            continue;
        }
        let end = tokens.partition_point(|t| t.end <= end);
        if end <= head {
            continue;
        }
        if head > 0
            && tokens[head - 1].text == ":="
            && line_break(original_gap(source, tokens, head))
        {
            // Keep an explicitly hung right-hand side under its declaration.
            delta[head] += 1;
            delta[end] -= 1;
        }
        let already_vertical = application.operands.iter().any(|operand| {
            token_start(tokens, operand.start, base)
                .is_some_and(|start| line_break(original_gap(source, tokens, start)))
        });
        if !already_vertical && widths[end] - widths[head] <= COMPLEX_WIDTH {
            continue;
        }
        for (index, operand) in application.operands.iter().enumerate() {
            let Some(start) = token_start(tokens, operand.start, base) else {
                continue;
            };
            let Some(end_byte) = operand.end.checked_sub(base) else {
                continue;
            };
            let end = tokens.partition_point(|t| t.end <= end_byte);
            if start <= head
                || end <= start
                || (tokens[start - 1].text == "#"
                    || nominal_bracket(&tokens[start - 1], &tokens[start])
                    || tilde_identifier(&tokens[start - 1], &tokens[start]))
                    && tokens[start - 1].end == tokens[start].start
            {
                continue;
            }
            if application.tacit
                && index == 0
                && end == start + 1
                && !line_break(original_gap(source, tokens, start))
            {
                // Keep a short named combiner beside the tacit sign.
                continue;
            }
            layout[start].before = true;
            delta[start] += 1;
            delta[end] -= 1;
        }
    }
}

fn structure(
    source: &str,
    tokens: &[Token],
    widths: &[usize],
    stages: &[bool],
    layout: &mut [Layout],
    delta: &mut [isize],
    syntax: SyntaxPolicy,
) {
    for group in groups(tokens) {
        if group.end <= group.start + 1 {
            continue;
        }
        let open = tokens[group.start].text.as_str();
        if group.start > 0
            && tokens[group.start - 1].text == ":="
            && line_break(original_gap(source, tokens, group.start))
        {
            delta[group.start] += 1;
            delta[group.end + 1] -= 1;
        }
        let vertical = group
            .direct
            .iter()
            .copied()
            .chain([group.end])
            .any(|i| line_break(original_gap(source, tokens, i)) || layout[i].before);
        let expand = match group.delimiter {
            Delimiter::Brace if open == "&{" => {
                vertical || widths[group.end + 1] - widths[group.start] > COMPLEX_WIDTH
            }
            Delimiter::Brace => {
                // Preserve the traditional compact scalar entry. Everything
                // substantial, including nested single forms, gets margins.
                !(open == "!{"
                    && group.start == 0
                    && group.end == 2
                    && !line_break(original_gap(source, tokens, 1))
                    && !line_break(original_gap(source, tokens, 2)))
            }
            Delimiter::Paren => {
                let comma = group.direct.iter().any(|&i| tokens[i].text == ",");
                let signature = tokens
                    .get(group.end + 1)
                    .is_some_and(|t| matches!(t.text.as_str(), ":" | ":=" | ":#"));
                vertical
                    || comma
                        && signature
                        && widths[group.end + 1] - widths[group.start] > COMPLEX_WIDTH
            }
            Delimiter::Bracket => vertical,
        };
        if !expand {
            continue;
        }
        layout[group.start].after = true;
        layout[group.end].before = true;
        delta[group.start + 1] += 1;
        delta[group.end] -= 1;

        if group.delimiter != Delimiter::Brace {
            for &i in &group.direct {
                if tokens[i].text == "," || stages[i] {
                    layout[i].after = true;
                }
            }
            continue;
        }
        for &i in &group.direct {
            if tokens[i].text == ";" {
                layout[i].after = true;
            }
        }

        // Treat a consistent group of field definitions, guards, or recovery
        // arms as a related series. Never line up unrelated local statements.
        if matches!(open, "!{" | "!^{" | "^{" | "|{" | "|>{" | "|>>{" | "&{") {
            continue;
        }
        let mut fields = vec![];
        let mut start = group.start + 1;
        let mut invalid = false;
        for segment in group.direct.split_inclusive(|&i| tokens[i].text == ";") {
            let Some(&last) = segment.last() else {
                continue;
            };
            // An explicit open-record tail occupies its own line, but is
            // not a field and should not interrupt alignment of the prefix.
            if open == ".{"
                && matches!(segment, [bar, tilde, name]
                    if tokens[*bar].text == "|"
                        && tokens[*tilde].end == tokens[*name].start
                        && tilde_identifier(&tokens[*tilde], &tokens[*name]))
            {
                break;
            }
            let mut margins = segment
                .iter()
                .copied()
                .filter(|&i| matches!(tokens[i].text.as_str(), ":" | ":=" | ":#"));
            if let Some(mark) = margins.next() {
                if margins.next().is_some()
                    || mark <= start
                    || segment
                        .iter()
                        .any(|&i| i < mark && Delimiter::opening(&tokens[i].text).is_some())
                    || (start + 1..=mark).any(|i| has_comments(original_gap(source, tokens, i)))
                {
                    invalid = true;
                    break;
                }
                let width =
                    widths[mark] - widths[start] - spacing(source, tokens, stages, start, syntax);
                fields.push((mark, width));
            } else {
                invalid = true;
                break;
            }
            start = last + 1;
        }
        if !invalid && fields.len() > 1 {
            let max = fields.iter().map(|&(_, width)| width).max().unwrap();
            if max <= INDENT * 8 {
                for (mark, width) in fields {
                    layout[mark].pad = max - width + 1;
                }
            }
        }
    }
}

fn render(
    source: &str,
    tokens: &[Token],
    stages: &[bool],
    layout: &[Layout],
    delta: &[isize],
    syntax: SyntaxPolicy,
) -> String {
    let mut output = Output {
        text: String::with_capacity(source.len()),
        line: true,
    };
    let mut depth = 0isize;
    for (i, token) in tokens.iter().enumerate() {
        let gap = original_gap(source, tokens, i);
        let previous_depth = depth;
        depth += delta[i];
        let wrapped = layout[i].before
            || i.checked_sub(1)
                .is_some_and(|p| layout[p].after || tokens[p].text == ";" && depth == 0);
        if has_comments(gap) {
            // An inline comment belongs to the preceding line, even when the
            // next lexeme must begin a new structural line.
            let comment_depth = if Delimiter::closing(&token.text).is_some() {
                previous_depth
            } else {
                depth
            };
            comments(
                &mut output,
                gap,
                previous_depth as usize,
                comment_depth as usize,
            );
            if wrapped {
                output.newline();
            }
        } else if wrapped || line_break(gap) {
            if blank_line(gap) {
                output.blank();
            } else {
                output.newline();
            }
        }
        let pad = if i == 0 {
            0
        } else {
            spacing(source, tokens, stages, i, syntax).max(layout[i].pad)
        };
        output.write(&token.text, depth as usize, pad);
    }
    comments(
        &mut output,
        original_gap(source, tokens, tokens.len()),
        depth as usize,
        depth as usize,
    );
    output.newline();
    if output.text.ends_with("\n\n") {
        output.text.pop();
    }
    output.text
}

fn token_structure_matches(
    old: &[Token],
    new: &[Token],
    offside: bool,
    syntax: SyntaxPolicy,
) -> bool {
    old.iter()
        .map(|t| (&t.text, t.start == t.end))
        .eq(new.iter().map(|t| (&t.text, t.start == t.end)))
        && old
            .windows(2)
            .zip(new.windows(2))
            .enumerate()
            .all(|(j, (old_pair, new_pair))| {
                let [left, right] = [&old_pair[0], &old_pair[1]];
                let compact = (left.text == "&" && right.text == ".")
                    || right.text == "(" && compact_tacit_opening(old, j + 1)
                    || left.text == "#"
                    || nominal_bracket(left, right)
                    || tilde_identifier(left, right)
                    || header_edge(old, j + 1)
                    || crate::parser::attached_operator_edge(
                        old,
                        j + 1,
                        syntax == SyntaxPolicy::Canonical,
                    )
                    || offside
                        && (left.text == "@" && matches!(right.text.as_str(), "{" | "=")
                            || left.text == "$" && right.text.bytes().all(|b| b.is_ascii_digit()));
                !compact || (left.end == right.start) == (new_pair[0].end == new_pair[1].start)
            })
}

/// Normalize only the whitespace and comments between authored tokens.
fn normalize_whitespace(output: &mut String, gap: &str, final_gap: bool) {
    logical_lines(gap, |line, newline| {
        output.push_str(if newline || final_gap {
            line.trim_end_matches([' ', '\t'])
        } else {
            line
        });
        if newline {
            output.push('\n');
        }
    });
}

fn normalize_gap(output: &mut String, gap: &str, final_gap: bool) {
    let mut at = 0;
    let mut copied = 0;
    while at < gap.len() {
        if gap[at..].starts_with("--") || gap[at..].starts_with("{-") {
            let end = crate::lexer::source_comment_end(gap, at)
                .expect("validated lexer gap contains a complete comment");
            if gap[at..].starts_with("{-") {
                normalize_whitespace(output, &gap[copied..at], false);
                output.push_str(&gap[at..end]);
                copied = end;
            }
            at = end;
        } else {
            at += 1; // Outside comments, lexer gaps contain only ASCII whitespace.
        }
    }
    normalize_whitespace(output, &gap[copied..], final_gap);
}

fn offside_candidate(
    source: &str,
    tokens: &[Token],
    stages: &[bool],
    space: bool,
    syntax: SyntaxPolicy,
) -> String {
    let mut output = String::with_capacity(source.len());
    for (i, token) in tokens.iter().enumerate() {
        let gap = original_gap(source, tokens, i);
        let aligned = matches!(token.text.as_str(), ":" | ":=" | ":#" | "=>")
            && gap.len() > 1
            && gap.bytes().all(|byte| byte == b' ');
        if !space || i == 0 || line_break(gap) || has_comments(gap) || aligned {
            normalize_gap(&mut output, gap, false);
        } else {
            output.extend(std::iter::repeat_n(
                ' ',
                spacing(source, tokens, stages, i, syntax),
            ));
        }
        // Triple-quoted strings can contain meaningful whitespace and CRLF.
        // Reconstruct source gaps, never rewrite a literal's token bytes.
        output.push_str(&token.text);
    }
    normalize_gap(
        &mut output,
        original_gap(source, tokens, tokens.len()),
        true,
    );
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    output
}

fn format_offside(
    source: &str,
    tokens: &[Token],
    explicit: &[Token],
    stages: &[bool],
    base: usize,
    syntax: SyntaxPolicy,
) -> Result<String, Error> {
    // Formatting layout source must not alter either its visible lexemes or
    // the implicit punctuation admitted by the parser. Keep authored margins
    // and break positions, including within explicitly delimited islands.
    // If a compact horizontal spelling is sensitive, retain its original gaps.
    for space in [true, false] {
        let candidate = offside_candidate(source, tokens, stages, space, syntax);
        // The original bytes have already passed this lexer and layout
        // translation. Only changed text needs independent validation.
        if candidate == source {
            return Ok(candidate);
        }
        if syntax
            .lex_for_profile(&candidate)
            .is_ok_and(|tokens_after| {
                token_structure_matches(tokens, &tokens_after, true, syntax)
                    && crate::layout::translate_with_syntax(&candidate, tokens_after, syntax)
                        .is_ok_and(|after| token_structure_matches(explicit, &after, true, syntax))
            })
        {
            return Ok(candidate);
        }
    }
    Err(Error::new(
        base,
        "formatting would change the layout or tokens",
    ))
}

pub(crate) fn format(
    source: &str,
    base: usize,
    applications: &[FormattingApplication],
    syntax: SyntaxPolicy,
) -> Result<String, Error> {
    let tokens = syntax.lex_for_profile(source)?;
    let translated = crate::layout::translate_with_syntax(source, tokens.clone(), syntax)
        .map_err(|error| error.offset_by(base))?;
    let separators = comprehension_separators(&tokens, syntax == SyntaxPolicy::Canonical);
    let stages: Vec<_> = tokens
        .iter()
        .map(|t| separators.contains(&t.start))
        .collect();
    if translated != tokens {
        return format_offside(source, &tokens, &translated, &stages, base, syntax);
    }
    let mut widths = vec![0];
    for (i, token) in tokens.iter().enumerate() {
        let preceding = if i == 0 {
            0
        } else {
            spacing(source, &tokens, &stages, i, syntax)
        };
        widths.push(widths[i] + token.text.len() + preceding);
    }
    let mut layout: Vec<Layout> = (0..tokens.len()).map(|_| Layout::default()).collect();
    let mut delta = vec![0; tokens.len() + 1];
    apply_prefix(
        source,
        &tokens,
        &widths,
        base,
        applications,
        &mut layout,
        &mut delta,
    );
    structure(
        source,
        &tokens,
        &widths,
        &stages,
        &mut layout,
        &mut delta,
        syntax,
    );
    let result = render(source, &tokens, &stages, &layout, &delta, syntax);
    if result == source {
        return Ok(result);
    }
    if !syntax.lex_for_profile(&result).is_ok_and(|new| {
        token_structure_matches(&tokens, &new, false, syntax)
            && crate::layout::translate_with_syntax(&result, new, syntax).is_ok_and(|formatted| {
                token_structure_matches(&translated, &formatted, false, syntax)
            })
    }) {
        return Err(Error::new(
            base,
            "formatting would change one or more tokens",
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod callable_tests {
    use super::*;

    #[test]
    fn nested_block_comments_preserve_interior_bytes_and_inline_anchors() {
        let block = "{- outer  \r\n\t{- nested -} \r\n-}";
        let source = format!("value:=[1z{{- inline -}}2z {block}3z]\n{{- tail -}}");
        let out = crate::format_source(&source).unwrap();
        assert!(out.contains(block), "{out:?}");
        let tokens = crate::lexer::lex(&out).unwrap();
        let one = tokens.iter().find(|token| token.text == "1z").unwrap();
        let two = tokens.iter().find(|token| token.text == "2z").unwrap();
        let inline = &out[one.end..two.start];
        assert_eq!(inline.trim_matches([' ', '\t']), "{- inline -}");
        assert!(out.contains("{- tail -}"), "{out:?}");
        assert_eq!(crate::format_source(&out).unwrap(), out);
        let texts = |text: &str| {
            crate::lexer::lex(text)
                .unwrap()
                .into_iter()
                .map(|token| token.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(texts(&source), texts(&out));
    }

    #[test]
    fn offside_formatting_normalizes_only_whitespace_outside_blocks() {
        let block = "{- outer  \r\n\t{- nested -} \r\n-}";
        let source = format!("value:= =>\r\n   a:=2z {block}\r\n   + a   3z\r\n");
        let out = crate::format_source(&source).unwrap();
        assert!(out.contains(block), "{out:?}");
        assert_eq!(crate::format_source(&out).unwrap(), out);
        assert_eq!(
            crate::lexer::lex(&source).unwrap().len(),
            crate::lexer::lex(&out).unwrap().len()
        );
    }

    #[test]
    fn comment_only_source_retains_nested_blocks_and_line_comment_text() {
        let source = "{- outer\r\n  {- inner -}\r\n-} -- literal {-\r\n";
        let out = crate::format_source(source).unwrap();
        assert!(out.starts_with("{- outer\r\n  {- inner -}\r\n-} -- literal {-"));
        assert_eq!(crate::format_source(&out).unwrap(), out);
    }

    #[test]
    fn canonical_bracket_heads_keep_axis_and_key_attachments() {
        let source = "grid:=[|[1z 2z] [3z 4z]]\ntotal:=+/[1] grid\nrows:=[.{id:=2z} .{id:=1z}]\nordered:=>:[.id] rows\n";
        let out = crate::format_source(source).unwrap();
        assert!(out.contains("+/[1] grid"), "{out}");
        assert!(out.contains(">:[.id] rows"), "{out}");
        assert_eq!(crate::format_source(&out).unwrap(), out);
    }

    #[test]
    fn prefix_window_reference_keeps_space_before_sequence_closer() {
        let input = "items := [&@[  ]\n";
        let expected = "items := [&@[ ]\n";
        let formatted = crate::format_source(input).unwrap();
        assert_eq!(formatted, expected);
        assert_eq!(crate::format_source(&formatted).unwrap(), expected);
    }

    #[test]
    fn header_gaps_survive_without_fusing_division_or_signed_literals() {
        let source =
            "f/2:z->z->z := &(- $2 $1) -- same header\ng/1 := &f\nvalue := f / -2q 2q 4z\n";
        let out = format(source, 0, &[], SyntaxPolicy::Canonical).unwrap();
        assert!(out.contains("f/2:"), "{out}");
        assert!(out.contains("g/1 :="), "{out}");
        assert!(out.contains("f / -2q 2q 4z"), "{out}");
        assert!(out.contains("-- same header"), "{out}");
        assert_eq!(format(&out, 0, &[], SyntaxPolicy::Canonical).unwrap(), out);
    }

    #[test]
    fn separated_slash_never_becomes_header_punctuation() {
        let source = "f / 2 := &g\n";
        let out = format(source, 0, &[], SyntaxPolicy::Canonical).unwrap();
        assert!(out.starts_with("f / 2"), "{out}");
    }

    #[test]
    fn tilde_pairs_preserve_spacing_and_character_literals() {
        let source = "i(x:~item):~item := x
quiet(flag:b):b := ~flag
loud(flag:b):b := ~ flag
c := '~' -- do not fuse variables with comments
a := ~= 1q 1q
";
        let out = format(source, 0, &[], SyntaxPolicy::Canonical).unwrap();
        assert!(out.contains(": ~item"), "{out}");
        assert!(
            out.contains(":= ~flag") && out.contains(":= ~ flag"),
            "{out}"
        );
        assert!(
            out.contains("'~' -- do not fuse") && out.contains("~= 1q 1q"),
            "{out}"
        );
        assert_eq!(format(&out, 0, &[], SyntaxPolicy::Canonical).unwrap(), out);
    }

    #[test]
    fn tilde_row_tail_does_not_break_field_alignment() {
        let src = "id(x:.{\n    value    :q,\n    station  :s,\n    | ~r\n}):.{ value:q, station:s, | ~r } := x\n";
        let out = crate::format_source(src).unwrap();
        assert!(
            out.contains("value    : q,\n    station  : s,\n    | ~r"),
            "{out}"
        );
        assert_eq!(crate::format_source(&out).unwrap(), out);
    }
    #[test]
    fn sequence_calculus_tokens_survive_formatter_margins() {
        let source = r#"
a:=[: 2 [1 2 3]
b:=:] 1 [1 2 3]
c:=sect 2 2 [1 2 3]
d:=,. [[1 2] [3]]
e:=|: [[1 2] [3 4]]
f:=@/ &- [10 3 2]
g: [z] := [1, .2]
"#;
        let out = format(source, 0, &[], SyntaxPolicy::Canonical).unwrap();
        for token in [
            "[: 2", ":] 1", "sect 2 2", ",. [[", "|: [[", "@/ &-", "[1, .2]",
        ] {
            assert!(out.contains(token), "{token}: {out}");
        }
        assert_eq!(format(&out, 0, &[], SyntaxPolicy::Canonical).unwrap(), out);
    }
}
