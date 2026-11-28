//! Strict, verified multi-input pointwise regions over ready packed arrays.
//! A failed probe never evaluates an expression or commits semantic work.
use super::Attempt;
use crate::{
    hir::{CoreOp, ExprId},
    hir_eval::Eval,
};

mod execute;
mod kernel;
mod layout;
mod proof;

pub(super) fn can_start(op: CoreOp) -> bool {
    kernel::can_start(op)
}

pub(super) fn static_stage(program: &crate::hir::HirProgram, id: ExprId) -> bool {
    matches!(
        kernel::source(program, id),
        Some(kernel::Source::Unary(..) | kernel::Source::Binary(..) | kernel::Source::Reduce(..))
    )
}

pub(super) fn try_eval(eval: &mut Eval<'_>, root: ExprId, env: usize) -> Attempt {
    let ready = |symbol| eval.ready_numeric(env, symbol);
    let Some(candidate) = proof::Candidate::new(eval.p, root, ready) else {
        return Attempt::Miss;
    };
    let Some(checked) = candidate.validate(
        eval.p,
        root,
        eval.fuel.remaining(),
        eval.depth,
        eval.max_depth,
        ready,
    ) else {
        return Attempt::Miss;
    };
    let result = execute::run(&candidate, &checked, eval.p.node(root).span);
    if matches!(result, Attempt::Done(Ok(_))) {
        // The ordinary top-down entries and bottom-up core charges have
        // already been checked in exact source order; only now commit fuel.
        eval.fuel
            .charge(eval.fuel.remaining() - checked.fuel)
            .expect("admitted fuel");
    }
    result
}

#[cfg(test)]
mod tests;
