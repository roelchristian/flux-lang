//! Adapt a parked graph row to the native callback return stack.
use super::{scan_request, Machine, NativePending, NativeRequest, NativeStep, Span, Type};
use crate::hir_eval::{
    error, invariant, resources,
    streams::{CollectArguments, GraphDemandPending, GraphDemandStep},
    Eval, R, V,
};

pub(in super::super) struct GraphStreamPending {
    pending: Option<GraphDemandPending>,
    dyadic: Option<DyadicReturn>,
    _memory: resources::MemoryReservation,
}

struct DyadicReturn {
    item: Option<V>,
    mark: usize,
}

impl GraphStreamPending {
    pub(super) fn start(step: GraphDemandStep, eval: &mut Eval<'_>, span: Span) -> R<NativeStep> {
        match step {
            GraphDemandStep::Done(value) => Ok(NativeStep::Done(value)),
            GraphDemandStep::Call { arguments, pending } => {
                let (request, dyadic) = Self::request(eval, arguments, &pending)?;
                let memory = resources::reserve_for::<Self>(1).map_err(|why| error(span, why))?;
                Ok(NativeStep::Call(
                    request,
                    NativePending::GraphStream(Box::new(Self {
                        pending: Some(pending),
                        dyadic,
                        _memory: memory,
                    })),
                ))
            }
        }
    }

    fn request(
        eval: &mut Eval<'_>,
        arguments: CollectArguments,
        pending: &GraphDemandPending,
    ) -> R<(NativeRequest, Option<DyadicReturn>)> {
        let (callback, signature, span) = pending.callback(eval.p)?;
        match arguments {
            CollectArguments::Unary(argument) => Ok((
                NativeRequest::checked(callback, signature, argument, span, eval.backend)?,
                None,
            )),
            CollectArguments::Dyadic(args) => {
                let mark = eval.frames.len();
                let (request, item) = scan_request(callback, signature, args, span, eval.backend)?;
                Ok((request, Some(DyadicReturn { item, mark })))
            }
        }
    }

    pub(in super::super) fn accept(
        mut self: Box<Self>,
        machine: &Machine<'_>,
        eval: &mut Eval<'_>,
        value: V,
    ) -> R<NativeStep> {
        let pending = self.pending.take().expect("parked stream graph");
        if let Some(dyadic) = &mut self.dyadic {
            let (_, signature, span) = pending.callback(eval.p)?;
            let Type::Fun(_, residual) = signature else {
                return Err(invariant(
                    span,
                    "dyadic stream callback lost its residual signature",
                ));
            };
            if let Some(item) = dyadic.item.take() {
                let request = NativeRequest::checked(&value, residual, item, span, eval.backend)?;
                self.pending = Some(pending);
                return Ok(NativeStep::Call(request, NativePending::GraphStream(self)));
            }
            let Type::Fun(_, output) = residual.as_ref() else {
                return Err(invariant(
                    span,
                    "dyadic stream callback lost its output signature",
                ));
            };
            eval.finish_checked_frame_scope(dyadic.mark, &value, output);
        }
        match pending.accept(eval, value, |callback, signature, at, eval| {
            machine
                .checked_native_callable(eval, callback, signature, at)
                .map(|_| ())
        })? {
            GraphDemandStep::Done(value) => Ok(NativeStep::Done(value)),
            GraphDemandStep::Call { arguments, pending } => {
                let (request, dyadic) = Self::request(eval, arguments, &pending)?;
                self.pending = Some(pending);
                self.dyadic = dyadic;
                Ok(NativeStep::Call(request, NativePending::GraphStream(self)))
            }
        }
    }
}
