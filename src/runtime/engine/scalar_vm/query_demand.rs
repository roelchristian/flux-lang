//! Adapt a source-owned whole-table query to the shared native demand
//! protocol. A suspended barrier cannot re-enter the HIR evaluator.
use super::super::call_args::CallArgs;
use super::native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep};
use super::*;
use crate::{
    hir::{executable::QuerySite, CoreOp},
    hir_eval::relational::query::demand::{Step, Ticket},
};

impl Machine<'_> {
    #[inline(never)]
    pub(super) fn query_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: QuerySite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified query call origin"))?;
        eval.record(Event::NucleusRelationalCall);
        eval.record(Event::DirectValueBuffer);
        if site.operation == CoreOp::QueryReshape {
            let ([f, _], [callback, _]) = (&*args, call.operands()) else {
                return Err(invariant(
                    span,
                    "verified query reshape needs a callback and plan",
                ));
            };
            let checked = self.native_callback(f, &eval.p.node(*callback).ty, span)?;
            if Some(checked) != site.callback {
                return Err(invariant(
                    span,
                    "verified query reshape has a foreign callback",
                ));
            }
            let value =
                eval.invoke_kernel_call(site.origin, &call, self.active.env, args.into_vec())?;
            return self.put(dest, value, span);
        }
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Query(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified query return owner"))?;
        let CallArgs::Unary([V::Query(plan)]) = args else {
            return Err(invariant(span, "verified query terminal lost its plan"));
        };
        let ticket = Ticket::prepare(
            &plan,
            Some(&mut |f, ty, span| {
                matches!(ty, Type::Fun(_, output) if matches!(output.as_ref(), Type::Table(_)))
                    && self.native_callback(f, ty, span).is_ok()
            }),
        )
        .ok_or_else(|| invariant(span, "verified query materialization lost its closed plan"))?;
        // Same terminal admission before stack reservation and first source.
        eval.tick(span)?;
        eval.record(Event::VmOwnedQueryMaterialize);
        let step = query_step(ticket.open(span)?.step(eval)?)?;
        self.advance_native(eval, destination, NativeFamily::Query, step, None, span)
    }
}

pub(super) fn query_step(step: Step) -> R<NativeStep> {
    Ok(match step {
        Step::Done(value) => NativeStep::Done(value),
        Step::Call(demand, pending) => {
            let request = NativeRequest::checked(
                demand.callback(),
                demand.signature(),
                demand.argument.clone(),
                demand.span(),
            )?;
            NativeStep::Call(request, NativePending::Query(pending))
        }
    })
}

#[cfg(test)]
mod tests;
