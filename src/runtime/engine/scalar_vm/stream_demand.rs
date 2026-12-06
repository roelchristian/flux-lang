//! Source-owned linear stream terminal and its shared stage adapter.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{
        NativeFamily, NativePending, NativeRequest, NativeStep, VerifiedStreamCallback,
    },
    *,
};
use crate::{
    hir::{executable::StreamSite, CoreOp},
    hir_eval::{
        resources,
        streams::{
            CollectArguments, CollectCursor, CollectStep, FoldSignature, GraphDemand,
            PendingCollect, Plan, UnsupportedStreamSource,
        },
    },
};
use std::borrow::Cow;

pub(super) mod graph;

fn scan_request(
    callback: &V,
    signature: &Type,
    [accumulator, item]: [V; 2],
    span: Span,
    backend: ExecutionBackend,
) -> R<(NativeRequest, Option<V>)> {
    let Type::Fun(first, residual) = signature else {
        return Err(invariant(span, "stream scan lacks its first argument"));
    };
    let Type::Fun(second, output) = residual.as_ref() else {
        return Err(invariant(span, "stream scan lacks its second argument"));
    };
    if backend == ExecutionBackend::Vm
        && super::super::application::scalar_dyadic_prefix(callback, first, second, output)
    {
        let request = NativeRequest::checked_scalar_dyadic(
            callback,
            signature,
            || [accumulator, item],
            span,
            backend,
        )?
        .ok_or_else(|| invariant(span, "stream scan lost its checked scalar prefix"))?;
        Ok((request, None))
    } else {
        let request = NativeRequest::checked(callback, signature, accumulator, span, backend)?;
        Ok((request, Some(item)))
    }
}

/// Keep the exact common two-stage cohort inline in the existing return
/// envelope. Extra eligible stages retain the original checked request.
type Tickets = [Option<VerifiedStreamCallback>; 2];

pub(super) struct StreamPending {
    pending: PendingCollect,
    tickets: Tickets,
}

pub(super) struct LinearStreamPending {
    pending: PendingCollect,
    // A scan keeps intermediate callback environments alive through both
    // curried applications, then applies the canonical whole-result scope.
    scan_mark: Option<usize>,
}

impl StreamPending {
    pub(super) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let next = self.pending.accept(eval, value)?;
        stream_step(next, self.tickets, eval)
    }
}

impl LinearStreamPending {
    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        if let Some(argument) = self.pending.take_scan_item() {
            let (_, signature, span) = self.pending.callback()?;
            let Type::Fun(_, residual) = signature else {
                return Err(invariant(span, "stream scan lost its residual signature"));
            };
            let request = NativeRequest::checked(&value, residual, argument, span, eval.backend)?;
            return Ok(NativeStep::Call(request, NativePending::LinearStream(self)));
        }
        if let Some(mark) = self.scan_mark {
            let (_, signature, span) = self.pending.callback()?;
            let Type::Fun(_, residual) = signature else {
                return Err(invariant(span, "stream scan lost its first signature"));
            };
            let Type::Fun(_, output) = residual.as_ref() else {
                return Err(invariant(span, "stream scan lost its output signature"));
            };
            eval.finish_checked_frame_scope(mark, &value, output);
        }
        let next = self.pending.accept(eval, value)?;
        linear_stream_step(next, eval)
    }
}

fn linear_stream_step(step: CollectStep, eval: &mut Eval<'_>) -> R<NativeStep> {
    Ok(match step {
        CollectStep::Done(value) => NativeStep::Done(value),
        CollectStep::Call {
            arguments: CollectArguments::Dyadic([accumulator, item]),
            mut pending,
        } => {
            let (callback, signature, span) = pending.callback()?;
            let scan_mark = Some(eval.frames.len());
            let (request, item) =
                scan_request(callback, signature, [accumulator, item], span, eval.backend)?;
            if let Some(item) = item {
                pending.hold_scan_item(item)?;
            }
            NativeStep::Call(
                request,
                NativePending::LinearStream(LinearStreamPending { pending, scan_mark }),
            )
        }
        CollectStep::Call {
            arguments: CollectArguments::Unary(argument),
            pending,
        } => {
            let (callback, signature, span) = pending.callback()?;
            let request =
                NativeRequest::checked(callback, signature, argument, span, eval.backend)?;
            NativeStep::Call(
                request,
                NativePending::LinearStream(LinearStreamPending {
                    pending,
                    scan_mark: None,
                }),
            )
        }
    })
}

fn stream_step(step: CollectStep, tickets: Tickets, eval: &mut Eval<'_>) -> R<NativeStep> {
    Ok(match step {
        CollectStep::Done(value) => NativeStep::Done(value),
        CollectStep::Call {
            arguments: CollectArguments::Dyadic(_),
            pending,
        } => {
            return Err(invariant(
                pending.callback()?.2,
                "static stream proof reached a scan callback",
            ));
        }
        CollectStep::Call {
            arguments: CollectArguments::Unary(argument),
            pending,
        } => {
            let ticket = if tickets[0].is_some() {
                let (ordinal, span) = pending.verified_stage()?;
                tickets
                    .iter()
                    .flatten()
                    .find(|ticket| usize::from(ticket.ordinal) == ordinal)
                    .map(|ticket| (ticket, span))
            } else {
                None
            };
            let request = match ticket {
                Some((ticket, span)) => NativeRequest::verified_stream(ticket, argument, span),
                None => {
                    let (callback, signature, span) = pending.callback()?;
                    NativeRequest::checked(callback, signature, argument, span, eval.backend)?
                }
            };
            NativeStep::Call(
                request,
                NativePending::Stream(StreamPending { pending, tickets }),
            )
        }
    })
}

impl Machine<'_> {
    pub(super) fn start_stream_fold(
        &mut self,
        eval: &mut Eval<'_>,
        destination: ReturnSite,
        [first, second, plan]: [V; 3],
        seed_position: usize,
        signature: FoldSignature,
        span: Span,
    ) -> R<()> {
        let step =
            self.stream_fold_step(eval, [first, second, plan], seed_position, signature, span)?;
        self.advance_native(
            eval,
            destination,
            NativeFamily::StreamFold,
            step,
            None,
            span,
        )
    }

    pub(super) fn stream_fold_step(
        &self,
        eval: &mut Eval<'_>,
        [first, second, plan]: [V; 3],
        seed_position: usize,
        signature: FoldSignature,
        span: Span,
    ) -> R<NativeStep> {
        let V::Stream(plan) = plan else {
            return Err(invariant(span, "verified fold lost its stream operand"));
        };
        let (seed, callback) = if seed_position == 0 {
            (first, second)
        } else {
            (second, first)
        };
        let reader = GraphDemand::fold(
            &plan,
            callback,
            signature,
            seed,
            eval,
            span,
            |callback, signature, at, eval| {
                self.checked_native_callable(eval, callback, signature, at)
                    .map(|_| ())
            },
        )?;
        eval.record(Event::VmOwnedStreamFold);
        graph::GraphStreamPending::start(reader.step(eval)?, eval, span)
    }

    #[inline(never)]
    pub(super) fn stream_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: StreamSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified stream call origin"))?;
        eval.record(Event::DirectValueBuffer);
        eval.record(Event::NucleusStreamCall);
        let fold_seed = site.operation.stream_fold_seed();
        if site.operation != CoreOp::StreamCollect && fold_seed.is_none() {
            if let Some(owner) = site.callback {
                let (Some(f), Some(&id)) = (args.iter().next(), call.operands().first()) else {
                    return Err(invariant(span, "missing verified stream callback operand"));
                };
                if self.native_callback(f, &eval.p.node(id).ty, span)? != owner {
                    return Err(invariant(span, "stream constructor has a foreign callback"));
                }
            }
            let value =
                eval.invoke_kernel_call(site.origin, &call, self.active.env, args.into_vec())?;
            return self.put(dest, value, span);
        }

        let destination = self
            .image
            .code
            .stream_return_site(self.active.function, at, site)
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified stream terminal return owner"))?;
        // The ordinary native invocation charges the terminal before opening
        // a cursor. The whole immutable plan is checked before the first pull.
        eval.tick(span)?;
        if site.generic && !self.image.code.generic_calls() {
            return Err(invariant(
                span,
                "generic stream demand has no complete callable image",
            ));
        }
        if let Some(seed_position) = fold_seed {
            if !site.generic {
                return Err(invariant(span, "stream fold has no generic demand owner"));
            }
            let mut values = args.into_iter();
            let (Some(first), Some(second), Some(plan), None) =
                (values.next(), values.next(), values.next(), values.next())
            else {
                return Err(invariant(span, "verified fold lost its operands"));
            };
            let callback = call.operands()[1 - seed_position];
            let signature = match eval.type_for_dispatch(&eval.p.node(callback).ty, self.active.env)
            {
                Cow::Borrowed(_) => FoldSignature::Source(callback),
                Cow::Owned(ty) => {
                    let bytes =
                        super::super::type_heap_bytes(&ty).map_err(|why| error(span, why))?;
                    let memory = resources::reserve(bytes).map_err(|why| error(span, why))?;
                    FoldSignature::Applied {
                        ty,
                        _memory: memory,
                        _tuple: None,
                    }
                }
            };
            return self.start_stream_fold(
                eval,
                destination,
                [first, second, plan],
                seed_position,
                signature,
                span,
            );
        }
        let CallArgs::Unary([V::Stream(plan)]) = args else {
            return Err(invariant(span, "verified collect lost its stream operand"));
        };
        let step = self.open_verified_stream(
            eval,
            &plan,
            (site.generic, site.stored.then_some(site.callback)),
            span,
        )?;
        self.advance_native(eval, destination, NativeFamily::Stream, step, None, span)
    }

    pub(super) fn open_verified_stream(
        &self,
        eval: &mut Eval<'_>,
        plan: &Rc<Plan>,
        (generic, mut expected): (bool, Option<Option<FunctionId>>),
        span: Span,
    ) -> R<NativeStep> {
        if let Some((source, at)) = CollectCursor::unsupported_source(plan, generic) {
            if generic
                && matches!(
                    source,
                    UnsupportedStreamSource::Merge | UnsupportedStreamSource::FlatMap
                )
            {
                let reader =
                    GraphDemand::open(plan, eval, span, |callback, signature, at, eval| {
                        self.checked_native_callable(eval, callback, signature, at)
                            .map(|_| ())
                    })?;
                eval.record(Event::VmOwnedStreamCollect);
                return graph::GraphStreamPending::start(reader.step(eval)?, eval, span);
            }
            eval.record(Event::VmUnsupportedRoute);
            return Err(invariant(at, "stream source continuation is not VM-owned"));
        }
        let stored = expected.is_some();
        let mut tickets: Tickets = [None, None];
        let explicit_vm = eval.backend == ExecutionBackend::Vm;
        let reader = CollectCursor::open(plan, eval, span, generic, |callback, eval| {
            if let Some((ordinal, f, ty, at)) = callback {
                let owner = if generic {
                    self.checked_native_callable(eval, f, ty, at)?
                } else {
                    Some(self.native_callback(f, ty, at)?)
                };
                if stored && expected.take() != Some(owner) {
                    return Err(invariant(at, "stored stream reaches a foreign callback"));
                }
                if explicit_vm && !generic {
                    if let (Some(owner), Some(slot)) =
                        (owner, tickets.iter_mut().find(|slot| slot.is_none()))
                    {
                        *slot = self.stream_callback_ticket(f, ty, owner, ordinal);
                    }
                }
            } else if matches!(expected, Some(Some(_))) {
                return Err(invariant(span, "stored stream lost its verified callback"));
            }
            Ok(())
        })?;
        for _ in tickets.iter().flatten() {
            eval.record(Event::VmStreamCallbackTicketBind);
        }
        eval.record(Event::VmOwnedStreamCollect);
        if generic {
            linear_stream_step(reader.step(eval)?, eval)
        } else {
            stream_step(reader.step(eval)?, tickets, eval)
        }
    }
}
#[cfg(test)]
mod linear_tests;
#[cfg(test)]
mod tests;
