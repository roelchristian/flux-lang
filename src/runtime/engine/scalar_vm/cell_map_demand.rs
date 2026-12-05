//! Verified unary callbacks over shared dense views.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{
        retain_native_signature, NativeFamily, NativePending, NativeRequest, NativeStep,
    },
    *,
};
use crate::{
    hir::executable::CellMapSite,
    hir_eval::{
        array::{window_cells, Dense, RankCells},
        exact_index, resources,
    },
};

pub(super) struct CellMapPending {
    input: Rc<Dense>,
    cells: RankCells,
    signature: Type,
    callback: V,
    span: Span,
    _storage: resources::MemoryReservation,
}

impl CellMapPending {
    fn request(self: Box<Self>, eval: &Eval<'_>, cell: V) -> R<NativeStep> {
        let request = NativeRequest::checked(
            &self.callback,
            &self.signature,
            cell,
            self.span,
            eval.backend,
        )?;
        Ok(NativeStep::Call(request, NativePending::CellMap(self)))
    }

    pub(super) fn accept(mut self: Box<Self>, eval: &Eval<'_>, value: V) -> R<NativeStep> {
        self.cells.push(value);
        match self.cells.next(&self.input, self.span)? {
            Some(cell) => self.request(eval, cell),
            None => self.cells.finish(self.span).map(NativeStep::Done),
        }
    }
}

impl Machine<'_> {
    pub(super) fn cell_map_operation(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        site: CellMapSite,
        args: CallArgs<V>,
        dest: Reg,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified dense cell map");
        let call = ExecutionIr::from_prepared(eval.p)
            .kernel_call(site.origin)
            .filter(|call| call.operation() == site.operation && call.span() == span)
            .ok_or_else(invalid)?;
        let destination = self
            .image
            .code
            .demand_return_site(self.active.function, at, Callee::CellMap(site))
            .filter(|site| site.resume == self.active.pc && site.dest == dest)
            .ok_or_else(invalid)?;
        let function = *call.operands().iter().rev().nth(1).ok_or_else(invalid)?;
        let step = prepare_cell_map(
            eval,
            site.operation,
            args.into_vec(),
            |eval| {
                (
                    eval.type_at(&eval.p.node(function).ty, self.active.env),
                    None,
                )
            },
            span,
        )?;
        self.advance_native(eval, destination, NativeFamily::CellMap, step, None, span)
    }
}

pub(super) fn prepare_cell_map(
    eval: &mut Eval<'_>,
    operation: CoreOp,
    args: Vec<V>,
    signature: impl FnOnce(&Eval<'_>) -> (Type, Option<resources::MemoryReservation>),
    span: Span,
) -> R<NativeStep> {
    let invalid = || invariant(span, "invalid verified dense cell map");
    // The checked native dispatch and the array kernel each charge entry.
    eval.tick(span)?;
    eval.tick(span)?;
    let (input, rank, callback) = match operation {
        CoreOp::ArrayRankMap => {
            let [rank, callback, V::Dense(input)] =
                <[V; 3]>::try_from(args).map_err(|_| invalid())?
            else {
                return Err(invalid());
            };
            let rank = exact_index(&rank).map_err(|why| error(span, why))?;
            (input, rank, callback)
        }
        CoreOp::ArrayWindowMap => {
            let [axes, widths, callback, source] =
                <[V; 4]>::try_from(args).map_err(|_| invalid())?;
            let (input, rank) = window_cells(&axes, &widths, &source, span)?;
            drop((axes, widths, source));
            // Fused windowing keeps both charges of its rank-map stage.
            eval.tick(span)?;
            eval.tick(span)?;
            (input, rank, callback)
        }
        _ => return Err(invalid()),
    };
    let mut cells = RankCells::new(rank, &input, span)?;
    let Some(cell) = cells.next(&input, span)? else {
        return cells.finish(span).map(NativeStep::Done);
    };
    let (signature, storage) = signature(eval);
    let storage = retain_native_signature::<CellMapPending>(&signature, storage, span)?;
    Box::new(CellMapPending {
        input,
        cells,
        signature,
        callback,
        span,
        _storage: storage,
    })
    .request(eval, cell)
}
