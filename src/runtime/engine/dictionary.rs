//! Dictionary construction is ordered evaluation, not an eager variadic call.
use super::Eval;
use crate::{
    hir::{ExprId, Span},
    hir_eval::{canonical_key_work, error, invariant, key_with_budget, resources, Key, R, V},
};
use std::collections::HashSet;

impl Eval<'_> {
    pub(super) fn dictionary(
        &mut self,
        entries: &[(ExprId, ExprId)],
        env: usize,
        span: Span,
    ) -> R<V> {
        let program = self.p;
        let operands = entries.iter().map(|&(k, v)| (program.node(k).span, k, v));
        self.build_dictionary(entries.len(), operands, span, |eval, id, _| {
            eval.eval(id, env)
        })
    }

    pub(super) fn comprehension_dictionary(
        &mut self,
        key: V,
        value: V,
        entries: V,
        span: Span,
    ) -> R<V> {
        let V::Sequence(entries) = entries else {
            return Err(invariant(
                span,
                "checked dictionary entries must be a sequence",
            ));
        };
        let operands = entries
            .iter()
            .map(|item| (span, (&key, item), (&value, item)));
        self.build_dictionary(
            entries.len(),
            operands,
            span,
            |eval, (callback, item), at| eval.apply_one(callback.clone(), item.clone(), at),
        )
    }

    fn build_dictionary<T>(
        &mut self,
        count: usize,
        entries: impl Iterator<Item = (Span, T, T)>,
        span: Span,
        mut evaluate: impl FnMut(&mut Self, T, Span) -> R<V>,
    ) -> R<V> {
        let mut builder = DictionaryBuilder::begin(count, span)?;
        for (key_at, key_operand, value_operand) in entries {
            let key_value = evaluate(self, key_operand, key_at)?;
            builder.accept_key(self, key_value, key_at)?;
            builder.accept_value(evaluate(self, value_operand, key_at)?)?;
        }
        builder.finish()
    }
}

/// Owns the output and temporary key index from preflight until publication.
/// A key must be admitted before evaluating its value, and at most one such
/// key can be pending. Dropping unfinished construction publishes nothing.
pub(super) struct DictionaryBuilder {
    count: usize,
    span: Span,
    // Field order preserves the lifetime on failure: the unfinished key
    // drops first, followed by index scratch, output cells and their lease.
    pending: Option<V>,
    seen: HashSet<Key>,
    key_memory: Vec<resources::MemoryReservation>,
    _lease_space: resources::MemoryReservation,
    _index_memory: resources::MemoryReservation,
    output: Vec<(V, V)>,
    output_memory: resources::MemoryReservation,
}

impl DictionaryBuilder {
    pub(super) fn begin(count: usize, span: Span) -> R<Self> {
        if count > resources::limits().max_elements {
            return Err(error(
                span,
                "dictionary exceeds the collection element limit",
            ));
        }
        let no_space = || error(span, "dictionary allocation exceeds host resources");
        let output_memory =
            resources::reserve_for::<(V, V)>(count).map_err(|why| error(span, why))?;
        let mut output = Vec::new();
        output.try_reserve_exact(count).map_err(|_| no_space())?;

        // A portable conservative bound for a hash table at its load threshold,
        // including control bytes, rounded up for small/sparse tables.
        let buckets = if count == 0 {
            0
        } else {
            count
                .checked_mul(2)
                .and_then(usize::checked_next_power_of_two)
                .ok_or_else(no_space)?
                .max(4)
        };
        let index_memory =
            resources::reserve_for::<(Key, u8)>(buckets).map_err(|why| error(span, why))?;
        let lease_space = resources::reserve_for::<resources::MemoryReservation>(count)
            .map_err(|why| error(span, why))?;
        let mut key_memory = Vec::new();
        key_memory
            .try_reserve_exact(count)
            .map_err(|_| no_space())?;
        // Text keys hash immutable bytes; their allocation leases are not key data.
        #[allow(clippy::mutable_key_type)]
        let mut seen = HashSet::new();
        seen.try_reserve(count).map_err(|_| no_space())?;
        Ok(Self {
            count,
            span,
            output,
            output_memory,
            _index_memory: index_memory,
            _lease_space: lease_space,
            key_memory,
            seen,
            pending: None,
        })
    }

    pub(super) fn accept_key(&mut self, eval: &mut Eval<'_>, value: V, at: Span) -> R<()> {
        self.accept_key_with_meter(value, at, |units, at| eval.charge_work(units, at))
    }

    fn accept_key_with_meter(
        &mut self,
        value: V,
        at: Span,
        charge_work: impl FnOnce(usize, Span) -> R<()>,
    ) -> R<()> {
        if self.pending.is_some() || self.output.len() == self.count {
            return Err(invariant(at, "unexpected checked dictionary key"));
        }
        // The root key's slot is already reserved by the index. Admit the
        // key's nested/variable-width payload against currently live memory.
        let available = resources::available_memory();
        let mut budget = available.saturating_add(size_of::<Key>());
        let key = key_with_budget(&value, &mut budget, 0).ok_or_else(|| {
            error(
                at,
                "dictionary key exceeds supported hash complexity or tracked memory limit",
            )
        })?;
        let extra = available.saturating_sub(budget);
        charge_work(canonical_key_work(extra), at)?;
        let memory = (extra != 0)
            .then(|| resources::reserve(extra).map_err(|why| error(at, why)))
            .transpose()?;
        if !self.seen.insert(key) {
            return Err(error(at, "duplicate dictionary key"));
        }
        self.key_memory.extend(memory);
        self.pending = Some(value);
        Ok(())
    }

    pub(super) fn accept_value(&mut self, value: V) -> R<()> {
        let key = self
            .pending
            .take()
            .ok_or_else(|| invariant(self.span, "checked dictionary value has no admitted key"))?;
        self.output.push((key, value));
        Ok(())
    }

    pub(super) fn finish(self) -> R<V> {
        if self.pending.is_some() || self.output.len() != self.count {
            return Err(invariant(self.span, "incomplete checked dictionary"));
        }
        Ok(V::Dict(resources::SharedValues::adopt(
            self.output,
            vec![self.output_memory],
        )))
    }
}

#[cfg(test)]
mod tests;
