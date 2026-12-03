//! Source-bound contract for a VM-owned force of one callback-free host leaf.
use super::{CoreOp, ExprId, ExprKind, HirProgram, Operation, Prim, Type};
use crate::{hir::Target, HostCapability};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HostLeafSite {
    pub(crate) force: ExprId,
    pub(crate) operand: ExprId,
    pub(crate) operation: CoreOp,
}

impl HostLeafSite {
    /// Reconstruct the exact leaf from independently admitted HIR. Static
    /// evidence describes the required authority, not a runtime grant.
    pub(super) fn admit(source: &HirProgram, force: ExprId) -> Option<Self> {
        let node = source.arena.get(force.0)?;
        let ExprKind::Call(Target::Builtin(CoreOp::Execute), args) = &node.kind else {
            return None;
        };
        let &[operand] = args.as_slice() else {
            return None;
        };
        let action = source.arena.get(operand.0)?;
        let ExprKind::Call(Target::Builtin(operation @ CoreOp::SysPid), args) = &action.kind else {
            return None;
        };
        let effect = operation.native_host_effect()?;
        let builtin = crate::builtins::for_operation(*operation)?;
        if builtin.arity != 0
            || !args.is_empty()
            || !effect.complete
            || effect.guard != HostCapability::ProcessId
            || node.ty != Type::Prim(Prim::N)
            || !matches!(&action.ty, Type::Action(result) if **result == node.ty)
            || node.lift_mode.is_some()
            || action.lift_mode.is_some()
            || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "!")
            || !matches!(&action.evidence, Some(Operation::Builtin(name)) if name == "sys.pid")
        {
            return None;
        }
        Some(Self {
            force,
            operand,
            operation: *operation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir::executable::{lower, verify, Instruction},
        parser::parse,
        semantic::{prepare, Mode},
    };

    #[test]
    fn genuine_host_leaf_verifier_rejects_altered_operation_or_force_owner() {
        let source = include_str!("../../../../benchmarks/transitus/host-process-id.flx");
        let parsed = parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::module(ir).expect("checked source-bound process ID");
        verify::module(ir, &image).unwrap();
        let mut matched = 0;
        for (pc, located) in image.code.iter().enumerate() {
            let replacement = match located.op {
                Instruction::ConstructHostLeaf { dest, mut site } => {
                    site.operation = CoreOp::SysArgs;
                    Instruction::ConstructHostLeaf { dest, site }
                }
                Instruction::ForceHostLeaf {
                    dest,
                    action,
                    mut site,
                } => {
                    site.force = site.operand;
                    Instruction::ForceHostLeaf { dest, action, site }
                }
                _ => continue,
            };
            let mut forged = lower::module(ir).unwrap();
            forged.code[pc].op = replacement;
            let error = verify::module(ir, &forged).unwrap_err();
            assert_eq!(
                error.structured().unwrap().primary,
                ir.program().node(located.source).span
            );
            matched += 1;
        }
        assert_eq!(matched, 2);
    }
}
