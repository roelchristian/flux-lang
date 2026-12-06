//! Source-bound partition, order and value witnesses for row-aligned windows.
use super::*;
use crate::types::Class;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WindowColumnSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl WindowColumnSite {
    pub(super) fn supports(op: CoreOp) -> bool {
        use CoreOp::*;
        matches!(
            op,
            WindowRownum
                | WindowRank
                | WindowDenseRank
                | WindowLag
                | WindowLead
                | WindowCumsum
                | WindowRollMean
        )
    }

    pub(crate) fn has_count(operation: CoreOp) -> bool {
        matches!(
            operation,
            CoreOp::WindowLag | CoreOp::WindowLead | CoreOp::WindowRollMean
        )
    }

    pub(super) fn arity(self) -> usize {
        crate::builtins::for_operation(self.operation)
            .expect("row-aligned window in registry")
            .arity
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        owner: Option<Origin>,
    ) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let site = Self {
            origin,
            operation: call.operation(),
        };
        if !Self::supports(site.operation)
            || call.operands().len() != site.arity()
            || call.lift().is_some()
            || call.schema().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let operands: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &source.node(*id).ty)
            .collect();
        Self::checked_signature(
            site.operation,
            &operands,
            call.result(),
            owner.and_then(|owner| owner.definition(source)),
        )?;
        Some(site)
    }

    pub(super) fn checked_signature(
        operation: CoreOp,
        operands: &[&Type],
        output: &Type,
        owner: Option<&Definition>,
    ) -> Option<()> {
        use CoreOp::*;
        let (input, operands) = operands.split_last()?;
        let (Type::Table(row), Type::Seq(result)) = (input, output) else {
            return None;
        };
        let natural = Type::Prim(Prim::N);
        let callbacks = if Self::has_count(operation) {
            if *operands.first()? != &natural {
                return None;
            }
            &operands[1..]
        } else {
            operands
        };
        let [_, _, value @ ..] = callbacks else {
            return None;
        };
        let callback_result = |index: usize| match *callbacks.get(index)? {
            Type::Fun(input, output) if equivalent_type(input, row) => Some(output.as_ref()),
            _ => None,
        };
        let proves = |class, ty| scalar_evidence::structural_class(class, ty, owner);
        let mut order = callback_result(1)?;
        while let Type::Optional(inner) = order {
            order = inner;
        }
        if !proves(Class::Hash, callback_result(0)?) || !proves(Class::Ord, order) {
            return None;
        }
        let valid = match (operation, value) {
            (WindowRownum | WindowRank | WindowDenseRank, []) => **result == natural,
            (WindowLag | WindowLead, [_]) => {
                let item = callback_result(2)?;
                crate::types::admissible_owned_type(item)
                    && matches!(result.as_ref(), Type::Optional(payload) if equivalent_type(payload, item))
            }
            (WindowCumsum | WindowRollMean, [_]) => {
                let item = callback_result(2)?;
                if !(proves(Class::Num, item) && proves(Class::Ord, item)) {
                    return None;
                }
                if operation == WindowCumsum {
                    equivalent_type(item, result)
                } else {
                    let real = Type::Prim(Prim::R);
                    let quotient = if *item == real {
                        real
                    } else if proves(Class::Exact, item) {
                        Type::Prim(Prim::Q)
                    } else {
                        return None;
                    };
                    matches!(result.as_ref(), Type::Optional(payload) if **payload == quotient)
                }
            }
            _ => false,
        };
        valid.then_some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_aligned_windows_reject_forged_order_and_count_types() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/table-windows.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .filter_map(|id| WindowColumnSite::admit(source, ExprId(id), None))
            .find(|site| site.operation == CoreOp::WindowLead)
            .unwrap();
        let ExprKind::Call(_, operands) = &source.node(site.origin).kind else {
            unreachable!()
        };
        let mut forged = source.clone();
        let Type::Fun(_, result) = &mut forged.arena[operands[2].0].ty else {
            unreachable!()
        };
        **result = Type::Optional(Box::new(Type::Prim(Prim::B)));
        assert!(WindowColumnSite::admit(&forged, site.origin, None).is_none());

        let mut forged = source.clone();
        forged.arena[operands[0].0].ty = Type::Prim(Prim::Z);
        assert!(WindowColumnSite::admit(&forged, site.origin, None).is_none());
    }
}
