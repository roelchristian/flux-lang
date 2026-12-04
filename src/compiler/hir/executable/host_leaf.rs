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
        let ExprKind::Call(Target::Builtin(operation), args) = &action.kind else {
            return None;
        };
        let guard = match operation {
            CoreOp::SysPid if node.ty == Type::Prim(Prim::N) => HostCapability::ProcessId,
            CoreOp::SysArgs if matches!(&node.ty, Type::Seq(item) if **item == Type::Prim(Prim::S)) => {
                HostCapability::Arguments
            }
            CoreOp::ClockNow
                if matches!(&node.ty, Type::Result(ok, failure)
                    if **ok == Type::Prim(Prim::Z)
                        && matches!(failure.as_ref(), Type::Nominal(owner)
                            if owner.name == "ioerr"
                                && Some(owner.id) == crate::standard_errors::owner_id("ioerr"))) =>
            {
                HostCapability::Clock
            }
            _ => return None,
        };
        let effect = operation.native_host_effect()?;
        let builtin = crate::builtins::for_operation(*operation)?;
        if builtin.arity != 0
            || !args.is_empty()
            || !effect.complete
            || effect.guard != guard
            || !matches!(&action.ty, Type::Action(result) if **result == node.ty)
            || node.lift_mode.is_some()
            || action.lift_mode.is_some()
            || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "!")
            || !matches!(&action.evidence, Some(Operation::Builtin(name)) if name == builtin.canonical)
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
        hir::executable::{lower, verify, Instruction, Ty},
        parser::parse,
        semantic::{prepare, Mode},
    };

    #[test]
    fn genuine_host_leaf_verifier_rejects_altered_operation_or_force_owner() {
        let source =
            include_str!("../../../../benchmarks/qualification/transitus/host-process-id.flx");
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

    #[test]
    fn arguments_leaf_requires_the_exact_force_and_whole_action_register() {
        let source = include_str!("../../../../tests/fixtures/effects/control/host-arguments.flx");
        let parsed = parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::actions(ir).expect("checked source-bound script arguments");
        verify::module(ir, &image).unwrap();

        let (pc, dest, action, site) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, located)| match located.op {
                Instruction::ForceHostLeaf { dest, action, site } => Some((pc, dest, action, site)),
                _ => None,
            })
            .unwrap();
        assert_eq!(site.operation, CoreOp::SysArgs);
        let span = ir.program().node(site.force).span;
        let [owner] = image.functions.as_slice() else {
            panic!("expected one closed root owner");
        };
        let dest_ty = owner.registers[usize::from(dest.0)];
        let action_ty = owner.registers[usize::from(action.0)];
        assert!(matches!(dest_ty, Ty::Whole(_)) && matches!(action_ty, Ty::Whole(_)));
        assert_ne!(dest_ty, action_ty);

        for op in [
            Instruction::ForceHostLeaf {
                dest,
                action,
                site: HostLeafSite {
                    operation: CoreOp::SysPid,
                    ..site
                },
            },
            Instruction::ForceHostLeaf {
                dest,
                action: dest,
                site,
            },
            Instruction::ForceHostLeaf {
                dest: action,
                action,
                site,
            },
            Instruction::ForceHostLeaf {
                dest,
                action,
                site: HostLeafSite {
                    operand: site.force,
                    ..site
                },
            },
        ] {
            let mut forged = lower::actions(ir).unwrap();
            forged.code[pc].op = op;
            let error = verify::module(ir, &forged).unwrap_err();
            assert_eq!(error.structured().unwrap().primary, span);
        }

        // Both register types are already interned and independently legal;
        // only the exact verified ![s] entry may hold the action operand.
        let mut forged = lower::actions(ir).unwrap();
        forged.functions[0].registers[usize::from(action.0)] = dest_ty;
        let error = verify::module(ir, &forged).unwrap_err();
        assert!(error.message.contains("invalid typed host action register"));
        assert_eq!(error.structured().unwrap().primary, span);
    }

    #[test]
    fn clock_leaf_requires_exact_operation_result_and_standard_error_owner() {
        let source = include_str!("../../../../tests/fixtures/effects/control/host-clock-now.flx");
        let parsed = parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::actions(ir).expect("checked source-bound wall clock");
        verify::module(ir, &image).unwrap();

        let (pc, dest, action, site) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, located)| match located.op {
                Instruction::ForceHostLeaf { dest, action, site } => Some((pc, dest, action, site)),
                _ => None,
            })
            .unwrap();
        assert_eq!(site.operation, CoreOp::ClockNow);
        let span = ir.program().node(site.force).span;
        for replacement in [
            Instruction::ForceHostLeaf {
                dest,
                action,
                site: HostLeafSite {
                    operation: CoreOp::ClockMonotonic,
                    ..site
                },
            },
            Instruction::ForceHostLeaf {
                dest: action,
                action,
                site,
            },
        ] {
            let mut forged = lower::actions(ir).unwrap();
            forged.code[pc].op = replacement;
            assert_eq!(
                verify::module(ir, &forged)
                    .unwrap_err()
                    .structured()
                    .unwrap()
                    .primary,
                span
            );
        }

        // A coherent operand/force type pair still cannot change the domain
        // or smuggle in a lookalike nominal error with another identity.
        let Type::Result(ok, failure) = &ir.program().node(site.force).ty else {
            panic!("clock force must be fallible");
        };
        let Type::Nominal(mut other) = failure.as_ref().clone() else {
            panic!("clock error must be nominal");
        };
        other.id = other.id.checked_sub(1).unwrap();
        for result in [
            Type::Result(Box::new(Type::Prim(Prim::N)), failure.clone()),
            Type::Result(ok.clone(), Box::new(Type::Nominal(other))),
        ] {
            let mut forged = ir.program().clone();
            forged.arena[site.force.0].ty = result.clone();
            forged.arena[site.operand.0].ty = Type::Action(Box::new(result));
            assert!(HostLeafSite::admit(&forged, site.force).is_none());
            assert!(crate::hir::ExecutionIr::admit(&forged).is_err());
        }
    }
}
