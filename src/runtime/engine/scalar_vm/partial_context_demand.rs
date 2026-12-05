//! A partial context selects at most one callback after its operands return.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{hir::executable::PartialContextSite, hir_eval::combinators::Partial};

enum ResultMode {
    Filter,
    Optional,
    Result,
    Pass,
    Success,
    Failure,
}

pub(super) struct PartialContextPending {
    operands: CallArgs<V>,
    mode: ResultMode,
    span: Span,
}

impl PartialContextPending {
    pub(super) fn accept(self, value: V) -> R<NativeStep> {
        let original = || {
            self.operands
                .last()
                .ok_or_else(|| invariant(self.span, "missing partial context source"))
        };
        let value = match (self.mode, value) {
            (ResultMode::Filter, V::Bool(true)) => original()?.clone(),
            (ResultMode::Filter, V::Bool(false)) => V::Optional(None),
            (ResultMode::Optional, value @ V::Optional(_))
            | (ResultMode::Result, value @ V::Outcome(_))
            | (ResultMode::Pass, value) => value,
            (ResultMode::Success, value) => Partial::Result.close(value),
            (ResultMode::Failure, value) => {
                let V::Outcome(Err(failure)) = original()? else {
                    return Err(invariant(self.span, "missing partial context failure"));
                };
                let mut failure = Rc::clone(failure);
                Rc::make_mut(&mut failure).payload = Rc::new(value);
                V::Outcome(Err(failure))
            }
            _ => {
                return Err(invariant(
                    self.span,
                    "invalid checked partial context callback result",
                ))
            }
        };
        Ok(NativeStep::Done(value))
    }
}

impl Machine<'_> {
    pub(super) fn partial_context_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: PartialContextSite,
        operands: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified partial context call");
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::PartialContext(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        let ExprKind::Call(_, nodes) = &eval.p.node(site.origin).kind else {
            return Err(invalid());
        };
        let source = operands.last().ok_or_else(invalid)?;
        eval.tick(span)?;
        let (selected, argument, mode) = match site.operation {
            CoreOp::ResBind => match Partial::Result.open(source, span)? {
                Ok(value) => (0, value.clone(), ResultMode::Result),
                Err(stopped) => {
                    return self.advance_native(
                        eval,
                        destination,
                        NativeFamily::PartialContext,
                        NativeStep::Done(stopped),
                        None,
                        span,
                    );
                }
            },
            CoreOp::ResBimap => match source {
                V::Outcome(Ok(value)) => (0, value.as_ref().clone(), ResultMode::Success),
                V::Outcome(Err(failure)) => {
                    (1, failure.payload.as_ref().clone(), ResultMode::Failure)
                }
                _ => return Err(invalid()),
            },
            op => match (op, Partial::Option.open(source, span)?) {
                (CoreOp::OptOrElse, Err(_)) => (0, V::Unit, ResultMode::Optional),
                (CoreOp::OptFold, Err(_)) => (0, V::Unit, ResultMode::Pass),
                (CoreOp::OptFold, Ok(value)) => (1, value.clone(), ResultMode::Pass),
                (CoreOp::OptFilter, Ok(value)) => (0, value.clone(), ResultMode::Filter),
                (CoreOp::OptBind, Ok(value)) => (0, value.clone(), ResultMode::Optional),
                (CoreOp::OptOrElse, Ok(_)) | (CoreOp::OptFilter | CoreOp::OptBind, Err(_)) => {
                    return self.advance_native(
                        eval,
                        destination,
                        NativeFamily::PartialContext,
                        NativeStep::Done(source.clone()),
                        None,
                        span,
                    );
                }
                _ => return Err(invalid()),
            },
        };
        let signature = eval.type_at(&eval.p.node(nodes[selected]).ty, self.active.env);
        let request = NativeRequest::checked(
            &operands[selected],
            &signature,
            argument,
            span,
            eval.backend,
        )?;
        let pending = PartialContextPending {
            operands,
            mode,
            span,
        };
        self.advance_native(
            eval,
            destination,
            NativeFamily::PartialContext,
            NativeStep::Call(request, NativePending::PartialContext(pending)),
            None,
            span,
        )
    }
}
