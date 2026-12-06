//! Check the traversal effect and source shape independently of the callback.
use super::*;
use crate::core::operation::TraversalShape;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ContextTraversalSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) shape: TraversalShape,
}

impl ContextTraversalSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let [callback, collection] = call.operands() else {
            return None;
        };
        let shape = Self::checked_signature(
            call.operation(),
            &source.node(*callback).ty,
            &source.node(*collection).ty,
            call.result(),
        )?;
        (call.lift().is_none()
            && call.schema().is_none()
            && source.node(origin).callee_type.is_none()
            && call.source_operation_matches(ir))
        .then_some(Self {
            origin,
            operation: call.operation(),
            shape,
        })
    }

    pub(crate) fn checked_signature(
        operation: CoreOp,
        callback: &Type,
        source: &Type,
        output: &Type,
    ) -> Option<TraversalShape> {
        if !matches!(
            operation,
            CoreOp::OptTraverse | CoreOp::ResTraverse | CoreOp::SeqTraverse
        ) || !matches!(callback, Type::Fun(..))
        {
            return None;
        }
        let signature = operation.context_signature()?;
        let shape = signature.traversal_shape(source)?;
        if matches!(shape, TraversalShape::Abstract(_)) {
            return None;
        }
        super::super::validate::contextual_signature(
            operation,
            &[callback, source],
            output,
            Span::default(),
        )
        .ok()?;
        Some(shape)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parser, semantic};

    #[test]
    fn verifier_rederives_the_traversed_structure() {
        let syntax = parser::parse(
            "keep(x:z):?z := ?1 x\n!^ =>\n    ! print (@>/ &keep (form [2n] [1z 2z]))\n",
        )
        .unwrap();
        let ready = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = ready.execution_ir();
        let mut image = ExecutableModule::admit_strict_actions(ir).unwrap().unwrap();
        let (index, original) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, call)| match call.callee {
                Callee::ContextTraversal(site) => Some((index, site)),
                _ => None,
            })
            .unwrap();
        assert_eq!(original.shape, TraversalShape::Dense);
        verify::module_with_local_streams(ir, &image).unwrap();
        image.sites[index].callee = Callee::ContextTraversal(ContextTraversalSite {
            shape: TraversalShape::Sequence,
            ..original
        });
        assert!(verify::module_with_local_streams(ir, &image).is_err());
    }
}
