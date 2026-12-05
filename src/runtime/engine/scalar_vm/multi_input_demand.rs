//! Resume each curried stage before moving to the next collection row.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::MultiInputSite,
    hir_eval::{
        array::{aligned::AlignedRows, MultiInput},
        resources,
    },
};

pub(super) struct MultiInputPending {
    inputs: MultiInputRows,
    callback: V,
    signature: Type,
    stage: usize,
    width: usize,
    mark: Option<usize>,
    span: Span,
    _storage: resources::MemoryReservation,
}

#[allow(clippy::large_enum_variant)] // The enclosing continuation already owns tracked storage.
enum MultiInputRows {
    Dense(MultiInput),
    Aligned(AlignedRows),
}

impl MultiInputRows {
    fn next(&mut self, eval: &mut Eval<'_>, span: Span) -> R<bool> {
        match self {
            Self::Dense(inputs) => inputs.next(eval, span),
            Self::Aligned(inputs) => inputs.next(eval, span),
        }
    }

    fn argument(&mut self, stage: usize, span: Span) -> R<V> {
        match self {
            Self::Dense(inputs) => inputs
                .pop_argument()
                .ok_or_else(|| invariant(span, "dense callback lost a checked argument")),
            Self::Aligned(inputs) => inputs.argument(stage, span),
        }
    }

    fn push(&mut self, value: V, span: Span) -> R<()> {
        match self {
            Self::Dense(inputs) => {
                inputs.push(value);
                Ok(())
            }
            Self::Aligned(inputs) => inputs.push(value, span),
        }
    }

    fn finish(self, span: Span) -> R<V> {
        match self {
            Self::Dense(inputs) => inputs.finish(span),
            Self::Aligned(inputs) => inputs.finish(span),
        }
    }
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

    fn scalar_pair(&self) -> R<bool> {
        let (Type::Fun(left, _), Type::Fun(right, result)) =
            (&self.signature, self.signature_at(1)?)
        else {
            return Err(invariant(self.span, "missing dyadic callback signature"));
        };
        Ok(super::super::application::scalar_dyadic_prefix(
            &self.callback,
            left,
            right,
            result,
        ))
    }

    fn first(mut self: Box<Self>, eval: &Eval<'_>) -> R<NativeStep> {
        if self.width == 2 && self.scalar_pair()? {
            let pair = match &self.inputs {
                MultiInputRows::Dense(inputs) => inputs
                    .peek_pair()
                    .map(|[left, right]| [left.clone(), right.clone()]),
                MultiInputRows::Aligned(inputs) => Some([
                    inputs.argument(0, self.span)?,
                    inputs.argument(1, self.span)?,
                ]),
            };
            if let Some(pair) = pair {
                if let Some(request) = NativeRequest::checked_scalar_dyadic(
                    &self.callback,
                    &self.signature,
                    || pair,
                    self.span,
                    eval.backend,
                )? {
                    if let MultiInputRows::Dense(inputs) = &mut self.inputs {
                        inputs.clear_arguments();
                    }
                    self.stage = self.width;
                    return Ok(NativeStep::Call(request, NativePending::MultiInput(self)));
                }
            }
        }
        self.mark = Some(eval.frames.len());
        self.stage = 0;
        if let MultiInputRows::Dense(inputs) = &mut self.inputs {
            inputs.stack_arguments();
        }
        let callback = self.callback.clone();
        self.request(eval, &callback)
    }

    fn request(mut self: Box<Self>, eval: &Eval<'_>, callback: &V) -> R<NativeStep> {
        let argument = self.inputs.argument(self.stage, self.span)?;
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
        self.inputs.push(value, self.span)?;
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
        let invalid = || invariant(span, "invalid verified multi-input collection call");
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
        eval.tick(span)?;
        if !matches!(site.operation, CoreOp::AlignedMap | CoreOp::SequencePairMap) {
            // The dense tensor path charges dispatch and kernel entry separately.
            eval.tick(span)?;
        }
        let (mut inputs, callback, function) = match (site.operation, &*args, call.operands()) {
            (CoreOp::ArrayRankPair, [ranks, callback, left, right], [_, function, _, _]) => (
                MultiInputRows::Dense(MultiInput::rank_pair(ranks, left, right, eval, span)?),
                callback,
                function,
            ),
            (CoreOp::ArrayRankMany, [ranks, callback, V::Tuple(values)], [_, function, _]) => (
                MultiInputRows::Dense(MultiInput::rank_many(
                    ranks, values, site.width, eval, span,
                )?),
                callback,
                function,
            ),
            (CoreOp::ArrayCartesianMany, [callback, V::Tuple(values)], [function, _]) => (
                MultiInputRows::Dense(MultiInput::cartesian(values, site.width, eval, span)?),
                callback,
                function,
            ),
            (CoreOp::AlignedMap, [callback, V::Tuple(values)], [function, tuple]) => {
                let Type::Tuple(types) = &eval.p.node(*tuple).ty else {
                    return Err(invalid());
                };
                let sequence = matches!(call.result(), Type::Seq(_));
                (
                    MultiInputRows::Aligned(AlignedRows::aligned(
                        values.clone(),
                        types,
                        sequence,
                        span,
                    )?),
                    callback,
                    function,
                )
            }
            (CoreOp::SequencePairMap, [callback, left, right], [function, _, _]) => (
                MultiInputRows::Aligned(AlignedRows::pair([left.clone(), right.clone()], span)?),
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
