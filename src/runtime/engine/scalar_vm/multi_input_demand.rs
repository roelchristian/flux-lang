//! Resume each curried stage before moving to the next dense frame cell.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::MultiInputSite,
    hir_eval::{array::MultiInput, resources},
};

pub(super) struct MultiInputPending {
    inputs: MultiInput,
    callback: V,
    signature: Type,
    stage: usize,
    width: usize,
    mark: Option<usize>,
    span: Span,
    _storage: resources::MemoryReservation,
}

impl MultiInputPending {
    fn signature_at(&self, stage: usize) -> R<&Type> {
        let mut signature = &self.signature;
        for _ in 0..stage {
            let Type::Fun(_, rest) = signature else {
                return Err(invariant(
                    self.span,
                    "dense callback lost its residual signature",
                ));
            };
            signature = rest;
        }
        Ok(signature)
    }

    fn first(mut self: Box<Self>, eval: &Eval<'_>) -> R<NativeStep> {
        if let Some([left, right]) = self.inputs.peek_pair() {
            if let Some(request) = NativeRequest::checked_scalar_dyadic(
                &self.callback,
                &self.signature,
                || [left.clone(), right.clone()],
                self.span,
                eval.backend,
            )? {
                self.inputs.clear_arguments();
                self.stage = self.width;
                return Ok(NativeStep::Call(request, NativePending::MultiInput(self)));
            }
        }
        self.mark = Some(eval.frames.len());
        self.stage = 0;
        self.inputs.stack_arguments();
        let callback = self.callback.clone();
        self.request(eval, &callback)
    }

    fn request(mut self: Box<Self>, eval: &Eval<'_>, callback: &V) -> R<NativeStep> {
        let argument = self
            .inputs
            .pop_argument()
            .ok_or_else(|| invariant(self.span, "dense callback lost a checked argument"))?;
        let request = NativeRequest::checked(
            callback,
            self.signature_at(self.stage)?,
            argument,
            self.span,
            eval.backend,
        )?;
        self.stage += 1;
        Ok(NativeStep::Call(request, NativePending::MultiInput(self)))
    }

    pub(super) fn accept(mut self: Box<Self>, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        if self.stage < self.width {
            return self.request(eval, &value);
        }
        if let Some(mark) = self.mark.take() {
            eval.finish_checked_frame_scope(mark, &value, self.signature_at(self.width)?);
        }
        self.inputs.push(value);
        if self.inputs.next(eval, self.span)? {
            self.first(eval)
        } else {
            self.inputs.finish(self.span).map(NativeStep::Done)
        }
    }
}

impl Machine<'_> {
    pub(super) fn multi_input_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: MultiInputSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified dense multi-input call");
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(invalid)?;
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::MultiInput(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        // Witnessed dispatch and the dense array kernel charge separately.
        eval.tick(span)?;
        eval.tick(span)?;
        let (mut inputs, callback, function) = match (site.operation, &*args, call.operands()) {
            (CoreOp::ArrayRankPair, [ranks, callback, left, right], [_, function, _, _]) => (
                MultiInput::rank_pair(ranks, left, right, eval, span)?,
                callback,
                function,
            ),
            (CoreOp::ArrayRankMany, [ranks, callback, V::Tuple(values)], [_, function, _]) => (
                MultiInput::rank_many(ranks, values, site.width, eval, span)?,
                callback,
                function,
            ),
            (CoreOp::ArrayCartesianMany, [callback, V::Tuple(values)], [function, _]) => (
                MultiInput::cartesian(values, site.width, eval, span)?,
                callback,
                function,
            ),
            _ => return Err(invalid()),
        };
        let step = if inputs.next(eval, span)? {
            let signature = eval.type_at(&eval.p.node(*function).ty, self.active.env);
            let bytes = super::super::type_heap_bytes(&signature)
                .map_err(|why| error(span, why))?
                .checked_add(size_of::<MultiInputPending>())
                .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))?;
            let storage = resources::reserve(bytes).map_err(|why| error(span, why))?;
            Box::new(MultiInputPending {
                inputs,
                callback: callback.clone(),
                signature,
                stage: 0,
                width: site.width,
                mark: None,
                span,
                _storage: storage,
            })
            .first(eval)?
        } else {
            NativeStep::Done(inputs.finish(span)?)
        };
        self.advance_native(
            eval,
            destination,
            NativeFamily::MultiInput,
            step,
            None,
            span,
        )
    }
}
