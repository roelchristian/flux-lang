//! Checked row construction for deferred query projection.
use super::{NativeRequest, RowPending, RowStep};
use crate::{
    hir::{Span, TableSchema},
    hir_eval::{
        error, invariant, relations,
        resources::{self, SharedValues, TrackedVec},
        Eval, Table, R, V,
    },
    types::Type,
};
use std::rc::Rc;

pub(super) struct ProjectPending {
    source: Rc<Table>,
    target: Rc<TableSchema>,
    output: TrackedVec<V>,
    callback: V,
    signature: Type,
    signature_storage: Option<resources::MemoryReservation>,
    next: usize,
    span: Span,
}

impl ProjectPending {
    pub(super) fn start(
        eval: &mut Eval<'_>,
        callback: V,
        signature: Type,
        source: V,
        target: Rc<TableSchema>,
        span: Span,
    ) -> R<RowStep> {
        let V::Table(source) = source else {
            return Err(invariant(span, "query projection lost its checked table"));
        };
        let output = TrackedVec::try_with_capacity(source.len()).map_err(|why| error(span, why))?;
        Self {
            source,
            target,
            output,
            callback,
            signature,
            signature_storage: None,
            next: 0,
            span,
        }
        .step(eval)
    }

    fn step(mut self, eval: &mut Eval<'_>) -> R<RowStep> {
        if self.next == self.source.len() {
            return Ok(RowStep::Done(Table::try_from_rows(
                SharedValues::from_tracked(self.output),
                self.target,
                self.span,
            )?));
        }
        let row = self
            .source
            .get_tracked(self.next, self.span)?
            .ok_or_else(|| invariant(self.span, "checked query projection lost its row"))?;
        self.next += 1;
        if self.signature_storage.is_none() {
            let bytes = crate::hir_eval::engine::type_heap_bytes(&self.signature)
                .map_err(|why| error(self.span, why))?;
            self.signature_storage =
                Some(resources::reserve(bytes).map_err(|why| error(self.span, why))?);
        }
        let request = NativeRequest::checked(
            &self.callback,
            &self.signature,
            row,
            self.span,
            eval.backend,
        )?;
        Ok(RowStep::Call(request, RowPending::Project(self)))
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, row: V) -> R<RowStep> {
        if !relations::fits(&row, &self.target) {
            return Err(invariant(
                self.span,
                "df.select result disagrees with its checked schema",
            ));
        }
        self.output
            .try_push(row)
            .map_err(|why| error(self.span, why))?;
        self.step(eval)
    }
}
