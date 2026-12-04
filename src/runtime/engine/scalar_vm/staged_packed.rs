//! Value-only activation after the producer and the first checked real
//! negation have returned. The ordinary path still owns every other call.
use super::*;
use crate::hir::LiftMode;
use crate::hir_eval::{array::packed, resources};

impl Machine<'_> {
    pub(super) fn attempt_staged_packed(
        &mut self,
        eval: &mut Eval<'_>,
        pc: Pc,
        span: Span,
    ) -> R<bool> {
        // Keep the generic path for controlled executions. In particular,
        // correctness does not depend on a replay of a cancelled prefix.
        if eval.backend != ExecutionBackend::Vm || eval.controlled || !resources::optimized() {
            return Ok(false);
        }
        let ir = ExecutionIr::from_prepared(eval.p);
        let Some(site) = self
            .image
            .code
            .staged_negate_entry(ir, self.active.function, pc)
        else {
            return Ok(false);
        };
        let held = self.index(site.held, span)?;
        let eligible = match self.regs.get_mut(held).and_then(|slot| slot.as_ref()) {
            Some(V::Dense(value)) => value.real_slice().is_some_and(has_suffix_headroom),
            _ => false,
        };
        if !eligible {
            return Ok(false);
        }

        // The actual preceding packed checked negation produced this finite
        // real buffer. The remaining two negations are its bitwise inverse
        // twice, including signed zero. Keep both authored call and volume
        // charges, and settle the middle expression with its normal guard
        // and frame release before entering the outer operation.
        let value = self.take(site.held, span)?;
        self.charge_staged_negate(eval, &value, span)?;
        self.put(site.middle, value, span)?;
        self.end_value(eval, site.middle, span)?;

        let outer_span = self.image.code.span(site.outer);
        let value = self.take(site.middle, outer_span)?;
        self.charge_staged_negate(eval, &value, outer_span)?;
        self.put(site.output, value, outer_span)?;
        self.active.pc = site.finish;
        eval.record(Event::VmStagedPackedCommit);
        Ok(true)
    }

    fn charge_staged_negate(&mut self, eval: &mut Eval<'_>, value: &V, span: Span) -> R<()> {
        self.scopes
            .last_mut()
            .ok_or_else(|| invariant(span, "verified staged negation has no expression scope"))?
            .builtin = true;
        eval.tick(span)?;
        let work = packed::dense_work(std::slice::from_ref(value), Some(LiftMode::LeftArray))
            .map_err(|why| error(span, why))?
            .ok_or_else(|| invariant(span, "verified staged negation lost its dense operand"))?;
        eval.charge_work(work, span)
    }
}

// The ordinary suffix needs one additional packed buffer at a time: each
// stage releases its input before the next allocation. Choose the generic
// suffix before touching the input if that reservation would not fit.
fn has_suffix_headroom(cells: &[f64]) -> bool {
    std::mem::size_of_val(cells) <= resources::available_memory()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ResourcePolicy, RuntimeOptions};

    #[test]
    fn staged_negate_respects_ordinary_suffix_memory_headroom() {
        let cells = [0.0; 6];
        let bytes = std::mem::size_of_val(&cells);
        let _scope = resources::enter(RuntimeOptions {
            resources: ResourcePolicy {
                max_memory: 2 * bytes,
                ..ResourcePolicy::default()
            },
            ..RuntimeOptions::default()
        })
        .unwrap();
        let _held_result = resources::reserve(bytes).unwrap();
        assert!(has_suffix_headroom(&cells));
        {
            let _already_live = resources::reserve(1).unwrap();
            assert!(!has_suffix_headroom(&cells));
        }
        assert!(has_suffix_headroom(&cells));
    }
}
