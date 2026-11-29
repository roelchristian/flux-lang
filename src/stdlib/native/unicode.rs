//! Explicit Unicode 17 grapheme segmentation and normalization.
use super::{error, string, CoreOp, Span, R, TEXT_LIMIT, V};
use crate::hir_eval::{
    cancellation::{self, Periodic},
    exact_i128,
    resources::{self, SharedValues, TrackedVec},
    value::Text,
    Domain,
};
use unicode_normalization::{
    char::{canonical_combining_class, decompose_canonical, decompose_compatible},
    UnicodeNormalization,
};
use unicode_segmentation::UnicodeSegmentation;

fn debit(units: usize, span: Span) -> R<()> {
    resources::charge_native_work(units).map_err(|why| error(span, why))
}

fn graphemes(text: &str, collect: bool, span: Span) -> R<V> {
    let checkpoint = Periodic::new();
    let mut parts = TrackedVec::new();
    let limit = resources::limits().max_elements;
    let mut count = 0;
    for cluster in text.graphemes(true) {
        checkpoint.step().map_err(|why| error(span, why))?;
        count += 1;
        if collect {
            if count > limit {
                return Err(error(span, "grapheme result exceeds the collection limit"));
            }
            debit(1 + resources::byte_work(cluster.len()), span)?;
            parts
                .try_push(string(cluster, span)?)
                .map_err(|why| error(span, why))?;
        }
    }
    cancellation::checkpoint(span)?;
    if collect {
        Ok(V::Sequence(SharedValues::from_tracked(parts)))
    } else {
        Ok(exact_i128(count as i128, Domain::Natural))
    }
}

#[derive(Clone, Copy)]
enum Form {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
}

impl Form {
    fn compatibility(self) -> bool {
        matches!(self, Self::Nfkc | Self::Nfkd)
    }

    fn apply(self, text: &str, span: Span) -> R<V> {
        match self {
            Self::Nfc => normalize(|| text.nfc(), span),
            Self::Nfd => normalize(|| text.nfd(), span),
            Self::Nfkc => normalize(|| text.nfkc(), span),
            Self::Nfkd => normalize(|| text.nfkd(), span),
        }
    }
}

/// Count decomposed scalars and size the dependency's largest potential
/// pending segment before it grows its buffers. The dependency performs all
/// decomposition, stable canonical ordering, and composition.
fn admit_normalization(text: &str, form: Form, span: Span) -> R<resources::MemoryReservation> {
    let mut run = 0usize;
    let mut longest_run = 0;
    let mut largest_expansion = 0;
    let mut decomposed = 0usize;
    let mut sort_work = 0usize;
    let checkpoint = Periodic::new();
    let ordering_cost = |n: usize| n.saturating_mul(n.max(1).ilog2() as usize);
    for c in text.chars() {
        checkpoint.step().map_err(|why| error(span, why))?;
        let mut expansion = 0;
        let accept = |ch| {
            expansion += 1;
            if canonical_combining_class(ch) == 0 {
                sort_work = sort_work.saturating_add(ordering_cost(run));
                run = 0;
            } else {
                run += 1;
                longest_run = longest_run.max(run);
            }
        };
        if form.compatibility() {
            decompose_compatible(c, accept);
        } else {
            decompose_canonical(c, accept);
        }
        largest_expansion = largest_expansion.max(expansion);
        decomposed = decomposed.saturating_add(expansion);
    }
    sort_work = sort_work.saturating_add(ordering_cost(run));
    // Processing the decomposed scalars twice and sorting each pending run
    // are metered separately from scanning and writing UTF-8 bytes.
    debit(
        resources::byte_work(
            decomposed
                .saturating_mul(3)
                .saturating_add(sort_work.saturating_mul(2)),
        ),
        span,
    )?;
    let segment = longest_run + largest_expansion + 1;
    // Both dependency buffers have four inline entries. Above that, allow
    // space for their rounded capacities and for the stable sort's scratch.
    let scratch = if segment > 4 {
        segment
            .checked_next_power_of_two()
            .and_then(|capacity| capacity.checked_mul(32))
            .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))?
    } else {
        0
    };
    resources::reserve(scratch).map_err(|why| error(span, why))
}

fn normalize<I: Iterator<Item = char>>(chars: impl Fn() -> I, span: Span) -> R<V> {
    let checkpoint = Periodic::new();
    let bytes = chars().try_fold(0usize, |len, ch| {
        checkpoint.step().map_err(|why| error(span, why))?;
        let len = len + ch.len_utf8();
        if len > TEXT_LIMIT {
            return Err(error(span, "normalized output exceeds the text limit"));
        }
        Ok(len)
    })?;
    debit(resources::byte_work(bytes), span)?;
    Text::try_build(bytes, |out| {
        let checkpoint = Periodic::new();
        for ch in chars() {
            checkpoint.step()?;
            out.push(ch);
        }
        cancellation::poll()
    })
    .map(V::String)
    .map_err(|why| error(span, why))
}

pub(super) fn apply(op: CoreOp, args: &[V], span: Span) -> R<V> {
    use CoreOp::*;
    let [V::String(text)] = args else {
        return Err(super::super::invariant(
            span,
            "invalid Unicode text operands",
        ));
    };
    if text.len() > TEXT_LIMIT {
        return Err(error(span, "Unicode text input exceeds the text limit"));
    }
    cancellation::checkpoint(span)?;
    debit(resources::byte_work(text.len()), span)?;
    let form = match op {
        StrGraphemes => return graphemes(text, true, span),
        StrGraphemeCount => return graphemes(text, false, span),
        StrNfc => Form::Nfc,
        StrNfd => Form::Nfd,
        StrNfkc => Form::Nfkc,
        StrNfkd => Form::Nfkd,
        _ => return Err(super::super::invariant(span, "invalid Unicode operation")),
    };
    if text.is_ascii() {
        return Ok(V::String(text.clone()));
    }
    let _scratch = admit_normalization(text, form, span)?;
    form.apply(text, span)
}
