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

    pub(crate) fn has_count(self) -> bool {
        matches!(
            self.operation,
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
        use CoreOp::*;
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
        let (input, operands) = call.operands().split_last()?;
        let (Type::Table(row), Type::Seq(result)) = (&source.node(*input).ty, call.result()) else {
            return None;
        };
        let natural = Type::Prim(Prim::N);
        let callbacks = if site.has_count() {
            if source.node(operands[0]).ty != natural {
                return None;
            }
            &operands[1..]
        } else {
            operands
        };
        let [partition, order, value @ ..] = callbacks else {
            return None;
        };
        let callback_result = |id| match &source.node(id).ty {
            Type::Fun(input, output) if equivalent_type(input, row) => Some(output.as_ref()),
            _ => None,
        };
        let owner = owner.and_then(|owner| owner.definition(source));
        let proves = |class, ty| scalar_evidence::structural_class(class, ty, owner);
        let mut order = callback_result(*order)?;
        while let Type::Optional(inner) = order {
            order = inner;
        }
        if !proves(Class::Hash, callback_result(*partition)?) || !proves(Class::Ord, order) {
            return None;
        }
        let valid = match (site.operation, value) {
            (WindowRownum | WindowRank | WindowDenseRank, []) => **result == natural,
            (WindowLag | WindowLead, [value]) => {
                let item = callback_result(*value)?;
                crate::types::admissible_owned_type(item)
                    && matches!(result.as_ref(), Type::Optional(payload) if equivalent_type(payload, item))
            }
            (WindowCumsum | WindowRollMean, [value]) => {
                let item = callback_result(*value)?;
                if !(proves(Class::Num, item) && proves(Class::Ord, item)) {
                    return None;
                }
                if site.operation == WindowCumsum {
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
        valid.then_some(site)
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
