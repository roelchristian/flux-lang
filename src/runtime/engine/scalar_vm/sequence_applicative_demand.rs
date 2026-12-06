//! Sequence application visits functions first. Lift2 completes its entire
//! left mapping before reserving the product or requesting a right-stage call.
use super::super::{call_args::CallArgs, evidence::result_type};
use super::{
    native_demand::{CallbackSignature, NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{hir::executable::SequenceApplicativeSite, hir_eval::combinators::OutputBuffer};

enum Stage {
    Prefix { next: usize },
    Product { next: usize, result: OutputBuffer },
}

pub(super) struct SequenceApplicativePending {
    operands: CallArgs<V>,
    prefix: Option<OutputBuffer>,
    stage: Stage,
    signature: CallbackSignature,
    span: Span,
}

fn sequence(value: &V, span: Span) -> R<&[V]> {
    match value {
        V::Sequence(items) => Ok(items),
        _ => Err(invariant(
            span,
            "checked sequence applicative operand is not a sequence",
        )),
    }
}

impl SequenceApplicativePending {
    fn functions(&self) -> R<&[V]> {
        match &self.prefix {
            Some(prefix) => Ok(prefix.items()),
            None => sequence(&self.operands[0], self.span),
        }
    }

    fn inputs(&self) -> R<&[V]> {
        sequence(
            self.operands
                .last()
                .ok_or_else(|| invariant(self.span, "missing sequence applicative input"))?,
            self.span,
        )
    }

    fn product(&self) -> R<Stage> {
        Ok(Stage::Product {
            next: 0,
            result: OutputBuffer::application(
                self.functions()?.len(),
                self.inputs()?.len(),
                self.span,
            )?,
        })
    }

    fn step(mut self, eval: &mut Eval<'_>) -> R<NativeStep> {
        if let Stage::Prefix { next } = self.stage {
            let left = sequence(&self.operands[1], self.span)?;
            if next < left.len() {
                eval.tick(self.span)?;
                let request = {
                    let signature = self.signature.resolve(eval);
                    NativeRequest::checked(
                        &self.operands[0],
                        &signature,
                        left[next].clone(),
                        self.span,
                        eval.backend,
                    )?
                };
                self.stage = Stage::Prefix { next: next + 1 };
                return Ok(NativeStep::Call(
                    request,
                    NativePending::SequenceApplicative(self),
                ));
            }
            self.stage = self.product()?;
        }
        let Stage::Product { next, .. } = self.stage else {
            unreachable!()
        };
        let inputs = self.inputs()?;
        let functions = self.functions()?;
        let width = inputs.len();
        if width == 0 || next / width >= functions.len() {
            let Stage::Product { result, .. } = self.stage else {
                unreachable!()
            };
            return Ok(NativeStep::Done(result.finish()));
        }
        eval.tick(self.span)?;
        let request = {
            let signature = self.signature.resolve(eval);
            let signature = if self.prefix.is_some() {
                result_type(&signature, 1)
            } else {
                let Type::Seq(item) = signature.as_ref() else {
                    return Err(invariant(
                        self.span,
                        "missing sequence applicative callback signature",
                    ));
                };
                item
            };
            NativeRequest::checked(
                &functions[next / width],
                signature,
                inputs[next % width].clone(),
                self.span,
                eval.backend,
            )?
        };
        if let Stage::Product { next, .. } = &mut self.stage {
            *next += 1;
        }
        Ok(NativeStep::Call(
            request,
            NativePending::SequenceApplicative(self),
        ))
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        match &mut self.stage {
            Stage::Prefix { .. } => self
                .prefix
                .as_mut()
                .ok_or_else(|| invariant(self.span, "missing sequence applicative prefix"))?
                .push(value),
            Stage::Product { result, .. } => result.push(value),
        }
        self.step(eval)
    }
}

impl Machine<'_> {
    pub(super) fn sequence_applicative_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: SequenceApplicativeSite,
        operands: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified sequence applicative call");
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::SequenceApplicative(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        let ExprKind::Call(_, nodes) = &eval.p.node(site.origin).kind else {
            return Err(invalid());
        };
        let next = prepare_sequence_applicative(
            eval,
            operands,
            CallbackSignature::Lexical {
                origin: nodes[0],
                env: self.active.env,
            },
            span,
        )?;
        self.advance_native(
            eval,
            destination,
            NativeFamily::SequenceApplicative,
            next,
            None,
            span,
        )
    }
}

pub(super) fn prepare_sequence_applicative(
    eval: &mut Eval<'_>,
    operands: CallArgs<V>,
    signature: CallbackSignature,
    span: Span,
) -> R<NativeStep> {
    eval.tick(span)?;
    let (prefix, stage) = match &*operands {
        [functions, inputs] => (
            None,
            Stage::Product {
                next: 0,
                result: OutputBuffer::application(
                    sequence(functions, span)?.len(),
                    sequence(inputs, span)?.len(),
                    span,
                )?,
            },
        ),
        [_, left, _] => {
            let mut prefix = OutputBuffer::default();
            prefix.reserve(sequence(left, span)?.len(), true, span)?;
            (Some(prefix), Stage::Prefix { next: 0 })
        }
        _ => {
            return Err(invariant(
                span,
                "invalid verified sequence applicative call",
            ))
        }
    };
    SequenceApplicativePending {
        operands,
        prefix,
        stage,
        signature,
        span,
    }
    .step(eval)
}
