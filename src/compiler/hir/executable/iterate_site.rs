//! Source proof for counted application of a checked unary transition.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct IterateSite {
    pub(crate) origin: ExprId,
}

impl IterateSite {
    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(origin)?;
        let &[count, callback, seed] = call.operands() else {
            return None;
        };
        let inputs = [count, callback, seed].map(|id| &source.node(id).ty);
        (call.operation() == CoreOp::Iterate
            && call.lift().is_none()
            && source.node(origin).callee_type.is_none()
            && *call.result() != Type::Never
            && call.source_operation_matches(ir)
            && super::super::validate::contextual_signature(
                CoreOp::Iterate,
                &inputs,
                call.result(),
                call.span(),
            )
            .is_ok())
        .then_some(Self { origin })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counted_iteration_rejects_a_forged_count_and_transition() {
        let syntax =
            crate::parser::parse("step(x:z):z := + x 1z\na := @ (@** 2n &step) 1z\n").unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let site = (0..source.arena.len())
            .find_map(|index| IterateSite::admit(source, ExprId(index)))
            .unwrap();
        let ExprKind::Call(_, args) = &source.node(site.origin).kind else {
            unreachable!()
        };
        for index in [0, 1] {
            let mut forged = source.clone();
            forged.arena[args[index].0].ty = Type::Prim(Prim::S);
            assert!(IterateSite::admit(&forged, site.origin).is_none());
        }
    }
}
