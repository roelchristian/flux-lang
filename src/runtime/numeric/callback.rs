//! Concrete scalar callback evidence shared by packed dispatch and DAG probes.
use super::TotalRealUnary;
use crate::{
    builtins::{for_operation, CallbackBehavior, Effect, FailureBehavior},
    core::operation::Operation,
    hir::{CoreOp, ExprKind, HirProgram, LiftMode, Target},
    hir_eval::{array::Dense, Function, V},
    types::{Prim, Type},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::hir_eval) enum ScalarUnary {
    Real(TotalRealUnary),
    Not,
}

impl ScalarUnary {
    pub(in crate::hir_eval) fn checked(op: CoreOp, item: &Type) -> Option<Self> {
        let builtin = for_operation(op)?;
        let contract = builtin.execution_contract(&[item], item, Some(LiftMode::Scalar));
        if builtin.arity != 1
            || contract.effect != Effect::Pure
            || contract.failure != FailureBehavior::TotalInCheckedScalarDomain
            || contract.callbacks != CallbackBehavior::NoCallbacks
            || contract.returns_recoverable_failure
        {
            return None;
        }
        match item {
            Type::Prim(Prim::R) => Some(Self::Real(TotalRealUnary::from_core(op)?)),
            Type::Prim(Prim::B) if op == CoreOp::Not => Some(Self::Not),
            _ => None,
        }
    }

    #[inline]
    fn apply(self, v: V) -> V {
        match (self, v) {
            (Self::Real(op), V::Real(r)) => V::Real(op.apply(r)),
            (Self::Not, V::Bool(b)) => V::Bool(!b),
            _ => unreachable!("admitted packed callback domain"),
        }
    }
}

/// A bounded composition of total scalar operations on one formal, with no
/// captured loads, application bridge, allocation or user control flow in its
/// body. A user frame and its type evidence are still admitted on the first
/// cell. This is not an inliner for arbitrary closures.
pub(in crate::hir_eval) struct CallbackBody {
    ops: [Option<ScalarUnary>; Self::LIMIT],
    count: usize,
}

impl CallbackBody {
    // Keep the first ordinary call as a bounded frame/admission witness.
    const LIMIT: usize = 8;

    pub(in crate::hir_eval) fn checked(
        p: &HirProgram,
        f: &V,
        input: &Dense,
        item: &Type,
        output: &Type,
    ) -> Option<Self> {
        if item != output
            || match item {
                Type::Prim(Prim::R) => input.real_view().is_none(),
                Type::Prim(Prim::B) => input.bool_view().is_none(),
                _ => true,
            }
        {
            return None;
        }
        let V::Fun(f) = f else {
            return None;
        };
        let Function::User { descriptor, .. } = &f.code else {
            return None;
        };
        let formals = &descriptor.formals;
        if f.bound.is_some()
            || formals.len() != 1
            || descriptor.open_rows
            || descriptor.shape_contract.is_some()
        {
            return None;
        }
        let Type::Fun(arg, ret) = &descriptor.declared else {
            return None;
        };
        // A rank-one same-domain variable can be specialized to the
        // authenticated map item; the first ordinary invocation admits
        // that exact type instance and accounts for its evidence.
        if arg != ret || (arg.as_ref() != item && !matches!(arg.as_ref(), Type::Var(_))) {
            return None;
        }
        let mut id = descriptor.body;
        let mut plan = Self {
            ops: [None; Self::LIMIT],
            count: 0,
        };
        loop {
            let node = p.arena.get(id.0)?;
            if node.ty != **arg || node.table_schema.is_some() || node.callee_type.is_some() {
                return None;
            }
            match &node.kind {
                ExprKind::Load(symbol)
                    if *symbol == formals[0]
                        && node.evidence.is_none()
                        && node.lift_mode.is_none() =>
                {
                    return Some(plan);
                }
                ExprKind::Call(Target::Builtin(op), args)
                    if matches!(node.lift_mode, None | Some(LiftMode::Scalar)) =>
                {
                    let [arg_id] = args.as_slice() else {
                        return None;
                    };
                    if arg_id.0 >= id.0 {
                        return None;
                    }
                    let spec = crate::builtins::lookup(match &node.evidence {
                        Some(Operation::Builtin(name)) => name,
                        Some(Operation::Numeric { operator, result }) if result == &node.ty => {
                            operator
                        }
                        _ => return None,
                    })?;
                    if spec.op != Some(*op) {
                        return None;
                    }
                    *plan.ops.get_mut(plan.count)? = Some(ScalarUnary::checked(*op, item)?);
                    plan.count += 1;
                    id = *arg_id;
                }
                _ => return None,
            }
        }
    }

    pub(in crate::hir_eval) fn work_per_call(&self) -> usize {
        // Application, load, and one expression plus one dispatch per op.
        2 * (self.count + 1)
    }

    #[inline]
    pub(in crate::hir_eval) fn lane(&self, mut value: V) -> V {
        for op in self.ops[..self.count].iter().rev().flatten() {
            value = op.apply(value);
        }
        value
    }
}
