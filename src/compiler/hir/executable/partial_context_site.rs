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
        let callback_matches =
            |id: ExprId, from: &Type, to: &Type| unary_matches(&source.node(id).ty, from, to);
        let unit = Type::Prim(Prim::Unit);
        let source_ty = &source.node(*call.operands().last()?).ty;
        let result = call.result();
        let valid = match (site.operation, call.operands(), source_ty, result) {
            (CoreOp::OptOrElse, [fallback, _], Type::Optional(_), Type::Optional(_)) => {
                equivalent_type(source_ty, result) && callback_matches(*fallback, &unit, result)
            }
            (CoreOp::OptFilter, [predicate, _], Type::Optional(item), Type::Optional(_)) => {
                equivalent_type(source_ty, result)
                    && callback_matches(*predicate, item, &Type::Prim(Prim::B))
            }
            (CoreOp::OptFold, [absent, present, _], Type::Optional(item), _) => {
                callback_matches(*absent, &unit, result) && callback_matches(*present, item, result)
            }
            (CoreOp::OptBind, [callback, _], Type::Optional(item), Type::Optional(_)) => {
                callback_matches(*callback, item, result)
            }
            (CoreOp::ResBind, [callback, _], Type::Result(item, err), Type::Result(_, out_err)) => {
                equivalent_type(err, out_err) && callback_matches(*callback, item, result)
            }
            (CoreOp::ResBimap, [ok, err, _], Type::Result(a, b), Type::Result(c, d)) => {
                callback_matches(*ok, a, c) && callback_matches(*err, b, d)
            }
            (CoreOp::OptAp, [function, _], Type::Optional(item), Type::Optional(out)) => {
                matches!(&source.node(*function).ty, Type::Optional(callback)
                    if unary_matches(callback, item, out))
            }
            (CoreOp::ResAp, [function, _], Type::Result(item, err), Type::Result(out, out_err)) => {
                equivalent_type(err, out_err)
                    && matches!(&source.node(*function).ty, Type::Result(callback, callback_err)
                        if equivalent_type(callback_err, err) && unary_matches(callback, item, out))
            }
            (CoreOp::OptLift2, [callback, left, _], Type::Optional(right), Type::Optional(out)) => {
                matches!(&source.node(*left).ty, Type::Optional(first)
                    if binary_matches(&source.node(*callback).ty, first, right, out))
            }
            (
                CoreOp::ResLift2,
                [callback, left, _],
                Type::Result(right, err),
                Type::Result(out, out_err),
            ) => {
                equivalent_type(err, out_err)
                    && matches!(&source.node(*left).ty, Type::Result(first, left_err)
                        if equivalent_type(left_err, err)
                            && binary_matches(&source.node(*callback).ty, first, right, out))
            }
            _ => false,
        };
        valid.then_some(site)
    }
}

fn unary_matches(callback: &Type, input: &Type, output: &Type) -> bool {
    matches!(callback, Type::Fun(from, to) if equivalent_type(from, input) && equivalent_type(to, output))
}

fn binary_matches(callback: &Type, first: &Type, second: &Type, output: &Type) -> bool {
    matches!(callback, Type::Fun(from, remaining)
        if equivalent_type(from, first) && unary_matches(remaining, second, output))
}
