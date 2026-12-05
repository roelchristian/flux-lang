//! Keep contraction mapping and left-folding in their checked cell order.
use super::super::{call_args::CallArgs, type_heap_bytes};
use super::{
    dyadic_demand::{DyadicReturn, DyadicStage},
    native_demand::{NativeFamily, NativePending, NativeStep},
    *,
};
use crate::{
    hir::executable::DerivedContractionSite,
    hir_eval::{
        array::{DerivedContraction, DerivedStep},
        resources,
    },
};

#[derive(Clone, Copy)]
enum Callback {
    Pair = 0,
    Reduce = 1,
}

pub(super) struct DerivedContractionPending {
    work: DerivedContraction,
    callbacks: [V; 2],
    signatures: [Type; 2],
    active: Callback,
    stage: DyadicStage,
    span: Span,
    _storage: resources::MemoryReservation,
}

impl DerivedContractionPending {
    fn request(mut self: Box<Self>, eval: &Eval<'_>, step: DerivedStep) -> R<NativeStep> {
        let (active, pair) = match step {
            DerivedStep::Pair(pair) => (Callback::Pair, pair),
            DerivedStep::Fold(pair) => (Callback::Reduce, pair),
            DerivedStep::Done => return self.work.finish(self.span).map(NativeStep::Done),
        };
        let index = active as usize;
        let (request, stage) = DyadicStage::request(
            eval,
            &self.callbacks[index],
            &self.signatures[index],
            pair,
            self.span,
        )?;
        self.active = active;
        self.stage = stage;
        Ok(NativeStep::Call(
            request,
            NativePending::DerivedContraction(self),
        ))
    }

    pub(super) fn accept(mut self: Box<Self>, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        match self.stage.accept(
            eval,
            &self.signatures[self.active as usize],
            value,
            self.span,
        )? {
            DyadicReturn::Request(request) => Ok(NativeStep::Call(
                request,
                NativePending::DerivedContraction(self),
            )),
            DyadicReturn::Value(value) => {
                let step = self.work.advance(Some(value), self.span)?;
                self.request(eval, step)
            }
        }
    }
}

impl Machine<'_> {
    pub(super) fn derived_contraction_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: DerivedContractionSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified derived contraction");
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == CoreOp::ArrayDerivedContract && call.span() == span)
            .ok_or_else(invalid)?;
        let [_, _, reduce_ty, pair_ty, _, _] = call.operands() else {
            return Err(invalid());
        };
        let [left_axes, right_axes, reduce, pair, V::Dense(left), V::Dense(right)] = &*args else {
            return Err(invalid());
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::DerivedContraction(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        eval.tick(span)?;
        eval.tick(span)?;
        let mut work = DerivedContraction::new(left_axes, right_axes, left, right, eval, span)?;
        let first = work.advance(None, span)?;
        let step = if matches!(first, DerivedStep::Done) {
            NativeStep::Done(work.finish(span)?)
        } else {
            let signatures =
                [*pair_ty, *reduce_ty].map(|id| eval.type_at(&eval.p.node(id).ty, self.active.env));
            let bytes =
                signatures
                    .iter()
                    .try_fold(size_of::<DerivedContractionPending>(), |sum, ty| {
                        let bytes = type_heap_bytes(ty).map_err(|why| error(span, why))?;
                        sum.checked_add(bytes)
                            .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))
                    })?;
            let storage = resources::reserve(bytes).map_err(|why| error(span, why))?;
            Box::new(DerivedContractionPending {
                work,
                callbacks: [pair.clone(), reduce.clone()],
                signatures,
                active: Callback::Pair,
                stage: DyadicStage::Item { mark: None },
                span,
                _storage: storage,
            })
            .request(eval, first)?
        };
        self.advance_native(
            eval,
            destination,
            NativeFamily::DerivedContraction,
            step,
            None,
            span,
        )
    }
}
