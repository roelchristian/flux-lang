//! Shared VM predicate frames and canonical tracked filtering/gather policy.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::FilterSite,
    hir_eval::{
        as_bool,
        resources::{self, SharedValues, TrackedVec},
        value::{collection, wrap_shared, Collection},
    },
};

pub(super) struct FilterPending {
    source: Collection,
    output: TrackedVec<V>,
    predicate: V,
    signature: Type,
    signature_storage: Option<resources::MemoryReservation>,
    next: usize,
    awaiting: Option<V>,
    span: Span,
}
pub(super) enum FilterStep {
    Done(V),
    Call(NativeRequest, FilterPending),
}

pub(super) fn start_filter(
    eval: &mut Eval<'_>,
    predicate: V,
    signature: Type,
    source: Collection,
    span: Span,
) -> R<FilterStep> {
    FilterPending {
        source,
        output: TrackedVec::new(),
        predicate,
        signature,
        signature_storage: None,
        next: 0,
        awaiting: None,
        span,
    }
    .step(eval)
}

pub(super) fn filter_step(step: FilterStep) -> NativeStep {
    match step {
        FilterStep::Done(value) => NativeStep::Done(value),
        FilterStep::Call(request, pending) => {
            NativeStep::Call(request, NativePending::Filter(pending))
        }
    }
}

impl FilterPending {
    fn step(mut self, eval: &mut Eval<'_>) -> R<FilterStep> {
        if self.next == self.source.len() {
            return Ok(FilterStep::Done(wrap_shared(
                SharedValues::from_tracked(self.output),
                self.source.schema().cloned(),
            )));
        }
        let argument = self
            .source
            .get_tracked(self.next, self.span)?
            .ok_or_else(|| invariant(self.span, "checked filter source lost its row"))?;
        self.next += 1;
        // Canonical Filter fetches the row before its real predicate request.
        // The retained witness backing is admitted once at that boundary.
        if self.signature_storage.is_none() {
            let bytes = super::super::type_heap_bytes(&self.signature)
                .map_err(|why| error(self.span, why))?;
            self.signature_storage =
                Some(resources::reserve(bytes).map_err(|why| error(self.span, why))?);
        }
        let request = NativeRequest::checked(
            &self.predicate,
            &self.signature,
            argument.clone(),
            self.span,
            eval.backend,
        )?;
        self.awaiting = Some(argument);
        Ok(FilterStep::Call(request, self))
    }
    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<FilterStep> {
        let row = self
            .awaiting
            .take()
            .ok_or_else(|| invariant(self.span, "filter has no pending row"))?;
        if as_bool(&value).map_err(|why| error(self.span, why))? {
            self.output
                .try_push(row)
                .map_err(|why| error(self.span, why))?;
        }
        self.step(eval)
    }
}
fn filter_mask(mask: SharedValues<V>, source: Collection, span: Span) -> R<V> {
    if mask.len() != source.len() {
        return Err(error(span, "mask length differs from collection length"));
    }
    if let Collection::Table(table) = &source {
        if table.columnar() {
            let mut selected =
                TrackedVec::try_with_capacity(table.len()).map_err(|why| error(span, why))?;
            for (index, value) in mask.iter().enumerate() {
                if as_bool(value).map_err(|why| error(span, why))? {
                    selected.try_push(index).map_err(|why| error(span, why))?;
                }
            }
            return table.gather_tracked(selected, span);
        }
    }
    let mut output = TrackedVec::new();
    for (index, value) in mask.iter().enumerate() {
        if as_bool(value).map_err(|why| error(span, why))? {
            let row = source
                .get_tracked(index, span)?
                .ok_or_else(|| invariant(span, "checked collection index is absent"))?;
            output.try_push(row).map_err(|why| error(span, why))?;
        }
    }
    Ok(wrap_shared(
        SharedValues::from_tracked(output),
        source.schema().cloned(),
    ))
}
impl Machine<'_> {
    pub(super) fn filter_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: FilterSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == CoreOp::Filter && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified filter origin"))?;
        let [predicate, _] = call.operands() else {
            return Err(invariant(span, "filter has no predicate"));
        };
        let CallArgs::Binary([predicate_value, source]) = args else {
            return Err(invariant(span, "filter lost its operands"));
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Filter(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified filter destination"))?;
        eval.tick(span)?;
        eval.record(Event::VmOwnedFilter);
        let source = collection(source, span)?;
        if site.mask {
            let V::Sequence(mask) = predicate_value else {
                return Err(invariant(span, "verified filter mask is not a sequence"));
            };
            self.put(dest, filter_mask(mask, source, span)?, span)?;
            eval.record(Event::VmFilterPublication);
            return Ok(());
        }
        let signature = eval.type_at(&eval.p.node(*predicate).ty, self.active.env);
        let next = filter_step(start_filter(
            eval,
            predicate_value,
            signature,
            source,
            span,
        )?);
        self.advance_native(eval, destination, NativeFamily::Filter, next, None, span)
    }
}
#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod tests;
