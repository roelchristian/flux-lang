//! Typed source proof for Optional and Result operations with checked callback stages.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PartialContextSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl PartialContextSite {
    pub(crate) fn arity(self) -> usize {
        match self.operation {
            CoreOp::OptFold | CoreOp::ResBimap | CoreOp::OptLift2 | CoreOp::ResLift2 => 3,
            _ => 2,
        }
    }

    pub(super) fn supports(operation: CoreOp) -> bool {
        matches!(
            operation,
            CoreOp::OptOrElse
                | CoreOp::OptFilter
                | CoreOp::OptFold
                | CoreOp::OptBind
                | CoreOp::ResBind
                | CoreOp::ResBimap
                | CoreOp::OptAp
                | CoreOp::ResAp
                | CoreOp::OptLift2
                | CoreOp::ResLift2
        )
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let site = Self {
            origin,
            operation: call.operation(),
        };
        if !Self::supports(site.operation)
            || call.operands().len() != site.arity()
            || call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let mut inputs = [call.result(); 3];
        let inputs = &mut inputs[..site.arity()];
        for (input, id) in inputs.iter_mut().zip(call.operands()) {
            *input = &source.node(*id).ty;
        }
        Self::checked_signature(site.operation, inputs, call.result()).then_some(site)
    }

    pub(super) fn checked_signature(operation: CoreOp, inputs: &[&Type], result: &Type) -> bool {
        let unit = Type::Prim(Prim::Unit);
        match (operation, inputs, result) {
            (CoreOp::OptOrElse, [fallback, source @ Type::Optional(_)], Type::Optional(_)) => {
                equivalent_type(source, result) && unary_matches(fallback, &unit, result)
            }
            (CoreOp::OptFilter, [predicate, source @ Type::Optional(item)], Type::Optional(_)) => {
                equivalent_type(source, result)
                    && unary_matches(predicate, item, &Type::Prim(Prim::B))
            }
            (CoreOp::OptFold, [absent, present, Type::Optional(item)], _) => {
                unary_matches(absent, &unit, result) && unary_matches(present, item, result)
            }
            (CoreOp::OptBind, [callback, Type::Optional(item)], Type::Optional(_)) => {
                unary_matches(callback, item, result)
            }
            (CoreOp::ResBind, [callback, Type::Result(item, err)], Type::Result(_, out_err)) => {
                equivalent_type(err, out_err) && unary_matches(callback, item, result)
            }
            (CoreOp::ResBimap, [ok, err, Type::Result(a, b)], Type::Result(c, d)) => {
                unary_matches(ok, a, c) && unary_matches(err, b, d)
            }
            (
                CoreOp::OptAp,
                [Type::Optional(callback), Type::Optional(item)],
                Type::Optional(out),
            ) => unary_matches(callback, item, out),
            (
                CoreOp::ResAp,
                [Type::Result(callback, callback_err), Type::Result(item, err)],
                Type::Result(out, out_err),
            ) => {
                equivalent_type(err, out_err)
                    && equivalent_type(callback_err, err)
                    && unary_matches(callback, item, out)
            }
            (
                CoreOp::OptLift2,
                [callback, Type::Optional(first), Type::Optional(right)],
                Type::Optional(out),
            ) => binary_matches(callback, first, right, out),
            (
                CoreOp::ResLift2,
                [callback, Type::Result(first, left_err), Type::Result(right, err)],
                Type::Result(out, out_err),
            ) => {
                equivalent_type(err, out_err)
                    && equivalent_type(left_err, err)
                    && binary_matches(callback, first, right, out)
            }
            _ => false,
        }
    }
}

fn unary_matches(callback: &Type, input: &Type, output: &Type) -> bool {
    matches!(callback, Type::Fun(from, to) if equivalent_type(from, input) && equivalent_type(to, output))
}

fn binary_matches(callback: &Type, first: &Type, second: &Type, output: &Type) -> bool {
    matches!(callback, Type::Fun(from, remaining)
        if equivalent_type(from, first) && unary_matches(remaining, second, output))
}
