//! One-machine checked callbacks for consuming native demand. The pending
//! token owns its cursor; this envelope owns the ordinary callable lease and
//! the exact authored terminal destination on the shared ordered return stack.
use super::super::{application::ClosedNativeUnary, call_args::CallArgs};
use super::{spectral_demand::SpectralPending, traversal_demand::TraversalPending, *};
use crate::hir_eval::{
    relational::query::demand::Pending as PendingQuery, resources, streams::OriginalCollectLayout,
};

#[derive(Clone, Copy)]
pub(super) enum NativeFamily {
    Stream,
    Query,
    Traversal,
    Spectral,
}

impl NativeFamily {
    fn entered(self) -> Event {
        match self {
            Self::Stream => Event::VmStreamCallbackEnter,
            Self::Query => Event::VmQueryCallbackEnter,
            Self::Traversal => Event::VmTraversalCallbackEnter,
            Self::Spectral => Event::VmSpectralCallbackEnter,
        }
    }
    fn returned(self) -> Event {
        match self {
            Self::Stream => Event::VmStreamCallbackReturn,
            Self::Query => Event::VmQueryCallbackReturn,
            Self::Traversal => Event::VmTraversalCallbackReturn,
            Self::Spectral => Event::VmSpectralCallbackReturn,
        }
    }
    fn publication(self) -> Event {
        match self {
            Self::Stream => Event::VmStreamPublication,
            Self::Query => Event::VmQueryPublication,
            Self::Traversal => Event::VmTraversalPublication,
            Self::Spectral => Event::VmSpectralPublication,
        }
    }
}

// Pending storage belongs to the already tracked return envelope.
#[allow(clippy::large_enum_variant)]
pub(super) enum NativePending {
    Stream(super::stream_demand::StreamPending),
    Query(PendingQuery),
    Traversal(TraversalPending),
    Spectral(SpectralPending),
}

impl NativePending {
    fn accept(self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let backend = eval.backend;
        match self {
            Self::Stream(pending) => pending.accept(eval, value),
            Self::Query(pending) => {
                super::query_demand::query_step(pending.accept(eval, value)?, backend)
            }
            Self::Traversal(pending) => pending.accept(eval, value),
            Self::Spectral(pending) => pending.accept(eval, value),
        }
    }
}

// The temporary step must not allocate for every yielded element. Only
// the reusable, tracked return envelope is boxed.
#[allow(clippy::large_enum_variant)]
pub(super) enum NativeStep {
    Done(V),
    Call(NativeRequest, NativePending),
}

enum NativeCallable {
    Closed(ClosedNativeUnary),
    StreamTicket(VerifiedStreamCallback),
    Generic {
        callback: V,
        input: Type,
        output: Type,
    },
}

/// Minted only by the owning machine while preflighting one live
/// immutable stream stage. Never lives in an executable image or a plan.
#[derive(Clone)]
pub(super) struct VerifiedStreamCallback {
    callback: ClosedNativeUnary,
    target: FunctionId,
    pub(super) ordinal: u8,
}

pub(super) struct NativeRequest {
    callable: NativeCallable,
    argument: V,
    span: Span,
}

impl NativeRequest {
    pub(super) fn verified_stream(
        ticket: &VerifiedStreamCallback,
        argument: V,
        span: Span,
    ) -> Self {
        Self {
            callable: NativeCallable::StreamTicket(ticket.clone()),
            argument,
            span,
        }
    }

    pub(super) fn checked(
        callback: &V,
        signature: &Type,
        argument: V,
        span: Span,
        backend: ExecutionBackend,
    ) -> R<Self> {
        let Type::Fun(input, output) = signature else {
            return Err(invariant(
                span,
                "native demand callback has no unary signature",
            ));
        };
        // Do not change Preview's packet or read the request TLS here: a
        // nested host run may have selected a different current backend.
        let closed = match backend {
            ExecutionBackend::Vm => ClosedNativeUnary::capture(callback, signature),
            _ => None,
        };
        let callable = closed.map_or_else(
            || NativeCallable::Generic {
                callback: callback.clone(),
                input: input.as_ref().clone(),
                output: output.as_ref().clone(),
            },
            NativeCallable::Closed,
        );
        Ok(Self {
            callable,
            argument,
            span,
        })
    }
}

// Preserve the existing tracked-byte admission exactly for all native
// families. The ticket-bearing return fits in the pre-ticket charge.
#[allow(dead_code, clippy::large_enum_variant)]
enum OriginalNativePending {
    Stream(OriginalCollectLayout),
    Query(PendingQuery),
    Traversal(TraversalPending),
    Spectral(SpectralPending),
}

pub(super) struct NativeReturn<Pending = NativePending> {
    destination: ReturnSite,
    family: NativeFamily,
    site_span: Span,
    awaiting: Option<(Activation, Pending, CallbackLease)>,
    _storage: resources::MemoryReservation,
}

const NATIVE_RETURN_CHARGE: usize = std::mem::size_of::<NativeReturn<OriginalNativePending>>();
const _: () = assert!(std::mem::size_of::<NativeReturn>() <= NATIVE_RETURN_CHARGE);

#[cfg(feature = "backend-audit")]
impl NativeReturn {
    pub(super) fn trace_family(&self) -> &'static str {
        match self.family {
            NativeFamily::Stream => "stream_demand",
            NativeFamily::Query => "query_demand",
            NativeFamily::Traversal => "sequence_traversal",
            NativeFamily::Spectral => "spectral_operator",
        }
    }
}

struct CallbackLease {
    register_base: usize,
    scope_base: usize,
    mark: usize,
    frame_free: bool,
}

impl Machine<'_> {
    pub(super) fn native_callback(&self, value: &V, signature: &Type, at: Span) -> R<FunctionId> {
        self.checked_native_callback(value, |actual| actual == signature, at)
    }

    fn checked_native_callback(
        &self,
        value: &V,
        compatible: impl Fn(&Type) -> bool,
        at: Span,
    ) -> R<FunctionId> {
        let V::Fun(fun) = value else {
            return Err(invariant(at, "native demand callback is not callable"));
        };
        let Function::User { descriptor, .. } = &fun.code else {
            return Err(invariant(at, "native demand callback has a foreign kind"));
        };
        if fun.bound.is_some()
            || descriptor.formals.len() != 1
            || descriptor.shape_contract.is_some()
            || !compatible(&descriptor.declared)
            || fun
                .instance
                .as_ref()
                .is_some_and(|actual| !compatible(actual))
        {
            return Err(invariant(at, "native demand callback signature changed"));
        }
        self.native_callback_owner(descriptor.body, at)
    }

    /// The caller has just validated this exact callback and signature
    /// against the same image to obtain `target`. No source admission change.
    pub(super) fn stream_callback_ticket(
        &self,
        callback: &V,
        signature: &Type,
        target: FunctionId,
        ordinal: usize,
    ) -> Option<VerifiedStreamCallback> {
        let ordinal = u8::try_from(ordinal).ok()?;
        ClosedNativeUnary::capture(callback, signature).map(|callback| VerifiedStreamCallback {
            callback,
            target,
            ordinal,
        })
    }

    fn native_callback_owner(&self, body: ExprId, at: Span) -> R<FunctionId> {
        self.image
            .body(body)
            .filter(|id| {
                self.image.code.functions[id.0 as usize]
                    .variables
                    .is_empty()
                    && !self.image.contextual_captures.contains_key(id)
            })
            .ok_or_else(|| invariant(at, "native demand callback has no verified executable body"))
    }

    pub(super) fn advance_native(
        &mut self,
        eval: &mut Eval<'_>,
        destination: ReturnSite,
        family: NativeFamily,
        step: NativeStep,
        reuse: Option<Box<NativeReturn>>,
        site_span: Span,
    ) -> R<()> {
        match step {
            NativeStep::Done(value) => {
                self.put(destination.dest, value, site_span)?;
                eval.record(family.publication());
                Ok(())
            }
            NativeStep::Call(request, token) => {
                let NativeRequest {
                    callable,
                    argument,
                    span,
                } = request;
                let mark = eval.frames.len();
                let (target, body, env, frame_free, verify_body) = match callable {
                    NativeCallable::StreamTicket(ticket) => {
                        let body = ticket.callback.body();
                        let (env, frame_free) =
                            eval.prepare_closed_native_unary(&ticket.callback, argument, span)?;
                        (ticket.target, body, env, frame_free, false)
                    }
                    NativeCallable::Closed(callback) => {
                        // The demand packet already bound the borrowed signature
                        // to this *same* immutable live closure. Scope, authority
                        // to execute the body, and every callback guard remain
                        // separately verified here; the packet has no image ID.
                        let body = callback.body();
                        let target = self.native_callback_owner(body, span)?;
                        let (env, frame_free) =
                            eval.prepare_closed_native_unary(&callback, argument, span)?;
                        (target, body, env, frame_free, true)
                    }
                    NativeCallable::Generic {
                        callback,
                        input,
                        output,
                    } => {
                        let target = self.checked_native_callback(&callback, |actual| {
                            matches!(actual, Type::Fun(from, to) if from.as_ref() == &input && to.as_ref() == &output)
                        }, span)?;
                        let frame_free = Eval::application_frame_free(&callback, 1, Some(&output));
                        let pending = eval.prepare_apply(
                            callback,
                            CallArgs::unary(argument),
                            Some(CallArgs::unary(input)),
                            Some(output),
                            span,
                            None,
                        )?;
                        let (Evaluation::Next(body, env) | Evaluation::Guarded(body, env)) =
                            pending
                        else {
                            return Err(invariant(span, "native demand callback left its phase"));
                        };
                        (target, body, env, frame_free, true)
                    }
                };
                if verify_body && self.image.body(body) != Some(target) {
                    return Err(invariant(
                        span,
                        "native demand callback resolved to a different body",
                    ));
                }
                // Capture frame-free evidence before the callback can tail-transfer
                // and retire its original lexical evidence scope.
                let frame_free = frame_free || eval.frame_free_at(&eval.p.node(body).ty, env);
                let mut packet = match reuse {
                    Some(packet) => packet,
                    None => Box::new(NativeReturn {
                        destination,
                        family,
                        site_span,
                        awaiting: None,
                        _storage: resources::reserve(NATIVE_RETURN_CHARGE)
                            .map_err(|why| error(span, why))?,
                    }),
                };
                let register_base = self.regs.len();
                let scope_base = self.scopes.len();
                let next = self.image.start(target, env, register_base, scope_base);
                packet.awaiting = Some((
                    std::mem::replace(&mut self.active, next),
                    token,
                    CallbackLease {
                        mark,
                        frame_free,
                        register_base,
                        scope_base,
                    },
                ));
                self.entering_mark = Some(eval.frames.len());
                self.returns.push_demand(packet, span)?;
                if !verify_body {
                    eval.record(Event::VmStreamCallbackTicketEnter);
                }
                eval.record(family.entered());
                Ok(())
            }
        }
    }

    #[inline(never)]
    pub(super) fn return_demand(
        &mut self,
        eval: &mut Eval<'_>,
        mut packet: Box<NativeReturn>,
        value: V,
        span: Span,
    ) -> R<()> {
        let destination = packet.destination;
        let (caller, token, lease) = packet
            .awaiting
            .take()
            .filter(|(caller, _, lease)| {
                caller.function == destination.caller
                    && caller.pc == destination.resume
                    && lease.register_base == self.active.base
                    && lease.scope_base == self.active.scopes_base
            })
            .ok_or_else(|| invariant(span, "native demand callback returns to a foreign owner"))?;
        if self.active_is_action() {
            return Err(invariant(
                span,
                "action attempted to resume a native demand callback",
            ));
        }
        eval.finish_frame_scope(lease.mark, &value, |_| lease.frame_free);
        self.regs.truncate(self.active.base);
        self.active = caller;
        let family = packet.family;
        eval.record(family.returned());
        let step = token.accept(eval, value)?;
        let site_span = packet.site_span;
        self.advance_native(eval, destination, family, step, Some(packet), site_span)
    }
}

#[cfg(test)]
mod cross_tests;
