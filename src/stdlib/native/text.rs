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
    let parts = as_seq(input).map_err(|e| invariant(span, e))?;
    join_parts(
        parts,
        separator,
        span,
        "str.join requires a sequence of strings",
        "join result exceeds the text limit",
    )
}

/// Shared by scalar + and sequence +/ after the checked type selects text.
pub(in crate::hir_eval) fn concatenate(parts: &[V], span: Span) -> R<V> {
    join_parts(
        parts,
        "",
        span,
        "checked string concatenation requires strings",
        "concatenation result exceeds the text limit",
    )
}

fn join_parts(
    parts: &[V],
    separator: &str,
    span: Span,
    invalid_operand: &str,
    too_long: &str,
) -> R<V> {
    use crate::hir_eval::{cancellation, value::Text};
    let check = cancellation::Periodic::new();
    let mut remaining = TEXT_LIMIT
        .checked_sub(
            separator
                .len()
                .saturating_mul(parts.len().saturating_sub(1)),
        )
        .ok_or_else(|| error(span, too_long))?;
    for value in parts {
        check.step().map_err(|why| error(span, why))?;
        let V::String(part) = value else {
            return Err(invariant(span, invalid_operand));
        };
        remaining = remaining
            .checked_sub(part.len())
            .ok_or_else(|| error(span, too_long))?;
    }
    let len = TEXT_LIMIT - remaining;
    debit(parts.len().saturating_add(resources::byte_work(len)), span)?;
    Text::try_build(len, |out| {
        // Recheck at fragment intervals and within any large single fragment.
        let check = cancellation::Periodic::new();
        for (i, value) in parts.iter().enumerate() {
            check.step()?;
            let V::String(part) = value else {
                unreachable!("checked above")
            };
            if i != 0 {
                append(out, separator)?;
            }
            append(out, part)?;
        }
        Ok(())
    })
    .map(V::String)
    .map_err(|why| error(span, why))
}

fn append(out: &mut String, mut part: &str) -> crate::hir_eval::NumericResult<()> {
    const CHUNK_BYTES: usize = 64 * 1024;
    while part.len() > CHUNK_BYTES {
        let mut boundary = CHUNK_BYTES;
        while !part.is_char_boundary(boundary) {
            boundary -= 1;
        }
        let (head, tail) = part.split_at(boundary);
        out.push_str(head);
        crate::hir_eval::cancellation::poll()?;
        part = tail;
    }
    out.push_str(part);
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::{value::Text, RuntimeOptions};

    #[test]
    fn text_concatenation_keeps_utf8_whole_across_copy_checkpoints() {
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let left = "x".repeat(64 * 1024 - 1) + "é";
        let right = "e\u{0301}";
        let parts = [
            V::String(Text::copy(&left).unwrap()),
            V::String(Text::copy(right).unwrap()),
        ];
        let expected_len = left.len() + right.len();
        let budget = resources::active_work_budget().unwrap();
        let work_before = budget.remaining();
        let memory_before = resources::available_memory();
        let Ok(V::String(out)) = concatenate(&parts, Span::default()) else {
            panic!("concatenation must produce a string");
        };
        assert_eq!(
            work_before - budget.remaining(),
            parts.len() + resources::byte_work(expected_len)
        );
        assert_eq!(&*out, left + right);
        assert!(memory_before - resources::available_memory() >= expected_len);
        drop(out);
        assert_eq!(resources::available_memory(), memory_before);
    }
}
