//! Checked accumulator-first folds and scans over a finite structural source.
use super::*;
use crate::core::operation::TraversalShape;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StructuralFoldSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) shape: TraversalShape,
}

impl StructuralFoldSite {
    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        owns_source: impl FnOnce(u32) -> bool,
    ) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        if !matches!(operation, CoreOp::Fold | CoreOp::Scan)
            || call.lift().is_some()
            || call.schema().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let &[callback, seed, collection] = call.operands() else {
            return None;
        };
        let shape = Self::checked_signature(
            operation,
            &source.node(callback).ty,
            &source.node(seed).ty,
            &source.node(collection).ty,
            call.result(),
        )?;
        if matches!(shape, TraversalShape::Abstract(head) if !owns_source(head)) {
            return None;
        }
        Some(Self {
            origin,
            operation,
            shape,
        })
    }

    pub(super) fn reference_head(node: &crate::hir::ExprNode) -> Option<u32> {
        if !matches!(
            node.kind,
            ExprKind::Reference(Target::Builtin(CoreOp::Fold))
        ) || node.lift_mode.is_some()
            || node.callee_type.is_some()
            || node.table_schema.is_some()
        {
            return None;
        }
        let Type::Fun(callback, rest) = &node.ty else {
            return None;
        };
        let Type::Fun(seed, rest) = rest.as_ref() else {
            return None;
        };
        let Type::Fun(source, output) = rest.as_ref() else {
            return None;
        };
        match Self::checked_signature(CoreOp::Fold, callback, seed, source, output)? {
            TraversalShape::Abstract(head) => Some(head),
            _ => None,
        }
    }

    pub(crate) fn checked_signature(
        operation: CoreOp,
        callback: &Type,
        seed: &Type,
        source: &Type,
        output: &Type,
    ) -> Option<TraversalShape> {
        let shape = TraversalShape::of(source)?;
        if shape == TraversalShape::Dense {
            return None;
        }
        let accumulator = match (operation, output) {
            (CoreOp::Fold, output) => output,
            (CoreOp::Scan, Type::Seq(item)) if shape == TraversalShape::Sequence => item.as_ref(),
            _ => return None,
        };
        let (item, _) = shape.parts(source)?;
        let Type::Fun(initial, rest) = callback else {
            return None;
        };
        let Type::Fun(element, result) = rest.as_ref() else {
            return None;
        };
        (equivalent_type(initial, seed)
            && equivalent_type(element, item)
            && equivalent_type(result, accumulator)
            && equivalent_type(seed, accumulator))
        .then_some(shape)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifier_rederives_the_structural_scan_output() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/structural-scan.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::complete_startup(ir).expect("complete structural scan image");
        verify::module(ir, &image).unwrap();
        let scan = image
            .sites
            .iter_mut()
            .find_map(|call| match &mut call.callee {
                Callee::StructuralFold(site) if site.operation == CoreOp::Scan => Some(site),
                _ => None,
            })
            .unwrap();
        scan.operation = CoreOp::Fold;
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn verifier_rederives_polymorphic_source_witnesses() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/polymorphic-structures.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::complete_startup(ir).expect("complete structural image");
        verify::module(ir, &image).unwrap();

        let fold = image
            .sites
            .iter_mut()
            .find_map(|call| match &mut call.callee {
                Callee::StructuralFold(site)
                    if matches!(site.shape, TraversalShape::Abstract(_)) =>
                {
                    Some(site)
                }
                _ => None,
            })
            .unwrap();
        fold.shape = TraversalShape::Sequence;
        assert!(verify::module(ir, &image).is_err());

        let mut image = lower::complete_startup(ir).unwrap();
        let traversal = image
            .sites
            .iter_mut()
            .find_map(|call| match &mut call.callee {
                Callee::WitnessedContext(site) if site.source_head.is_some() => Some(site),
                _ => None,
            })
            .unwrap();
        traversal.source_head = None;
        assert!(verify::module(ir, &image).is_err());
    }
}
