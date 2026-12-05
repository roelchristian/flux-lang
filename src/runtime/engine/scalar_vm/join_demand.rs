//! Authored join keys enter the same VM callback frames as other native
//! demands. The canonical join cursor owns all key/index/output semantics.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::JoinSite,
    hir_eval::{
        joins::{JoinCursor, JoinStep, KeyRequest},
        resources,
    },
};

pub(super) fn key_request(request: KeyRequest, backend: ExecutionBackend) -> R<NativeRequest> {
    if request.projection_only {
        return Err(invariant(
            request.span,
            "legacy projection request in general join cursor",
        ));
    }
    let signature = Type::Fun(Box::new(request.input), Box::new(request.output));
    NativeRequest::checked(
        &request.callback,
        &signature,
        request.argument,
        request.span,
        backend,
    )
}

pub(super) struct JoinPending {
    cursor: Box<JoinCursor>,
    _storage: resources::MemoryReservation,
}

impl JoinPending {
    fn step(mut self, eval: &mut Eval<'_>) -> R<NativeStep> {
        match self.cursor.step(eval)? {
            JoinStep::Done(value) => Ok(NativeStep::Done(value)),
            JoinStep::Call(request) => {
                let request = key_request(request, eval.backend)?;
                Ok(NativeStep::Call(request, NativePending::Join(self)))
            }
        }
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        self.cursor.accept(eval, value)?;
        self.step(eval)
    }
}

impl Machine<'_> {
    pub(super) fn join_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: JoinSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified join origin"))?;
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Join(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified join destination"))?;
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|operand| eval.type_at(&eval.p.node(*operand).ty, self.active.env))
            .collect();
        let output = eval.type_at(call.result(), self.active.env);
        eval.tick(span)?;
        eval.record(Event::VmOwnedJoin);
        let mut cursor = JoinCursor::open_after_tick(
            site.operation,
            args.into_vec(),
            &inputs,
            (&output, call.schema()),
            eval,
            span,
            false,
        )?;
        let first = cursor.step(eval)?;
        let JoinStep::Call(request) = first else {
            let JoinStep::Done(value) = first else {
                unreachable!()
            };
            self.put(dest, value, span)?;
            eval.record(Event::VmJoinPublication);
            return Ok(());
        };
        // Account the retained move-only state independently. Adding a join
        // must not increase the fixed envelope charge of older native calls.
        let storage = resources::reserve(cursor.retained_bytes().map_err(|why| error(span, why))?)
            .map_err(|why| error(span, why))?;
        let request = key_request(request, eval.backend)?;
        let next = NativeStep::Call(
            request,
            NativePending::Join(JoinPending {
                cursor: Box::new(cursor),
                _storage: storage,
            }),
        );
        self.advance_native(eval, destination, NativeFamily::Join, next, None, span)
    }
}

#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod tests;
