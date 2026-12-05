//! Seedless left reductions and inclusive prefixes on the checked return stack.
use super::super::{call_args::CallArgs, type_heap_bytes};
use super::{
    dyadic_demand::{DyadicReturn, DyadicStage},
    native_demand::{NativeFamily, NativePending, NativeStep},
    *,
};
use crate::{
    hir::executable::SequenceReductionSite,
    hir_eval::resources::{self, SharedValues, ValueBuilder},
};

enum ReductionOutput {
    Last,
    Prefix(ValueBuilder<V>),
}

struct Reduction {
    source: SharedValues<V>,
    output: ReductionOutput,
    reducer: V,
    signature: Type,
    signature_storage: Option<resources::MemoryReservation>,
    next: usize,
    span: Span,
}

pub(super) struct SequenceReductionPending {
    reduction: Reduction,
    stage: DyadicStage,
}

impl Reduction {
    fn append(mut self, eval: &mut Eval<'_>, accumulator: V) -> R<NativeStep> {
        let span = self.span;
        let failure = |why| error(span, why);
        if let ReductionOutput::Prefix(output) = &mut self.output {
            output.push(Ok(accumulator.clone()), failure)?;
        }
        let Some(element) = self.source.get(self.next) else {
            let value = match self.output {
                ReductionOutput::Prefix(output) => V::Sequence(output.finish().map_err(failure)?),
                ReductionOutput::Last => V::Optional(Some(Rc::new(accumulator))),
            };
            return Ok(NativeStep::Done(value));
        };
        if matches!(self.output, ReductionOutput::Prefix(_)) {
            eval.charge_work(1, span)?;
        }
        let element = element.clone();
        self.next += 1;
        if self.signature_storage.is_none() {
            let bytes = type_heap_bytes(&self.signature).map_err(failure)?;
            self.signature_storage = Some(resources::reserve(bytes).map_err(failure)?);
        }
        let (request, stage) = DyadicStage::request(
            eval,
            &self.reducer,
            &self.signature,
            [accumulator, element],
            span,
        )?;
        Ok(NativeStep::Call(
            request,
            NativePending::SequenceReduction(SequenceReductionPending {
                reduction: self,
                stage,
            }),
        ))
    }
}

impl SequenceReductionPending {
    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let reduction = &self.reduction;
        match self
            .stage
            .accept(eval, &reduction.signature, value, reduction.span)?
        {
            DyadicReturn::Request(request) => Ok(NativeStep::Call(
                request,
                NativePending::SequenceReduction(self),
            )),
            DyadicReturn::Value(value) => self.reduction.append(eval, value),
        }
    }
}

impl Machine<'_> {
    pub(super) fn sequence_reduction_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: SequenceReductionSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified sequence reduction");
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(invalid)?;
        let CallArgs::Binary([reducer, V::Sequence(source)]) = args else {
            return Err(invalid());
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::SequenceReduction(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;

        let scan = site.operation == CoreOp::InclusiveScan;
        let family = if scan {
            eval.tick(span)?;
            eval.record(Event::VmOwnedInclusiveScan);
            NativeFamily::InclusiveScan
        } else {
            // Seedless reduction charges the reducer applications. No
            // prefix allocation or per-item scan charge is needed.
            eval.record(Event::VmOwnedSequenceReduce);
            NativeFamily::SequenceReduce
        };
        let step = if source.len() <= 1 {
            if scan {
                eval.charge_work(source.len(), span)?;
                NativeStep::Done(V::Sequence(source))
            } else {
                NativeStep::Done(V::Optional(source.first().cloned().map(Rc::new)))
            }
        } else {
            let (output, accumulator, item) = match eval.type_at(call.result(), self.active.env) {
                Type::Seq(item) if scan => {
                    let prefix =
                        ValueBuilder::try_slots(source.len()).map_err(|why| error(span, why))?;
                    eval.charge_work(1, span)?;
                    (ReductionOutput::Prefix(prefix), item.clone(), item)
                }
                Type::Optional(accumulator) if !scan => {
                    let Type::Seq(item) =
                        eval.type_at(&eval.p.node(call.operands()[1]).ty, self.active.env)
                    else {
                        return Err(invalid());
                    };
                    (ReductionOutput::Last, accumulator, item)
                }
                _ => return Err(invalid()),
            };
            let signature = Type::Fun(accumulator.clone(), Box::new(Type::Fun(item, accumulator)));
            let first = source[0].clone();
            Reduction {
                source,
                output,
                reducer,
                signature,
                signature_storage: None,
                next: 1,
                span,
            }
            .append(eval, first)?
        };
        self.advance_native(eval, destination, family, step, None, span)
    }
}

#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod tests;
