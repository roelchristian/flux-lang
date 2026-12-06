//! Incremental Arrow action forcing. The shared cursor owns the host reader
//! and accumulator while the caller owns each checked callback application.
use super::{data_outcome, host_io, invariant, Eval, IoFault, Span, Text, Type, R, V};
use crate::{
    hir_eval::{
        data_exchange::{ArrowBatchReader, Fault},
        value::DataFold,
    },
    types::Prim,
    HostCapability,
};

pub(in crate::hir_eval) enum FoldStep {
    Batch(V),
    Done(V),
}

pub(in crate::hir_eval) struct FoldCursor {
    reader: Option<ArrowBatchReader<Text>>,
    accumulator: V,
    until: bool,
}

impl FoldCursor {
    pub(in crate::hir_eval) fn open(spec: &DataFold, eval: &mut Eval<'_>) -> Result<Self, Fault> {
        if let Some(fault) = eval
            .capabilities
            .denial(HostCapability::FileRead, &spec.path)
        {
            return Err(Fault::Io(fault));
        }
        let opened = host_io(|| eval.input.open(&spec.path))
            .map_err(|fault| Fault::Io(IoFault::system(&spec.path, fault, false)))?;
        let reader = ArrowBatchReader::open(opened, spec.path.clone(), spec.schema.clone())?;
        Ok(Self {
            reader: Some(reader),
            accumulator: spec.seed.clone(),
            until: spec.until,
        })
    }

    pub(in crate::hir_eval) fn step(&mut self, eval: &mut Eval<'_>, span: Span) -> R<FoldStep> {
        let result = match self
            .reader
            .as_mut()
            .map_or(Ok(None), ArrowBatchReader::next_batch)
        {
            Ok(Some(batch)) => {
                if let V::Table(table) = &batch {
                    eval.charge_work(table.len(), span)?;
                }
                return Ok(FoldStep::Batch(batch));
            }
            Ok(None) => Ok(()),
            Err(fault) => Err(fault),
        };
        // Release the host reader and frame scratch before returning a value
        // or materializing a recoverable data failure.
        self.reader = None;
        let accumulator = std::mem::replace(&mut self.accumulator, V::Unit);
        data_outcome(eval.p, result.map(|()| accumulator), span).map(FoldStep::Done)
    }

    pub(in crate::hir_eval) fn accumulator(&self) -> V {
        self.accumulator.clone()
    }

    pub(in crate::hir_eval) fn accept(&mut self, value: V, span: Span) -> R<()> {
        if self.until {
            let V::Tuple(items) = value else {
                return Err(invariant(
                    span,
                    "checked Arrow fold_until returned an invalid step",
                ));
            };
            let [next, V::Bool(keep_going)] = &items[..] else {
                return Err(invariant(
                    span,
                    "checked Arrow fold_until returned an invalid step",
                ));
            };
            self.accumulator = next.clone();
            if !keep_going {
                self.reader = None;
            }
        } else {
            self.accumulator = value;
        }
        Ok(())
    }
}

pub(in crate::hir_eval) fn callback_output(spec: &DataFold) -> Type {
    if spec.until {
        Type::Tuple(vec![spec.accumulator.clone(), Type::Prim(Prim::B)])
    } else {
        spec.accumulator.clone()
    }
}

pub(super) fn run(spec: &DataFold, eval: &mut Eval<'_>, span: Span) -> R<V> {
    let mut cursor = match FoldCursor::open(spec, eval) {
        Ok(cursor) => cursor,
        Err(fault) => return data_outcome(eval.p, Err(fault), span),
    };
    let callback_output = callback_output(spec);
    let callback_tail = Type::Fun(
        Box::new(spec.batch.clone()),
        Box::new(callback_output.clone()),
    );
    loop {
        match cursor.step(eval, span)? {
            FoldStep::Done(value) => return Ok(value),
            FoldStep::Batch(batch) => {
                // The continuation flag cannot retain a lexical environment.
                let value = eval.stream_frame_scope(&spec.accumulator, |eval| {
                    let partial = eval.apply_unary(
                        spec.callback.clone(),
                        cursor.accumulator(),
                        spec.accumulator.clone(),
                        callback_tail.clone(),
                        span,
                    )?;
                    eval.apply_unary(
                        partial,
                        batch,
                        spec.batch.clone(),
                        callback_output.clone(),
                        span,
                    )
                })?;
                cursor.accept(value, span)?;
            }
        }
    }
}
