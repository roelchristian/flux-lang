//! Typed source proof for Optional and Result operations with one selected call.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PartialContextSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
}

impl PartialContextSite {
    pub(crate) fn arity(self) -> usize {
        match self.operation {
            CoreOp::OptFold | CoreOp::ResBimap => 3,
            _ => 2,
        }
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let site = Self {
            origin,
            operation: call.operation(),
        };
        if call.operands().len() != site.arity()
            || call.lift().is_some()
            || source.node(origin).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let callback_matches = |id: ExprId, from: &Type, to: &Type| {
            matches!(&source.node(id).ty, Type::Fun(input, output)
                if equivalent_type(input, from) && equivalent_type(output, to))
        };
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
            _ => false,
        };
        valid.then_some(site)
    }
}
