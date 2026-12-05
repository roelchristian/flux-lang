//! A verified Action force retains its checked Arrow reader across both
//! stages of each user callback on the existing VM return stack.
use super::{
    dyadic_demand::{DyadicReturn, DyadicStage},
    native_demand::{NativeFamily, NativePending, NativeStep},
    *,
};
use crate::hir_eval::{
    effects::{
        data_fold::{callback_output, FoldCursor, FoldStep},
        data_outcome,
    },
    resources,
};

pub(super) struct DataFoldPending {
    cursor: FoldCursor,
    action: Rc<Action>,
    signature: Type,
    stage: DyadicStage,
    span: Span,
    _storage: resources::MemoryReservation,
}

impl DataFoldPending {
    pub(super) fn accept(mut self: Box<Self>, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        match self.stage.accept(eval, &self.signature, value, self.span)? {
            DyadicReturn::Request(request) => {
                return Ok(NativeStep::Call(request, NativePending::DataFold(self)));
            }
            DyadicReturn::Value(value) => self.cursor.accept(value, self.span)?,
        }
        match self.cursor.step(eval, self.span)? {
            FoldStep::Done(value) => {
                let span = self.span;
                drop(self);
                finish(value, span)
            }
            FoldStep::Batch(batch) => {
                let Action::DataFold(spec) = self.action.as_ref() else {
                    return Err(invariant(
                        self.span,
                        "retained Arrow fold lost its checked action",
                    ));
                };
                let (request, stage) = DyadicStage::request(
                    eval,
                    &spec.callback,
                    &self.signature,
                    [self.cursor.accumulator(), batch],
                    self.span,
                )?;
                self.stage = stage;
                Ok(NativeStep::Call(request, NativePending::DataFold(self)))
            }
        }
    }
}

fn finish(value: V, span: Span) -> R<NativeStep> {
    crate::hir_eval::cancellation::checkpoint(span)?;
    Ok(NativeStep::Done(value))
}

pub(super) fn prepare_data_fold(
    eval: &mut Eval<'_>,
    action: Rc<Action>,
    span: Span,
) -> R<NativeStep> {
    let Action::DataFold(spec) = action.as_ref() else {
        return Err(invariant(
            span,
            "verified Arrow force has a different action",
        ));
    };
    eval.before_force(span)?;
    eval.record(Event::VmOwnedDataFold);
    let mut cursor = match FoldCursor::open(spec, eval) {
        Ok(cursor) => cursor,
        Err(fault) => {
            let value = data_outcome(eval.p, Err(fault), span)?;
            drop(action);
            return finish(value, span);
        }
    };
    let batch = match cursor.step(eval, span)? {
        FoldStep::Done(value) => {
            drop(action);
            return finish(value, span);
        }
        FoldStep::Batch(batch) => batch,
    };
    let signature = Type::Fun(
        Box::new(spec.accumulator.clone()),
        Box::new(Type::Fun(
            Box::new(spec.batch.clone()),
            Box::new(callback_output(spec)),
        )),
    );
    let fail = |why| error(span, why);
    let bytes = super::super::type_heap_bytes(&signature)
        .map_err(fail)?
        .checked_add(size_of::<DataFoldPending>())
        .ok_or_else(|| fail(resources::TRACKED_MEMORY_LIMIT))?;
    let storage = resources::reserve(bytes).map_err(fail)?;
    let (request, stage) = DyadicStage::request(
        eval,
        &spec.callback,
        &signature,
        [cursor.accumulator(), batch],
        span,
    )?;
    Ok(NativeStep::Call(
        request,
        NativePending::DataFold(Box::new(DataFoldPending {
            cursor,
            action,
            signature,
            stage,
            span,
            _storage: storage,
        })),
    ))
}

impl Machine<'_> {
    pub(super) fn start_data_fold_force(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        action: Rc<Action>,
        span: Span,
    ) -> R<()> {
        let destination = self
            .image
            .code
            .context_force_site(self.active.function, at)
            .filter(|site| self.active.pc == site.resume)
            .ok_or_else(|| invariant(span, "Arrow fold lost its verified force destination"))?;
        self.scopes
            .last_mut()
            .ok_or_else(|| invariant(span, "missing verified Arrow fold force scope"))?
            .builtin = true;
        let next = prepare_data_fold(eval, action, span)?;
        self.advance_native(eval, destination, NativeFamily::DataFold, next, None, span)
    }
}
