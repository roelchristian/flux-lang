//! Adapt a source-owned whole-table query to the shared native demand
//! protocol. A suspended barrier cannot re-enter the HIR evaluator.
use super::super::call_args::CallArgs;
use super::native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep};
use super::*;
use crate::{
    hir::{
        executable::{query_window_signature, QuerySite},
        CoreOp,
    },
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
        match site.operation {
            CoreOp::QueryReshape | CoreOp::QueryWindow => {
                let ([f, V::Query(_)], [callback, _]) = (&*args, call.operands()) else {
                    return Err(invariant(
                        span,
                        "verified query barrier needs a callback and plan",
                    ));
                };
                let checked = self.native_callback(f, &eval.p.node(*callback).ty, span)?;
                if Some(checked) != site.callback {
                    return Err(invariant(
                        span,
                        "verified query barrier has a foreign callback",
                    ));
                }
                let value =
                    eval.invoke_kernel_call(site.origin, &call, self.active.env, args.into_vec())?;
                return self.put(dest, value, span);
            }
            CoreOp::QueryLimit | CoreOp::QueryDistinct if self.image.code.query_window_lane() => {
                // These exact positional Limit or named Distinct constructors
                // retain their input plan without demanding it.
                let value =
                    eval.invoke_kernel_call(site.origin, &call, self.active.env, args.into_vec())?;
                return self.put(dest, value, span);
            }
            CoreOp::QueryMaterialize => {}
            _ => return Err(invariant(span, "invalid verified query operation")),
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
        let window = self.image.code.query_window_lane()
            && matches!(call.result(), Type::Table(row) if matches!(row.as_ref(), Type::Tuple(_)));
        let mut expected = site.callback;
        let ticket = if site.distinct_terminal {
            let Type::Table(row) = call.result() else {
                return Err(invariant(
                    span,
                    "verified Distinct terminal lost its row type",
                ));
            };
            Ticket::prepare_distinct(&plan, row)
        } else {
            Ticket::prepare(
            &plan,
            Some(&mut |f, ty, span| {
                let reshape =
                    matches!(ty, Type::Fun(_, output) if matches!(output.as_ref(), Type::Table(_)));
                let positional = window && query_window_signature(ty);
                if site.callback.is_some() {
                    // A returned plan has exactly one required callback. Its
                    // kind and owner are checked again at every demand.
                    return (if window { positional } else { reshape })
                        && self
                            .native_callback(f, ty, span)
                            .is_ok_and(|actual| expected.take() == Some(actual));
                }
                (reshape || positional) && self.native_callback(f, ty, span).is_ok()
            }),
        )
            .filter(|_| expected.is_none())
        }
        .ok_or_else(|| invariant(span, "verified query materialization lost its closed plan"))?;
        // Same terminal admission before stack reservation and first source.
        eval.tick(span)?;
        eval.record(Event::VmOwnedQueryMaterialize);
        let cursor = if eval.backend == ExecutionBackend::Vm {
            ticket.open_compact_owned(span)?
        } else {
            ticket.open(span)?
        };
        let step = query_step(cursor.step(eval)?, eval.backend)?;
        self.advance_native(eval, destination, NativeFamily::Query, step, None, span)
    }
}

pub(super) fn query_step(step: Step, backend: ExecutionBackend) -> R<NativeStep> {
    Ok(match step {
        Step::Done(value) => NativeStep::Done(value),
        Step::Call(demand, pending) => {
            let request = NativeRequest::checked(
                demand.callback(),
                demand.signature(),
                demand.argument.clone(),
                demand.span(),
                backend,
            )?;
            NativeStep::Call(request, NativePending::Query(pending))
        }
    })
}

#[cfg(test)]
mod tests;
