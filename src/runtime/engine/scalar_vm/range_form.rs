//! Compact range construction for one verified immediate ArrayForm consumer.
use super::*;
use crate::hir_eval::{array::builder::PackedRange, resources, Domain};

impl Machine<'_> {
    pub(super) fn attempt_packed_range_form(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        range_span: Span,
    ) -> R<bool> {
        // The ordinary range has chunk cancellation checkpoints. Do not
        // replace them for an execution with a token, even if it is unset.
        if eval.backend != ExecutionBackend::Vm || eval.controlled || !resources::optimized() {
            return Ok(false);
        }
        let Some(site) = self.image.code.packed_range_form(
            ExecutionIr::from_prepared(eval.p),
            self.active.function,
            at,
        ) else {
            return Ok(false);
        };
        if site.startup && !eval.vm_startup_active {
            return Ok(false);
        }
        let read = |reg| {
            let i = self.index(reg, range_span)?;
            let Scratch::Tracked(registers) = &self.regs else {
                return Err(invariant(
                    range_span,
                    "packed range has no tracked registers",
                ));
            };
            registers
                .get(i)
                .and_then(Option::as_ref)
                .ok_or_else(|| invariant(range_span, "packed range operand not returned"))
        };
        let [lo, hi] = site.endpoints;
        let domain = if site.element == Prim::N {
            Domain::Natural
        } else {
            Domain::Integer
        };
        let Some(range) = PackedRange::from_values(read(lo)?, read(hi)?, domain) else {
            return Ok(false);
        };
        let Ok(len) = range.checked_len() else {
            return Ok(false);
        };
        if len == 0 && site.startup {
            return Ok(false);
        }

        // Both endpoints have already passed their scalar guards. The range
        // carries only exact values bounded by those endpoints.
        let mark = self
            .scopes
            .last_mut()
            .map(|scope| scope.mark)
            .ok_or_else(|| invariant(range_span, "packed range has no expression scope"))?;
        if mark != eval.frames.len() || self.scopes.len() < self.active.scopes_base + 2 {
            return Err(invariant(
                range_span,
                "packed range lost its local form scope",
            ));
        }
        self.take(lo, range_span)?;
        self.take(hi, range_span)?;
        eval.record(if site.startup {
            Event::VmStartupNumericCall
        } else {
            Event::VmNativeLeafCall
        });
        eval.tick(range_span)?; // Range core dispatch
        eval.charge_work(len, range_span)?;
        let range = range.admit(len, range_span)?;
        // No boxed result crosses the range expression boundary. Continue
        // directly to the single checked Form consumer and keep its Finish.
        self.exit_expression(eval, range_span)?;
        let span = self.image.code.span(site.form);
        let dims = self.take(site.shape, span)?;
        self.scopes
            .last_mut()
            .ok_or_else(|| invariant(span, "packed form has no expression scope"))?
            .builtin = true;
        eval.record(if site.startup {
            Event::VmStartupNumericCall
        } else {
            Event::NucleusArrayCall
        });
        eval.tick(span)?; // witnessed Form dispatch
        eval.tick(span)?; // Array dispatch
        let value = range.form(&dims, span)?;
        self.put(site.output, value, span)?;
        self.active.pc = site.finish;
        if site.startup {
            eval.record(Event::VmStartupPackedRangeForm);
        }
        Ok(true)
    }
}
