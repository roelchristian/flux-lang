//! Select and resume checked Optional and Result callback stages.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{CallbackSignature, NativeFamily, NativePending, NativeRequest, NativeStep},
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
    LiftFirst { context: Partial, mark: usize },
    LiftSecond { context: Partial, mark: usize },
}

pub(super) struct PartialContextPending {
    operands: CallArgs<V>,
    mode: ResultMode,
    signature: CallbackSignature,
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
            (ResultMode::LiftFirst { context, mark }, value) => {
                let argument = match context.open(original()?, self.span)? {
                    Ok(argument) => argument.clone(),
                    Err(stopped) => return Ok(NativeStep::Done(stopped)),
                };
                let request = {
                    let signature = self.signature.resolve(eval);
                    let Type::Fun(_, remaining) = signature.as_ref() else {
                        return Err(invariant(
                            self.span,
                            "invalid residual partial context signature",
                        ));
                    };
                    NativeRequest::checked(&value, remaining, argument, self.span, eval.backend)?
                };
                let pending = Self {
                    mode: ResultMode::LiftSecond { context, mark },
                    ..self
                };
                return Ok(NativeStep::Call(
                    request,
                    NativePending::PartialContext(pending),
                ));
            }
            (ResultMode::LiftSecond { context, mark }, value) => {
                let output =
                    super::super::evidence::result_type(&self.signature.resolve(eval), 2).clone();
                eval.finish_checked_frame_scope(mark, &value, &output);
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
        let next = prepare_partial_context(
            eval,
            site.operation,
            operands,
            |selected| {
                let origin = *nodes.get(selected).ok_or_else(invalid)?;
                Ok(CallbackSignature::Lexical {
                    origin,
                    env: self.active.env,
                })
            },
            span,
        )?;
        self.advance_native(
            eval,
            destination,
            NativeFamily::PartialContext,
            next,
            None,
            span,
        )
    }
}

pub(super) fn prepare_partial_context(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    operands: CallArgs<V>,
    signature: impl FnOnce(usize) -> R<CallbackSignature>,
    span: Span,
) -> R<NativeStep> {
    let invalid = || invariant(span, "invalid verified partial context call");
    let source = operands.last().ok_or_else(invalid)?;
    eval.tick(span)?;
    if matches!(
        operation,
        CoreOp::OptAp | CoreOp::ResAp | CoreOp::OptLift2 | CoreOp::ResLift2
    ) {
        return prepare_partial_application(eval, operation, operands, signature, span);
    }
    let (selected, argument, mode) = match operation {
        CoreOp::ResBind => match Partial::Result.open(source, span)? {
            Ok(value) => (0, value.clone(), ResultMode::Result),
            Err(stopped) => return Ok(NativeStep::Done(stopped)),
        },
        CoreOp::ResBimap => match source {
            V::Outcome(Ok(value)) => (0, value.as_ref().clone(), ResultMode::Success),
            V::Outcome(Err(failure)) => (1, failure.payload.as_ref().clone(), ResultMode::Failure),
            _ => return Err(invalid()),
        },
        op => match (op, Partial::Option.open(source, span)?) {
            (CoreOp::OptOrElse, Err(_)) => (0, V::Unit, ResultMode::Optional),
            (CoreOp::OptFold, Err(_)) => (0, V::Unit, ResultMode::Pass),
            (CoreOp::OptFold, Ok(value)) => (1, value.clone(), ResultMode::Pass),
            (CoreOp::OptFilter, Ok(value)) => (0, value.clone(), ResultMode::Filter),
            (CoreOp::OptBind, Ok(value)) => (0, value.clone(), ResultMode::Optional),
            (CoreOp::OptOrElse, Ok(_)) | (CoreOp::OptFilter | CoreOp::OptBind, Err(_)) => {
                return Ok(NativeStep::Done(source.clone()));
            }
            _ => return Err(invalid()),
        },
    };
    let signature = signature(selected)?;
    let request = NativeRequest::checked(
        &operands[selected],
        &signature.resolve(eval),
        argument,
        span,
        eval.backend,
    )?;
    let pending = PartialContextPending {
        operands,
        mode,
        signature,
        span,
    };
    Ok(NativeStep::Call(
        request,
        NativePending::PartialContext(pending),
    ))
}

fn prepare_partial_application(
    eval: &Eval<'_>,
    operation: CoreOp,
    operands: CallArgs<V>,
    signature: impl FnOnce(usize) -> R<CallbackSignature>,
    span: Span,
) -> R<NativeStep> {
    let context = match operation {
        CoreOp::OptAp | CoreOp::OptLift2 => Partial::Option,
        _ => Partial::Result,
    };
    let (callback, argument, mode) = match &*operands {
        [wrapped, source] => {
            let callback = match context.open(wrapped, span)? {
                Ok(callback) => callback,
                Err(stopped) => return Ok(NativeStep::Done(stopped)),
            };
            let argument = match context.open(source, span)? {
                Ok(argument) => argument,
                Err(stopped) => return Ok(NativeStep::Done(stopped)),
            };
            (callback, argument, ResultMode::Wrap(context))
        }
        [callback, left, _] => {
            let argument = match context.open(left, span)? {
                Ok(argument) => argument,
                Err(stopped) => return Ok(NativeStep::Done(stopped)),
            };
            let mode = ResultMode::LiftFirst {
                context,
                mark: eval.frames.len(),
            };
            (callback, argument, mode)
        }
        _ => return Err(invariant(span, "invalid partial application operands")),
    };
    let signature = signature(0)?;
    let request = {
        let resolved = signature.resolve(eval);
        let callback_type = if matches!(mode, ResultMode::Wrap(_)) {
            let (Type::Optional(inner) | Type::Result(inner, _)) = resolved.as_ref() else {
                return Err(invariant(span, "invalid wrapped callback signature"));
            };
            inner.as_ref()
        } else {
            resolved.as_ref()
        };
        NativeRequest::checked(
            callback,
            callback_type,
            argument.clone(),
            span,
            eval.backend,
        )?
    };
    let pending = PartialContextPending {
        operands,
        mode,
        signature,
        span,
    };
    Ok(NativeStep::Call(
        request,
        NativePending::PartialContext(pending),
    ))
}
