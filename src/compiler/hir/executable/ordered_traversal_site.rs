//! Admission of a sealed ordered effect over a native source shape.
use super::*;
use crate::{core::operation::TraversalShape, types::NominalId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OrderedTraversalSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) shape: TraversalShape,
}

impl OrderedTraversalSite {
    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        owns_source: impl FnOnce(u32) -> bool,
    ) -> Option<Self> {
        let node = source.arena.get(origin.0)?;
        let ExprKind::Call(Target::OrderedContext(operation, owner), operands) = &node.kind else {
            return None;
        };
        let builtin = crate::builtins::for_operation(*operation)?;
        if node.lift_mode.is_some()
            || node.callee_type.is_some()
            || !matches!(&node.evidence, Some(crate::core::operation::Operation::Builtin(name))
                if name == builtin.canonical)
        {
            return None;
        }
        let mut inputs = [&node.ty; 2];
        let inputs = inputs.get_mut(..operands.len())?;
        for (input, operand) in inputs.iter_mut().zip(operands) {
            *input = &source.arena.get(operand.0)?.ty;
        }
        let shape = Self::checked_signature(source, (*operation, owner), inputs, &node.ty)?;
        if matches!(shape, TraversalShape::Abstract(head) if !owns_source(head)) {
            return None;
        }
        Some(Self {
            origin,
            operation: *operation,
            shape,
        })
    }

    pub(crate) fn checked_signature(
        source: &HirProgram,
        (operation, owner): (CoreOp, &NominalId),
        inputs: &[&Type],
        output: &Type,
    ) -> Option<TraversalShape> {
        source.ordered_effects.get(owner)?;
        super::super::validate::ordered_native_shape(operation, owner, inputs, output)
    }

    pub(crate) fn arity(self) -> usize {
        if self.operation == CoreOp::ContextCollect {
            1
        } else {
            2
        }
    }

    pub(super) fn transfers_to_authored(self) -> bool {
        matches!(self.shape, TraversalShape::Abstract(_))
    }

    pub(super) fn reference_head(source: &HirProgram, node: &crate::hir::ExprNode) -> Option<u32> {
        let ExprKind::Reference(Target::OrderedContext(operation, owner)) = &node.kind else {
            return None;
        };
        if node.lift_mode.is_some() || node.callee_type.is_some() || node.table_schema.is_some() {
            return None;
        }
        let mut inputs = [&node.ty; 2];
        let inputs = inputs.get_mut(..crate::builtins::for_operation(*operation)?.arity)?;
        let mut output = &node.ty;
        for input in inputs.iter_mut() {
            let Type::Fun(argument, next) = output else {
                return None;
            };
            *input = argument;
            output = next;
        }
        match Self::checked_signature(source, (*operation, owner), inputs, output)? {
            TraversalShape::Abstract(head) => Some(head),
            _ => None,
        }
    }

    pub(crate) fn reference_owner(operation: CoreOp, mut signature: &Type) -> Option<&NominalId> {
        for _ in 0..crate::builtins::for_operation(operation)?.arity {
            let Type::Fun(_, output) = signature else {
                return None;
            };
            signature = output;
        }
        let (owner, [_]) = signature.nominal_parts()? else {
            return None;
        };
        Some(owner)
    }
}
