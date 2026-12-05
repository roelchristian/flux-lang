//! Schedule both curried applications using the checked native return stack.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{
        retain_native_signature, NativeFamily, NativePending, NativeRequest, NativeStep,
    },
    *,
};
use crate::{
    hir::executable::PairwiseSite,
    hir_eval::{
        array::{Dense, Pairwise},
        resources,
    },
};

pub(super) struct PairwisePending {
    pairs: Pairwise,
    left: Rc<Dense>,
    right: Rc<Dense>,
    callback: V,
    signature: Type,
    second: Option<V>,
    curried_mark: Option<usize>,
    span: Span,
    _storage: resources::MemoryReservation,
}

impl PairwisePending {
    fn request(mut self: Box<Self>, eval: &Eval<'_>, (left, right): (V, V)) -> R<NativeStep> {
        let request = if let Some(request) = NativeRequest::checked_scalar_dyadic(
            &self.callback,
            &self.signature,
            || [left.clone(), right.clone()],
            self.span,
            eval.backend,
        )? {
            request
        } else {
            self.second = Some(right);
            self.curried_mark = Some(eval.frames.len());
            NativeRequest::checked(
                &self.callback,
                &self.signature,
                left,
                self.span,
                eval.backend,
            )?
        };
        Ok(NativeStep::Call(request, NativePending::Pairwise(self)))
    }

    pub(super) fn accept(mut self: Box<Self>, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        if let Some(argument) = self.second.take() {
            let Type::Fun(_, residual) = &self.signature else {
                return Err(invariant(
                    self.span,
                    "dense callback lost its residual signature",
                ));
            };
            let request =
                NativeRequest::checked(&value, residual, argument, self.span, eval.backend)?;
            return Ok(NativeStep::Call(request, NativePending::Pairwise(self)));
        }
        if let Some(mark) = self.curried_mark.take() {
            let Type::Fun(_, residual) = &self.signature else {
                return Err(invariant(
                    self.span,
                    "dense callback lost its checked signature",
                ));
            };
            let Type::Fun(_, output) = residual.as_ref() else {
                return Err(invariant(
                    self.span,
                    "dense callback lost its checked result",
                ));
            };
            eval.finish_checked_frame_scope(mark, &value, output);
        }
        self.pairs.push(value);
        if let Some(pair) = self.pairs.next(&self.left, &self.right) {
            self.request(eval, pair)
        } else {
            self.pairs.finish(self.span).map(NativeStep::Done)
        }
    }
}

impl Machine<'_> {
    pub(super) fn pairwise_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: PairwiseSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified dense pairwise call");
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(invalid)?;
        let [function, _, _] = call.operands() else {
            return Err(invalid());
        };
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Pairwise(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        let [callback, left, right] = <[V; 3]>::try_from(args.into_vec()).map_err(|_| invalid())?;
        let step = prepare_pairwise(
            eval,
            site.operation,
            (callback, left, right),
            |eval| {
                (
                    eval.type_at(&eval.p.node(*function).ty, self.active.env),
                    None,
                )
            },
            span,
        )?;
        self.advance_native(eval, destination, NativeFamily::Pairwise, step, None, span)
    }
}

pub(super) fn prepare_pairwise(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    (callback, left, right): (V, V, V),
    signature: impl FnOnce(&Eval<'_>) -> (Type, Option<resources::MemoryReservation>),
    span: Span,
) -> R<NativeStep> {
    // Match the witnessed dense dispatch and the array kernel entry.
    eval.tick(span)?;
    eval.tick(span)?;
    let (V::Dense(left), V::Dense(right)) = (left, right) else {
        return Err(invariant(span, "invalid verified dense pairwise call"));
    };
    let mut pairs = Pairwise::new(operation == CoreOp::ArrayOuter, &left, &right, span)?;
    let Some(pair) = pairs.next(&left, &right) else {
        return pairs.finish(span).map(NativeStep::Done);
    };
    let (signature, storage) = signature(eval);
    let storage = retain_native_signature::<PairwisePending>(&signature, storage, span)?;
    Box::new(PairwisePending {
        pairs,
        left,
        right,
        callback,
        signature,
        second: None,
        curried_mark: None,
        span,
        _storage: storage,
    })
    .request(eval, pair)
}
