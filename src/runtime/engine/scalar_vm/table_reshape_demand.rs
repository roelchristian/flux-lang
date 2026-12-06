//! Resume eager table reshaping after each verified callback return.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{
        retain_native_storage, NativeFamily, NativePending, NativeRequest, NativeStep,
    },
    *,
};
use crate::{
    hir::{executable::TableReshapeSite, TableSchema},
    hir_eval::{relational::window, resources, Table},
};
use std::rc::Rc;

pub(super) struct ReshapePending {
    source: Rc<Table>,
    target: Rc<TableSchema>,
    rows: window::Rows,
    callback: V,
    signature: Type,
    signature_storage: Option<resources::MemoryReservation>,
    active_row: Option<V>,
    next: usize,
    unpivot: bool,
    span: Span,
}

impl ReshapePending {
    fn step(mut self, eval: &mut Eval<'_>) -> R<NativeStep> {
        if self.next == self.source.len() {
            return Ok(NativeStep::Done(self.rows.finish(self.target)));
        }
        let row = self
            .source
            .get_tracked(self.next, self.span)?
            .ok_or_else(|| invariant(self.span, "checked reshape lost its source row"))?;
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
            row.clone(),
            self.span,
            eval.backend,
        )?;
        self.active_row = Some(row);
        Ok(NativeStep::Call(request, NativePending::TableReshape(self)))
    }

    pub(super) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        let row = self
            .active_row
            .take()
            .ok_or_else(|| invariant(self.span, "reshape returned without a source row"))?;
        self.rows
            .append_expansion(self.unpivot, &row, value, eval, self.span)?;
        drop(row);
        self.step(eval)
    }
}

enum PivotStage {
    Key,
    Label {
        key: V,
        partition: (usize, bool),
    },
    Cell {
        key: V,
        partition: (usize, bool),
        column: V,
    },
}

pub(super) struct PivotPending {
    source: Rc<Table>,
    target: Rc<TableSchema>,
    groups: window::PivotRows,
    callbacks: [V; 3],
    signatures: [Type; 3],
    row: V,
    next: usize,
    stage: PivotStage,
    span: Span,
    _memory: resources::MemoryReservation,
}

impl PivotPending {
    fn request(self: Box<Self>, index: usize, eval: &Eval<'_>) -> R<NativeStep> {
        let request = NativeRequest::checked(
            &self.callbacks[index],
            &self.signatures[index],
            self.row.clone(),
            self.span,
            eval.backend,
        )?;
        Ok(NativeStep::Call(request, NativePending::Pivot(self)))
    }

    pub(super) fn accept(mut self: Box<Self>, eval: &mut Eval<'_>, value: V) -> R<NativeStep> {
        match std::mem::replace(&mut self.stage, PivotStage::Key) {
            PivotStage::Key => {
                let partition = self.groups.key(&value, self.span)?;
                self.stage = PivotStage::Label {
                    key: value,
                    partition,
                };
                self.request(1, eval)
            }
            PivotStage::Label { key, partition } => {
                self.stage = PivotStage::Cell {
                    key,
                    partition,
                    column: value,
                };
                self.request(2, eval)
            }
            PivotStage::Cell {
                key,
                partition,
                column,
            } => {
                self.groups
                    .append(partition, key, column, value, self.span)?;
                self.row = V::Unit;
                let Some(row) = self.source.get_tracked(self.next, self.span)? else {
                    return Ok(NativeStep::Done(self.groups.finish(
                        self.target,
                        eval,
                        self.span,
                    )?));
                };
                self.row = row;
                self.next += 1;
                self.request(0, eval)
            }
        }
    }
}

impl Machine<'_> {
    pub(super) fn table_reshape_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: TableReshapeSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(|| invariant(span, "invalid verified table reshape origin"))?;
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::TableReshape(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(|| invariant(span, "missing verified table reshape destination"))?;

        let types = CallArgs::from_exact(
            call.operands()
                .iter()
                .map(|&operand| eval.type_at(&eval.p.node(operand).ty, self.active.env)),
        );
        let next =
            prepare_table_reshape(eval, site.operation, args, types, call.schema(), None, span)?;
        self.advance_native(
            eval,
            destination,
            NativeFamily::TableReshape,
            next,
            None,
            span,
        )
    }
}

pub(super) fn prepare_table_reshape(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    args: CallArgs<V>,
    types: CallArgs<Type>,
    schema: Option<&Rc<TableSchema>>,
    argument_storage: Option<resources::MemoryReservation>,
    span: Span,
) -> R<NativeStep> {
    let invalid = || invariant(span, "verified table reshape lost its operands");
    eval.tick(span)?;
    let source = args.last().ok_or_else(invalid)?;
    let table_type = types.last().ok_or_else(invalid)?;
    window::table(source, table_type, span)?;
    let V::Table(source) = source else {
        return Err(invalid());
    };
    let source = source.clone();
    let target = crate::hir_eval::layout(schema, span)?;
    eval.record(Event::VmOwnedTableReshape);
    if operation == CoreOp::TablePivot {
        let [key, label, cell, _] = <[V; 4]>::try_from(args.into_vec()).map_err(|_| invalid())?;
        let [key_type, label_type, cell_type, _] =
            <[Type; 4]>::try_from(types.into_vec()).map_err(|_| invalid())?;
        let signatures = [key_type, label_type, cell_type];
        let groups = window::PivotRows::new(source.len(), span)?;
        let Some(row) = source.get_tracked(0, span)? else {
            return Ok(NativeStep::Done(groups.finish(target, eval, span)?));
        };
        let bytes = if argument_storage.is_some() {
            size_of::<PivotPending>()
        } else {
            signatures
                .iter()
                .try_fold(size_of::<PivotPending>(), |sum, ty| {
                    let bytes = crate::hir_eval::engine::type_heap_bytes(ty)
                        .map_err(|why| error(span, why))?;
                    sum.checked_add(bytes)
                        .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))
                })?
        };
        let memory = retain_native_storage(bytes, argument_storage, span)?;
        Box::new(PivotPending {
            source,
            target,
            groups,
            callbacks: [key, label, cell],
            signatures,
            row,
            next: 1,
            stage: PivotStage::Key,
            span,
            _memory: memory,
        })
        .request(0, eval)
    } else {
        let callback = args.into_iter().next().ok_or_else(invalid)?;
        let signature = types.into_iter().next().ok_or_else(invalid)?;
        ReshapePending {
            source,
            target,
            rows: window::Rows::new(),
            callback,
            signature,
            signature_storage: argument_storage,
            active_row: None,
            next: 0,
            unpivot: operation == CoreOp::TableUnpivot,
            span,
        }
        .step(eval)
    }
}
