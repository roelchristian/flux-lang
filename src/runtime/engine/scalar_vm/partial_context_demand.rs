//! Select and resume checked Optional and Result callback stages.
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
    Wrap(Partial),
    LiftFirst {
        context: Partial,
        callback: ExprId,
        env: usize,
        mark: usize,
    },
    LiftSecond {
        context: Partial,
        callback: ExprId,
        env: usize,
        mark: usize,
    },
}

pub(super) struct PartialContextPending {
    operands: CallArgs<V>,
    mode: ResultMode,
    span: Span,
}

impl PartialContextPending {
    pub(super) fn accept(self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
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
            (ResultMode::Wrap(context), value) => context.close(value),
            (
                ResultMode::LiftFirst {
                    context,
                    callback,
                    env,
                    mark,
                },
                value,
            ) => {
                let argument = match context.open(original()?, self.span)? {
                    Ok(argument) => argument.clone(),
                    Err(stopped) => return Ok(NativeStep::Done(stopped)),
                };
                let Type::Fun(_, remaining) = eval.type_at(&eval.p.node(callback).ty, env) else {
                    return Err(invariant(
                        self.span,
                        "invalid residual partial context signature",
                    ));
                };
                let request =
                    NativeRequest::checked(&value, &remaining, argument, self.span, eval.backend)?;
                let pending = Self {
                    mode: ResultMode::LiftSecond {
                        context,
                        callback,
                        env,
                        mark,
                    },
                    ..self
                };
                return Ok(NativeStep::Call(
                    request,
                    NativePending::PartialContext(pending),
                ));
            }
            (
                ResultMode::LiftSecond {
                    context,
                    callback,
                    env,
                    mark,
                },
                value,
            ) => {
                let signature = eval.type_at(&eval.p.node(callback).ty, env);
                let output = super::super::evidence::result_type(&signature, 2);
                eval.finish_checked_frame_scope(mark, &value, output);
                context.close(value)
            }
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
        if matches!(
            site.operation,
            CoreOp::OptAp | CoreOp::ResAp | CoreOp::OptLift2 | CoreOp::ResLift2
        ) {
            let next =
                self.prepare_partial_application(eval, site.operation, nodes[0], operands, span)?;
            return self.advance_native(
                eval,
                destination,
                NativeFamily::PartialContext,
                next,
                None,
                span,
            );
        }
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
    fn prepare_partial_application(
        &self,
        eval: &Eval<'_>,
        operation: CoreOp,
        callback_node: ExprId,
        operands: CallArgs<V>,
        span: Span,
    ) -> R<NativeStep> {
        let context = match operation {
            CoreOp::OptAp | CoreOp::OptLift2 => Partial::Option,
            _ => Partial::Result,
        };
        let env = self.active.env;
        let (callback, signature, argument, mode) = match &*operands {
            [wrapped, source] => {
                let callback = match context.open(wrapped, span)? {
                    Ok(callback) => callback,
                    Err(stopped) => return Ok(NativeStep::Done(stopped)),
                };
                let argument = match context.open(source, span)? {
                    Ok(argument) => argument,
                    Err(stopped) => return Ok(NativeStep::Done(stopped)),
                };
                let signature = eval.type_at(&eval.p.node(callback_node).ty, env);
                let (Type::Optional(signature) | Type::Result(signature, _)) = signature else {
                    return Err(invariant(span, "invalid wrapped callback signature"));
                };
                (callback, *signature, argument, ResultMode::Wrap(context))
            }
            [callback, left, _] => {
                let argument = match context.open(left, span)? {
                    Ok(argument) => argument,
                    Err(stopped) => return Ok(NativeStep::Done(stopped)),
                };
                let signature = eval.type_at(&eval.p.node(callback_node).ty, env);
                let mode = ResultMode::LiftFirst {
                    context,
                    callback: callback_node,
                    env,
                    mark: eval.frames.len(),
                };
                (callback, signature, argument, mode)
            }
            _ => return Err(invariant(span, "invalid partial application operands")),
        };
        let request =
            NativeRequest::checked(callback, &signature, argument.clone(), span, eval.backend)?;
        let pending = PartialContextPending {
            operands,
            mode,
            span,
        };
        Ok(NativeStep::Call(
            request,
            NativePending::PartialContext(pending),
        ))
    }
}
