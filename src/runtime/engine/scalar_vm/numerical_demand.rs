//! Resume a numerical method on the ordinary VM callback return stack.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{
    hir::executable::NumericalSite,
    hir_eval::math::numerical::{RootProbe, SolverStep},
};

struct SolverCallbacks {
    first: V,
    derivative: Option<V>,
    span: Span,
}

pub(super) struct SolverPending {
    callbacks: SolverCallbacks,
    probe: RootProbe,
}

impl SolverPending {
    pub(super) fn accept(self, eval: &Eval<'_>, value: V) -> R<NativeStep> {
        let next = SolverStep::resume(self.probe, value, eval, self.callbacks.span)?;
        solver_step(next, Some(self.callbacks), eval)
    }
}

fn solver_step(
    next: SolverStep,
    callbacks: Option<SolverCallbacks>,
    eval: &Eval<'_>,
) -> R<NativeStep> {
    match next {
        SolverStep::Done(value) => Ok(NativeStep::Done(value)),
        SolverStep::Probe {
            derivative,
            x,
            next,
        } => {
            let callbacks = callbacks.ok_or_else(|| {
                invariant(Span::default(), "numerical probe lacks a verified callback")
            })?;
            let target = if derivative {
                callbacks.derivative.as_ref().ok_or_else(|| {
                    invariant(callbacks.span, "Newton probe lacks a verified derivative")
                })?
            } else {
                &callbacks.first
            };
            let signature = Type::Fun(Box::new(Type::Prim(Prim::R)), Box::new(Type::Prim(Prim::R)));
            let request = NativeRequest::checked(
                target,
                &signature,
                V::Real(x),
                callbacks.span,
                eval.backend,
            )?;
            Ok(NativeStep::Call(
                request,
                NativePending::Numerical(SolverPending {
                    callbacks,
                    probe: next,
                }),
            ))
        }
    }
}

impl Machine<'_> {
    pub(super) fn numerical_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: NumericalSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::Numerical(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified numerical return owner"))?;
        eval.tick(span)?;
        let next = SolverStep::open(site.operation, &args, eval, span)?;
        let callbacks = match (site.operation, args.as_ref()) {
            (CoreOp::NumInterp, _) => None,
            (CoreOp::NumNewton, [first, derivative, _, _]) => Some(SolverCallbacks {
                first: first.clone(),
                derivative: Some(derivative.clone()),
                span,
            }),
            (_, [first, ..]) => Some(SolverCallbacks {
                first: first.clone(),
                derivative: None,
                span,
            }),
            _ => return Err(invariant(span, "missing verified numerical operands")),
        };
        let step = solver_step(next, callbacks, eval)?;
        self.advance_native(eval, destination, NativeFamily::Numerical, step, None, span)
    }
}
