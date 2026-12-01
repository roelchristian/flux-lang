//! Byte-range edits for lossless migration of authored separators and scopes.
use crate::{
    diagnostic::{Category, Diagnostic, Span},
    lexer::{Delimiter, Token},
    modules::LoadedProgram,
    Error,
};
use std::{collections::BTreeMap, ops::Range};

use super::migration::{apply_edits, root_base, Edit};

const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
const MAX_REWRITE_BYTES: usize = 8 * MAX_SOURCE_BYTES;

struct Scope {
    range: Range<usize>,
    opener: Range<usize>,
    replacement: &'static str,
    open: usize,
    close: usize,
    grouped: bool,
}

struct Groups {
    parent: Vec<Option<usize>>,
    closer: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
}

impl Groups {
    fn new(tokens: &[Token]) -> Self {
        let mut stack: Vec<usize> = Vec::new();
        let mut parent = vec![None; tokens.len()];
        let mut closer = vec![None; tokens.len()];
        let mut children = vec![Vec::new(); tokens.len()];
        for (index, token) in tokens.iter().enumerate() {
            if Delimiter::closing(&token.text).is_some() {
                if let Some(open) = stack.pop() {
                    closer[open] = Some(index);
                }
                continue;
            }
            parent[index] = stack.last().copied();
            if let Some(open) = parent[index] {
                children[open].push(index);
            }
            if Delimiter::opening(&token.text).is_some() {
                stack.push(index);
            }
        }
        Self {
            parent,
            closer,
            children,
        }
    }
}

fn issue(span: Range<usize>, message: impl Into<String>) -> Error {
    let mut diagnostic = Diagnostic::new(
        Category::MigrationBoundary,
        Span::new(span.start, span.end),
        message,
    );
    diagnostic.suggestion =
        Some("use an indented body or comma-separated data, then run `flux check`".into());
    diagnostic.into_error()
}

struct Margins(Vec<(usize, usize)>);

impl Margins {
    fn new(source: &str) -> Self {
        let mut start = 0;
        let mut margins = Vec::new();
        for line in source.split_inclusive(['\r', '\n']) {
            let leading = line
                .bytes()
                .take_while(|&c| c == b' ' || c == b'\t')
                .count();
            margins.push((start, leading));
            start += line.len();
        }
        Self(margins)
    }

    fn at(&self, byte: usize) -> usize {
        let index = self.0.partition_point(|&(start, _)| start <= byte);
        index.checked_sub(1).map_or(0, |i| self.0[i].1)
    }
}

fn too_large() -> Error {
    issue(
        0..0,
        "migration exceeds its bounded source rewrite budget; convert one scope at a time",
    )
}

fn reserve(out: &str, additional: usize) -> Result<(), Error> {
    if out.len().saturating_add(additional) > MAX_SOURCE_BYTES {
        return Err(too_large());
    }
    Ok(())
}

fn append(out: &mut String, text: &str) -> Result<(), Error> {
    reserve(out, text.len())?;
    out.push_str(text);
    Ok(())
}

fn padded(out: &mut String, indent: usize) -> Result<(), Error> {
    reserve(out, indent)?;
    out.extend(std::iter::repeat_n(' ', indent));
    Ok(())
}

fn bounded_edits(source: &str, edits: &mut [Edit]) -> Result<String, Error> {
    let size = edits.iter().try_fold(source.len(), |size, edit| {
        size.checked_sub(edit.span.len())?
            .checked_add(edit.replacement.len())
    });
    if size.is_none_or(|n| n > MAX_SOURCE_BYTES) {
        return Err(too_large());
    }
    apply_edits(source, edits)
}

fn newline(source: &str) -> &str {
    if source.contains("\r\n") {
        "\r\n"
    } else if source.contains('\n') || !source.contains('\r') {
        "\n"
    } else {
        "\r"
    }
}

/// Reindent a historical item's original continuation lines relative to the
/// item's first line. Flux's lexer already forbids raw newlines in literals.
/// Copy every non-indentation byte, including comments and numeric spellings.
fn indent_item(
    source: &str,
    out: &mut String,
    old: usize,
    margin: usize,
    eol: &str,
) -> Result<(), Error> {
    let mut rest = source.trim_start_matches([' ', '\t', '\r', '\n']);
    rest = rest.trim_end_matches([' ', '\t', '\r', '\n']);
    if rest.is_empty() {
        return Ok(());
    }
    padded(out, margin)?;
    let mut first = true;
    loop {
        let at = rest.find(['\r', '\n']).unwrap_or(rest.len());
        let line = &rest[..at];
        if !first && !line.trim().is_empty() {
            let leading = line
                .bytes()
                .take_while(|b| *b == b' ' || *b == b'\t')
                .count();
            padded(out, margin + leading.saturating_sub(old))?;
            append(out, &line[leading..])?;
        } else {
            append(out, line)?;
        }
        if at == rest.len() {
            break;
        }
        append(out, eol)?;
        rest = &rest[at + if rest[at..].starts_with("\r\n") { 2 } else { 1 }..];
        first = false;
    }
    append(out, eol)
}

struct Rewriter<'a> {
    source: &'a str,
    tokens: &'a [Token],
    groups: Groups,
    margins: Margins,
    eol: &'a str,
}

impl Rewriter<'_> {
    // Separators in inline data / dimensions are parser-distinct. A legacy
    // graph has already parsed; a semicolon directly inside a non-array
    // bracket/parenthesis cannot be converted by guessing a delimiter role.
    fn separator(&self, i: usize) -> Result<Edit, Error> {
        let token = &self.tokens[i];
        let next = self.tokens.get(i + 1);
        let mut span = token.start..token.end;
        let replacement = match self.groups.parent[i].and_then(|parent| {
            Delimiter::opening(&self.tokens[parent].text).map(|delimiter| (parent, delimiter))
        }) {
            None => {
                let mut line = String::new();
                if let Some(next) = next.filter(|n| !self.source[token.end..n.start].contains(['\r', '\n'])) {
                    // An inline item inherits the surrounding margin, not the
                    // arbitrary horizontal gap after its old terminator.
                    span.end = next.start;
                    append(&mut line, self.eol)?;
                    padded(&mut line, self.margins.at(token.start))?;
                }
                line
            }
            Some((_, Delimiter::Brace)) => {
                if next.is_none_or(|t| t.text == "}") { String::new() } else { ",".into() }
            }
            Some((parent, Delimiter::Bracket))
                if parent > 0
                    && self.tokens[parent - 1].text == "array"
                    && self.tokens[parent - 1].end == self.tokens[parent].start =>
            {
                " | ".into()
            }
            _ => return Err(issue(
                span,
                "cannot safely translate this historical separator; expand inline computational blocks first",
            )),
        };
        Ok(Edit { span, replacement })
    }

    fn piece(
        &self,
        start: usize,
        end: usize,
        edits: &BTreeMap<usize, Edit>,
    ) -> Result<String, Error> {
        let mut nested: Vec<_> = edits
            .range(start..end)
            .map(|(_, edit)| Edit {
                span: edit.span.start - start..edit.span.end - start,
                replacement: edit.replacement.clone(),
            })
            .collect();
        bounded_edits(&self.source[start..end], &mut nested).map_err(|_| {
            issue(
                start..end,
                "cannot safely reorganize nested legacy scopes automatically",
            )
        })
    }

    fn scope(&self, scope: &Scope, edits: &BTreeMap<usize, Edit>) -> Result<Edit, Error> {
        let opening = &self.tokens[scope.open];
        let margin = self.margins.at(scope.range.start);
        let body_margin = margin + 4;
        let mut text = String::new();
        if scope.grouped {
            text.push('(');
        }
        append(
            &mut text,
            &self.piece(scope.range.start, scope.opener.start, edits)?,
        )?;
        append(&mut text, scope.replacement)?;
        let mut start = opening.end;
        let boundaries = self.groups.children[scope.open]
            .iter()
            .copied()
            .filter(|&index| self.tokens[index].text == ";")
            .chain(std::iter::once(scope.close));
        let mut body_items = 0;
        let mut first = true;
        for index in boundaries {
            let end = self.tokens[index].start;
            let mut body_start = start;
            let piece = &self.source[start..end];
            // A comment following an opener or terminator on the same line
            // belongs to that line, not to the following declaration's docs.
            let first_line = piece.split(['\r', '\n']).next().unwrap_or_default();
            if first_line.trim_start_matches([' ', '\t']).starts_with("--") {
                if !first {
                    text.truncate(text.len() - self.eol.len());
                }
                append(&mut text, " ")?;
                append(&mut text, first_line.trim_start_matches([' ', '\t']))?;
                body_start += first_line.len();
                append(&mut text, self.eol)?;
            } else if first {
                append(&mut text, self.eol)?;
            }
            first = false;
            let trimmed = self.source[body_start..end].trim_start_matches([' ', '\t', '\r', '\n']);
            let old_margin = self.margins.at(end - trimmed.len());
            if !trimmed.is_empty() {
                body_items += 1;
                let piece = self.piece(body_start, end, edits)?;
                indent_item(&piece, &mut text, old_margin, body_margin, self.eol)?;
            }
            start = self.tokens[index].end;
        }
        if body_items == 0 {
            // Ordo has no empty layout frame. Inserting an expression would
            // alter checked execution and metered work.
            return Err(issue(
                scope.opener.clone(),
                "cannot migrate an empty legacy scope automatically",
            ));
        }
        if scope.grouped {
            padded(&mut text, margin)?;
            append(&mut text, ")")?;
        } else {
            text.truncate(text.len() - self.eol.len());
        }
        Ok(Edit {
            span: scope.range.clone(),
            replacement: text,
        })
    }
}

pub(super) fn rewrite(loaded: &LoadedProgram) -> Result<String, Error> {
    let source = loaded.root_source();
    let root = root_base(loaded);
    migrate_source(loaded, source, root).map_err(|error| error.offset_by(root))
}

pub(super) fn migrate_source(
    loaded: &LoadedProgram,
    source: &str,
    root: usize,
) -> Result<String, Error> {
    let tokens = crate::lexer::lex_historical(source)?;
    let groups = Groups::new(&tokens);
    let mut scopes = BTreeMap::new();
    for legacy in loaded.program.legacy_scopes() {
        if legacy.opener.start < root || legacy.opener.end > root + source.len() {
            continue;
        }
        let opener = legacy.opener.start - root..legacy.opener.end - root;
        let open = tokens.partition_point(|token| token.end < opener.end);
        let close = groups
            .closer
            .get(open)
            .and_then(|&end| end)
            .ok_or_else(|| {
                issue(
                    opener.clone(),
                    "missing matching brace for historical scope",
                )
            })?;
        let closing = tokens[close].end;
        let start = legacy.expression_start - root;
        if source[opener.clone()].contains("--") {
            return Err(issue(
                opener,
                "cannot safely migrate a legacy opener containing a comment",
            ));
        }
        if legacy.replacement.starts_with('&') {
            // Legacy anonymous tacit has different bare-operand selection;
            // converting the delimiter alone is not generally semantics-preserving.
            return Err(issue(
                opener,
                "legacy tacit body needs an explicit canonical callback",
            ));
        }
        let grouped = source[start..opener.start].trim() != "@"
            && loaded.program.entry_start != Some(root + start);
        scopes.insert(
            open,
            Scope {
                range: start..closing,
                opener,
                replacement: legacy.replacement,
                open,
                close,
                grouped,
            },
        );
    }
    for (open, token) in tokens.iter().enumerate() {
        if open > 0
            && token.text == "{"
            && tokens[open - 1].text == "::"
            && tokens.get(open + 1).is_some_and(|next| next.text == "|")
        {
            let close = groups.closer[open]
                .ok_or_else(|| issue(token.start..token.end, "missing closing sum brace"))?;
            scopes.insert(
                open,
                Scope {
                    range: token.start..tokens[close].end,
                    opener: token.start..token.end,
                    replacement: "",
                    open,
                    close,
                    grouped: false,
                },
            );
        }
    }
    let rewriter = Rewriter {
        source,
        tokens: &tokens,
        groups,
        margins: Margins::new(source),
        eol: newline(source),
    };
    let mut edits = BTreeMap::new();
    for (i, token) in tokens.iter().enumerate() {
        if token.text == ";"
            && !rewriter.groups.parent[i].is_some_and(|parent| scopes.contains_key(&parent))
        {
            edits.insert(token.start, rewriter.separator(i)?);
        }
    }
    // Interior scopes turn into one replacement which the containing scope
    // can reindent as an ordinary item. No edit may consume a sibling.
    if scopes
        .values()
        .map(|scope| scope.range.len())
        .sum::<usize>()
        > MAX_REWRITE_BYTES
    {
        return Err(too_large());
    }
    let mut ordered: Vec<_> = scopes.values().collect();
    ordered.sort_unstable_by_key(|scope| (scope.range.start, std::cmp::Reverse(scope.range.end)));
    for scope in ordered.into_iter().rev() {
        let edit = rewriter.scope(scope, &edits)?;
        let subsumed: Vec<_> = edits
            .range(edit.span.clone())
            .map(|(&start, _)| start)
            .collect();
        for start in subsumed {
            edits.remove(&start);
        }
        edits.insert(edit.span.start, edit);
    }
    bounded_edits(source, &mut edits.into_values().collect::<Vec<_>>())
}
