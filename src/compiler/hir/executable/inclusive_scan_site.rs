//! Source proof for the eager, seedless sequence scan.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct InclusiveScanSite {
    pub(crate) origin: ExprId,
}

impl InclusiveScanSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        let [reducer, sequence] = call.operands() else {
            return None;
        };
        let (Type::Fun(first, residual), Type::Seq(item), Type::Seq(output)) = (
            &source.node(*reducer).ty,
            &source.node(*sequence).ty,
            call.result(),
        ) else {
            return None;
        };
        let Type::Fun(second, returned) = residual.as_ref() else {
            return None;
        };
        let node = source.node(origin);
        (call.operation() == CoreOp::InclusiveScan
            && call.lift().is_none()
            && node.callee_type.is_none()
            && equivalent_type(call.result(), &node.ty)
            && [first, second, returned, output]
                .into_iter()
                .all(|part| equivalent_type(part, item)))
        .then_some(Self { origin })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                Callee::InclusiveScan(proof) => Some((index, proof)),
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
        assert!(InclusiveScanSite::admit(&forged, site.origin).is_none());
        let mut forged = ir.program().clone();
        forged.arena[callback.0].ty = Type::Prim(Prim::Z);
        assert!(InclusiveScanSite::admit(&forged, site.origin).is_none());

        image.sites[*index].callee = Callee::InclusiveScan(*foreign);
        assert!(verify::module(ir, &image).is_err());
        image.sites[*index].callee = Callee::InclusiveScan(*site);
        let window = image.sites[*index].operands;
        image.sites[*index].operands.first.0 += 1;
        assert!(verify::module(ir, &image).is_err());
        image.sites[*index].operands = window;
        let at = image.code.iter().position(|instruction| {
            matches!(instruction.op, Instruction::Call { site, .. } if site.0 as usize == *index)
        }).unwrap();
        image.code[at + 1].op = Instruction::Finish(Reg(u16::MAX));
        assert!(verify::module(ir, &image).is_err());
    }
}
