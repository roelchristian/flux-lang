//! Keep key admission between the two verified projection callbacks.
use super::super::{call_args::CallArgs, dictionary::DictionaryBuilder};
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
    *,
};
use crate::{hir::executable::DictionarySite, hir_eval::resources::SharedValues};

enum Projection {
    Key,
    Value,
}

pub(super) struct DictionaryPending {
    builder: DictionaryBuilder,
    entries: SharedValues<V>,
    callbacks: [(V, ExprId); 2],
    index: usize,
    stage: Projection,
    env: usize,
    span: Span,
}

impl DictionaryPending {
    fn step(self: Box<Self>, eval: &Eval<'_>) -> R<NativeStep> {
        let Some(item) = self.entries.get(self.index) else {
            return self.builder.finish().map(NativeStep::Done);
        };
        let (callback, origin) = match self.stage {
            Projection::Key => &self.callbacks[0],
            Projection::Value => &self.callbacks[1],
        };
        let signature = eval.type_for_dispatch(&eval.p.node(*origin).ty, self.env);
        let request =
            NativeRequest::checked(callback, &signature, item.clone(), self.span, eval.backend)?;
        Ok(NativeStep::Call(
            request,
            NativePending::DictionaryComprehension(self),
        ))
    }

    pub(super) fn accept(mut self: Box<Self>, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        self.stage = match self.stage {
            Projection::Key => {
                self.builder.accept_key(eval, value, self.span)?;
                Projection::Value
            }
            Projection::Value => {
                self.builder.accept_value(value)?;
                self.index += 1;
                Projection::Key
            }
        };
        self.step(eval)
    }
}

impl Machine<'_> {
    pub(super) fn dictionary_comprehension(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: DictionarySite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let ir = ExecutionIr::from_prepared(eval.p);
        let invalid = || invariant(span, "invalid verified dictionary comprehension");
        let call = ir
            .kernel_call(site.origin)
            .filter(|call| {
                call.operation() == CoreOp::ComprehensionDictionary && call.span() == span
            })
            .ok_or_else(invalid)?;
        let [key_origin, value_origin, _] = call.operands() else {
            return Err(invalid());
        };
        let [key, value, V::Sequence(entries)] =
            <[V; 3]>::try_from(args.into_vec()).map_err(|_| invalid())?
        else {
            return Err(invalid());
        };
        let destination = self
            .image
            .code
            .demand_return_site(
                self.active.function,
                at,
                Callee::DictionaryComprehension(site),
            )
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        eval.tick(span)?;
        let state = Box::new(DictionaryPending {
            builder: DictionaryBuilder::begin(entries.len(), span)?,
            entries,
            callbacks: [(key, *key_origin), (value, *value_origin)],
            index: 0,
            stage: Projection::Key,
            env: self.active.env,
            span,
        });
        let step = state.step(eval)?;
        self.advance_native(
            eval,
            destination,
            NativeFamily::DictionaryComprehension,
            step,
            None,
            span,
        )
    }
}
