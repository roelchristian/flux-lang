//! Bounded Unicode text primitives.
use super::super::{as_seq, error, invariant, resources, CoreOp, Span, R, V};
use super::{string, TEXT_LIMIT};
use crate::hir_eval::resources::{SharedValues, TrackedVec};

fn text_case(s: &str, upper: bool, span: Span) -> R<V> {
    if s.len() > TEXT_LIMIT {
        return Err(error(span, "case conversion input exceeds the text limit"));
    }
    debit(resources::byte_work(s.len()), span)?;
    let value = if upper {
        s.to_uppercase()
    } else {
        s.to_lowercase()
    };
    if value.len() > TEXT_LIMIT {
        return Err(error(span, "case conversion output exceeds the text limit"));
    }
    debit(resources::byte_work(value.len()), span)?;
    crate::hir_eval::value::Text::adopt(value)
        .map(V::String)
        .map_err(|why| error(span, why))
}

fn text_split(separator: &str, input: &str, span: Span) -> R<V> {
    if input.len() > TEXT_LIMIT {
        return Err(error(span, "split input exceeds the text limit"));
    }
    debit(
        resources::byte_work(input.len()) + resources::byte_work(separator.len()),
        span,
    )?;
    let mut parts = TrackedVec::new();
    for item in input.split(separator) {
        if parts.len() >= resources::limits().max_elements {
            return Err(error(span, "split result exceeds the collection limit"));
        }
        debit(1 + resources::byte_work(item.len()), span)?;
        parts
            .try_push(string(item, span)?)
            .map_err(|why| error(span, why))?;
    }
    Ok(V::Sequence(SharedValues::from_tracked(parts)))
}

fn text_join(separator: &str, input: &V, span: Span) -> R<V> {
    let seq = as_seq(input).map_err(|e| invariant(span, e))?;
    let mut remaining = TEXT_LIMIT
        .checked_sub(separator.len().saturating_mul(seq.len().saturating_sub(1)))
        .ok_or_else(|| error(span, "join result exceeds the text limit"))?;
    for value in seq {
        let V::String(part) = value else {
            return Err(invariant(span, "str.join requires a sequence of strings"));
        };
        remaining = remaining
            .checked_sub(part.len())
            .ok_or_else(|| error(span, "join result exceeds the text limit"))?;
    }
    debit(
        seq.len()
            .saturating_add(resources::byte_work(TEXT_LIMIT - remaining)),
        span,
    )?;
    crate::hir_eval::value::Text::build(TEXT_LIMIT - remaining, |out| {
        for (i, value) in seq.iter().enumerate() {
            let V::String(part) = value else {
                unreachable!("checked above")
            };
            if i != 0 {
                out.push_str(separator);
            }
            out.push_str(part);
        }
    })
    .map(V::String)
    .map_err(|why| error(span, why))
}

fn debit(units: usize, span: Span) -> R<()> {
    resources::charge_native_work(units).map_err(|why| error(span, why))
}

pub(super) fn apply(op: CoreOp, args: &[V], span: Span) -> R<V> {
    use CoreOp::*;
    match (op, args) {
        (StrUpper, [V::String(s)]) => text_case(s, true, span),
        (StrLower, [V::String(s)]) => text_case(s, false, span),
        (StrTrim, [V::String(s)]) => {
            debit(resources::byte_work(s.len()), span)?;
            let trimmed = s.trim();
            debit(resources::byte_work(trimmed.len()), span)?;
            string(trimmed, span)
        }
        (StrSplit, [V::String(delimiter), V::String(s)]) => text_split(delimiter, s, span),
        (StrJoin, [V::String(delimiter), seq]) => text_join(delimiter, seq, span),
        _ => Err(invariant(span, "invalid standard-library operands")),
    }
}
