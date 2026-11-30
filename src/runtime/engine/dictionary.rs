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
            |eval, (callback, item), at| eval.apply(callback.clone(), vec![item.clone()], at),
        )
    }

    fn build_dictionary<T>(
        &mut self,
        count: usize,
        entries: impl Iterator<Item = (Span, T, T)>,
        span: Span,
        mut evaluate: impl FnMut(&mut Self, T, Span) -> R<V>,
    ) -> R<V> {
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
        let _index_memory =
            resources::reserve_for::<(Key, u8)>(buckets).map_err(|why| error(span, why))?;
        let _lease_space = resources::reserve_for::<resources::MemoryReservation>(count)
            .map_err(|why| error(span, why))?;
        let mut key_memory = Vec::new();
        key_memory
            .try_reserve_exact(count)
            .map_err(|_| no_space())?;
        // Text keys hash immutable bytes; their allocation leases are not key data.
        #[allow(clippy::mutable_key_type)]
        let mut seen = HashSet::new();
        seen.try_reserve(count).map_err(|_| no_space())?;
        for (key_at, key_operand, value_operand) in entries {
            let key_value = evaluate(self, key_operand, key_at)?;
            // The root key's slot is already reserved by the index. Admit the
            // key's nested/variable-width payload against currently live memory.
            let available = resources::available_memory();
            let mut budget = available.saturating_add(size_of::<Key>());
            let key = key_with_budget(&key_value, &mut budget, 0).ok_or_else(|| {
                error(
                    key_at,
                    "dictionary key exceeds supported hash complexity or tracked memory limit",
                )
            })?;
            let extra = available.saturating_sub(budget);
            self.charge_work(canonical_key_work(extra), key_at)?;
            if extra != 0 {
                key_memory.push(resources::reserve(extra).map_err(|why| error(key_at, why))?);
            }
            if !seen.insert(key) {
                return Err(error(key_at, "duplicate dictionary key"));
            }
            output.push((key_value, evaluate(self, value_operand, key_at)?));
        }
        Ok(V::Dict(resources::SharedValues::adopt(
            output,
            vec![output_memory],
        )))
    }
}
