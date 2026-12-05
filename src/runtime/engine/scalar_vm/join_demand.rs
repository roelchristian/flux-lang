//! Authored join keys enter the same VM callback frames as other native
//! demands. Each shared join cursor owns its key ordering and result assembly.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::{executable::JoinSite, TableSchema},
    hir_eval::{
        joins::{output_schema, AsofCursor, JoinCursor, JoinStep, KeyRequest},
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
    cursor: PendingCursor,
    _storage: resources::MemoryReservation,
}

enum PendingCursor {
    Equality(Box<JoinCursor>),
    Asof(Box<AsofCursor>),
}

fn join_step(
    step: JoinStep,
    backend: ExecutionBackend,
    pending: impl FnOnce() -> R<JoinPending>,
) -> R<NativeStep> {
    match step {
        JoinStep::Done(value) => Ok(NativeStep::Done(value)),
        JoinStep::Call(request) => {
            let pending = pending()?;
            Ok(NativeStep::Call(
                key_request(request, backend)?,
                NativePending::Join(pending),
            ))
        }
    }
}

impl JoinPending {
    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let step = match &mut self.cursor {
            PendingCursor::Equality(cursor) => {
                cursor.accept(eval, value)?;
                cursor.step(eval)?
            }
            PendingCursor::Asof(cursor) => {
                cursor.accept(eval, value)?;
                cursor.step(eval)?
            }
        };
        join_step(step, eval.backend, || Ok(self))
    }
}

fn reserve_cursor(
    bytes: crate::hir_eval::NumericResult<usize>,
    argument_storage: Option<resources::MemoryReservation>,
    span: Span,
) -> R<resources::MemoryReservation> {
    let fail = |why| error(span, why);
    let bytes = bytes.map_err(fail)?;
    if let Some(mut storage) = argument_storage {
        storage.grow(bytes).map_err(fail)?;
        Ok(storage)
    } else {
        resources::reserve(bytes).map_err(fail)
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
        let next = prepare_join(
            eval,
            site.operation,
            args.into_vec(),
            &inputs,
            (&output, call.schema()),
            None,
            span,
        )?;
        self.advance_native(eval, destination, NativeFamily::Join, next, None, span)
    }
}

pub(super) fn prepare_join(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    args: Vec<V>,
    inputs: &[Type],
    (output, schema): (&Type, Option<&Rc<TableSchema>>),
    argument_storage: Option<resources::MemoryReservation>,
    span: Span,
) -> R<NativeStep> {
    eval.tick(span)?;
    eval.record(Event::VmOwnedJoin);
    // Column selectors can complete a join inside this call. Charge retained
    // cursor state only when a key callback suspends it.
    if operation == CoreOp::AsofJoin {
        let schema = output_schema(eval, output, schema, span)?;
        let mut cursor = AsofCursor::open_after_tick(args, inputs, schema, eval, span)?;
        join_step(cursor.step(eval)?, eval.backend, || {
            let storage = reserve_cursor(cursor.retained_bytes(), argument_storage, span)?;
            Ok(JoinPending {
                cursor: PendingCursor::Asof(Box::new(cursor)),
                _storage: storage,
            })
        })
    } else {
        let mut cursor = JoinCursor::open_after_tick(
            operation,
            args,
            inputs,
            (output, schema),
            eval,
            span,
            false,
        )?;
        join_step(cursor.step(eval)?, eval.backend, || {
            let storage = reserve_cursor(cursor.retained_bytes(), argument_storage, span)?;
            Ok(JoinPending {
                cursor: PendingCursor::Equality(Box::new(cursor)),
                _storage: storage,
            })
        })
    }
}

#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod tests;
