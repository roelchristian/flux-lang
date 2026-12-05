//! Run eager grouping selectors and samples through the checked VM return stack.
use super::{
    native_demand::{
        retain_native_storage, NativeFamily, NativePending, NativeRequest, NativeStep,
    },
    *,
};
use crate::hir::executable::GroupSummarySite;
use crate::hir_eval::{
    engine::{call_args::CallArgs, type_heap_bytes},
    relational::grouping::{SummaryCursor, SummaryStep},
    resources,
};

pub(super) struct SummaryPending {
    cursor: Box<SummaryCursor>,
    span: Span,
    _memory: resources::MemoryReservation,
}

impl SummaryPending {
    fn start(
        mut cursor: SummaryCursor,
        eval: &mut Eval<'_>,
        argument_storage: Option<resources::MemoryReservation>,
        span: Span,
    ) -> R<NativeStep> {
        let request = match cursor.step(eval)? {
            SummaryStep::Done(value) => return Ok(NativeStep::Done(value)),
            SummaryStep::Call(callback, signature, row) => {
                NativeRequest::checked(callback, signature, row, span, eval.backend)?
            }
        };
        let bytes = cursor
            .owned_types()
            .try_fold(size_of::<SummaryCursor>(), |total, ty| {
                let bytes = type_heap_bytes(ty).map_err(|why| error(span, why))?;
                total
                    .checked_add(bytes)
                    .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))
            })?;
        let memory = retain_native_storage(bytes, argument_storage, span)?;
        Ok(NativeStep::Call(
            request,
            NativePending::GroupSummary(Self {
                cursor: Box::new(cursor),
                span,
                _memory: memory,
            }),
        ))
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        self.cursor.accept(value)?;
        Ok(match self.cursor.step(eval)? {
            SummaryStep::Done(value) => NativeStep::Done(value),
            SummaryStep::Call(callback, signature, row) => {
                let request =
                    NativeRequest::checked(callback, signature, row, self.span, eval.backend)?;
                NativeStep::Call(request, NativePending::GroupSummary(self))
            }
        })
    }
}

impl Machine<'_> {
    pub(super) fn group_summary_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: GroupSummarySite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified grouped reducer origin"))?;
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::GroupSummary(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified grouped reducer destination"))?;

        let output = eval.type_at(call.result(), self.active.env);
        let types = CallArgs::from_exact(
            call.operands()
                .iter()
                .map(|&operand| eval.type_at(&eval.p.node(operand).ty, self.active.env)),
        );
        let step = prepare_group_summary(eval, site.operation, &args, &types, &output, None, span)?;
        self.advance_native(
            eval,
            destination,
            NativeFamily::GroupSummary,
            step,
            None,
            span,
        )
    }
}

pub(super) fn prepare_group_summary(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    args: &[V],
    types: &[Type],
    output: &Type,
    argument_storage: Option<resources::MemoryReservation>,
    span: Span,
) -> R<NativeStep> {
    eval.tick(span)?;
    eval.record(Event::VmOwnedGroupSummary);
    let schema = eval
        .p
        .instance_schema(output)
        .ok_or_else(|| invariant(span, "grouped reducer lost its checked output layout"))?;
    let cursor = SummaryCursor::new(operation, args, types, schema, span)?;
    SummaryPending::start(cursor, eval, argument_storage, span)
}
