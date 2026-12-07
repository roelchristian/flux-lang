//! Source proof for eager, seedless sequence reduction and scanning.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SequenceReductionSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl SequenceReductionSite {
    pub(super) fn supports(operation: CoreOp, complete: bool) -> bool {
        operation == CoreOp::InclusiveScan || complete && operation == CoreOp::Reduce
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        let [reducer, sequence] = call.operands() else {
            return None;
        };
        let node = source.node(origin);
        (call.lift().is_none()
            && node.callee_type.is_none()
            && equivalent_type(call.result(), &node.ty)
            && (operation != CoreOp::Reduce || call.source_operation_matches(ir))
            && Self::checked_signature(
                operation,
                &source.node(*reducer).ty,
                &source.node(*sequence).ty,
                call.result(),
            ))
        .then_some(Self { origin, operation })
    }

    pub(crate) fn checked_signature(
        operation: CoreOp,
        reducer: &Type,
        input: &Type,
        output: &Type,
    ) -> bool {
        let (Type::Fun(first, residual), Type::Seq(item)) = (reducer, input) else {
            return false;
        };
        let result = match (operation, output) {
            (CoreOp::InclusiveScan, Type::Seq(result))
            | (CoreOp::Reduce, Type::Optional(result)) => result,
            _ => return false,
        };
        let Type::Fun(second, returned) = residual.as_ref() else {
            return false;
        };
        [first, second, returned, result]
            .into_iter()
            .all(|part| equivalent_type(part, item))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seedless_reduction_requires_a_checked_optional_result() {
        let syntax = crate::parser::parse("a := @/ &+ [1z 2z]\n").unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .filter_map(|id| SequenceReductionSite::admit(source, ExprId(id)))
            .find(|site| site.operation == CoreOp::Reduce)
            .unwrap();
        assert!(AxisReductionSite::admit(source, site.origin).is_none());
        let mut forged = source.clone();
        forged.arena[site.origin.0].ty = Type::Seq(Box::new(Type::Prim(Prim::Z)));
        assert!(SequenceReductionSite::admit(&forged, site.origin).is_none());
    }

    #[test]
    fn inclusive_scan_verifies_its_signature_operand_order_and_finish() {
        let syntax = crate::parser::parse("a := +\\ [1z 2z]\nb := *\\ [3z 4z]\n").unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        let scans: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, site)| match site.callee {
                Callee::SequenceReduction(proof) => Some((index, proof)),
                _ => None,
            })
            .collect();
        let [(index, site), (_, foreign)] = scans.as_slice() else {
            panic!("expected two separately owned scans");
        };
        let mut forged = ir.program().clone();
        let ExprKind::Call(_, operands) = &mut forged.arena[site.origin.0].kind else {
            panic!("expected inclusive scan call");
        };
        let callback = operands[0];
        operands.swap(0, 1);
        assert!(SequenceReductionSite::admit(&forged, site.origin).is_none());
        let mut forged = ir.program().clone();
        forged.arena[callback.0].ty = Type::Prim(Prim::Z);
        assert!(SequenceReductionSite::admit(&forged, site.origin).is_none());

        image.sites[*index].callee = Callee::SequenceReduction(*foreign);
        assert!(verify::module(ir, &image).is_err());
        image.sites[*index].callee = Callee::SequenceReduction(*site);
        let window = image.sites[*index].operands;
        image.sites[*index].operands.first.0 += 1;
        assert!(verify::module(ir, &image).is_err());
        image.sites[*index].operands = window;
        let at = image.code.iter().position(|instruction| {
            matches!(instruction.op, Instruction::Call { site, .. } if site.0 as usize == *index)
        }).unwrap();
        image.code[at + 1].op = Instruction::Finish(Reg(u32::MAX));
        assert!(verify::module(ir, &image).is_err());
    }
}
