//! Verify both callbacks and the checked cell type of a derived contraction.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DerivedContractionSite {
    pub(crate) origin: ExprId,
}

impl DerivedContractionSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        if call.operation() != CoreOp::ArrayDerivedContract
            || call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|&id| &source.node(id).ty)
            .collect();
        super::super::validate::checked_tensor_signature(call.operation(), &inputs, call.result())
            .then_some(Self { origin })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_derived_contraction_rejects_forged_pair_and_fold_types() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/dense-derived-contraction.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .find_map(|id| DerivedContractionSite::admit(source, ExprId(id)))
            .unwrap();
        let ExprKind::Call(_, args) = &source.node(site.origin).kind else {
            unreachable!()
        };
        for &callback in &args[2..4] {
            let mut forged = source.clone();
            let Type::Fun(_, rest) = &mut forged.arena[callback.0].ty else {
                unreachable!()
            };
            let Type::Fun(_, output) = rest.as_mut() else {
                unreachable!()
            };
            **output = Type::Prim(Prim::S);
            assert!(DerivedContractionSite::admit(&forged, site.origin).is_none());
        }
    }
}
