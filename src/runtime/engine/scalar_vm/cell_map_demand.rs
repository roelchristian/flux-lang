//! Verified unary callbacks over shared dense views.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{NativeFamily, NativePending, NativeRequest, NativeStep},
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
        // The checked native dispatch and the array kernel each charge entry.
        eval.tick(span)?;
        eval.tick(span)?;
        let (input, rank, callback, function) = match (site.operation, call.operands()) {
            (CoreOp::ArrayRankMap, [_, function, _]) => {
                let [rank, callback, V::Dense(input)] =
                    <[V; 3]>::try_from(args.into_vec()).map_err(|_| invalid())?
                else {
                    return Err(invalid());
                };
                let rank = exact_index(&rank).map_err(|why| error(span, why))?;
                (input, rank, callback, *function)
            }
            (CoreOp::ArrayWindowMap, [_, _, function, _]) => {
                let [axes, widths, callback, source] =
                    <[V; 4]>::try_from(args.into_vec()).map_err(|_| invalid())?;
                let (input, rank) = window_cells(&axes, &widths, &source, span)?;
                drop((axes, widths, source));
                // Fused windowing keeps both charges of its rank-map stage.
                eval.tick(span)?;
                eval.tick(span)?;
                (input, rank, callback, *function)
            }
            _ => return Err(invalid()),
        };
        let mut cells = RankCells::new(rank, &input, span)?;
        let step = match cells.next(&input, span)? {
            Some(cell) => {
                let signature = eval.type_at(&eval.p.node(function).ty, self.active.env);
                let bytes = super::super::type_heap_bytes(&signature)
                    .map_err(|why| error(span, why))?
                    .checked_add(size_of::<CellMapPending>())
                    .ok_or_else(|| error(span, resources::TRACKED_MEMORY_LIMIT))?;
                let storage = resources::reserve(bytes).map_err(|why| error(span, why))?;
                Box::new(CellMapPending {
                    input,
                    cells,
                    signature,
                    callback,
                    span,
                    _storage: storage,
                })
                .request(eval, cell)?
            }
            None => NativeStep::Done(cells.finish(span)?),
        };
        self.advance_native(eval, destination, NativeFamily::CellMap, step, None, span)
    }
}
