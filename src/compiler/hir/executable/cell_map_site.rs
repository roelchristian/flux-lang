//! Verify source-bound unary callbacks over dense cell views.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CellMapSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl CellMapSite {
    pub(super) fn arity(self) -> usize {
        if self.operation == CoreOp::ArrayWindowMap {
            4
        } else {
            3
        }
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        let naturals = Type::Seq(Box::new(Type::Prim(Prim::N)));
        let (callback, input) = match (operation, call.operands()) {
            (CoreOp::ArrayRankMap, [rank, callback, input])
                if source.node(*rank).ty == Type::Prim(Prim::N) =>
            {
                (callback, input)
            }
            (CoreOp::ArrayWindowMap, [axes, widths, callback, input])
                if source.node(*axes).ty == naturals && source.node(*widths).ty == naturals =>
            {
                (callback, input)
            }
            _ => return None,
        };
        let Type::Fun(cell, result) = &source.node(*callback).ty else {
            return None;
        };
        (call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && call.source_operation_matches(ir)
            && equivalent_type(
                cell.array_element()?,
                source.node(*input).ty.array_element()?,
            )
            && equivalent_type(result, call.result().array_element()?))
        .then_some(Self { origin, operation })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_cell_maps_reject_forged_callback_cell_types() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/dense-cell-map.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        for operation in [CoreOp::ArrayRankMap, CoreOp::ArrayWindowMap] {
            let site = (0..source.arena.len())
                .filter_map(|index| CellMapSite::admit(source, ExprId(index)))
                .find(|site| site.operation == operation)
                .unwrap();
            let mut forged = source.clone();
            let ExprKind::Call(_, operands) = &forged.node(site.origin).kind else {
                unreachable!();
            };
            let callback = operands[site.arity() - 2];
            let Type::Fun(input, _) = &mut forged.arena[callback.0].ty else {
                unreachable!();
            };
            **input = Type::Prim(Prim::Z);
            assert!(CellMapSite::admit(&forged, site.origin).is_none());
        }
    }
}
