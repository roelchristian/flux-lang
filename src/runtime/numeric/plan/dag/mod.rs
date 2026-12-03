//! Strict, verified pointwise regions over ready arrays or one evaluated input.
//! Ready speculation commits only on success; a staged input is never replayed.
use super::Attempt;
use crate::{
    hir::{CoreOp, ExprId, ExprKind, LiftMode, Target},
    hir_eval::{resources, Eval, V},
};

mod execute;
mod kernel;
mod layout;
mod proof;
mod skeleton;
mod staged;

pub(super) use skeleton::describe_pure;

pub(super) fn can_start(op: CoreOp) -> bool {
    kernel::can_start(op)
}

pub(super) fn static_staged_prefix(program: &crate::hir::HirProgram, id: ExprId) -> bool {
    staged::has_prefix(program, id)
}

pub(super) fn static_stage(program: &crate::hir::HirProgram, id: ExprId) -> bool {
    matches!(
        kernel::source(program, id),
        Some(
            kernel::Source::Unary(..)
                | kernel::Source::Binary(..)
                | kernel::Source::Map(..)
                | kernel::Source::Reduce(..)
        )
    )
}

/// Root expression entry was charged by the evaluator. Both schedules use
/// the same checked numerical instructions and packed output backend.
pub(in crate::hir_eval) fn try_eval(
    eval: &mut Eval<'_>,
    op: CoreOp,
    root: ExprId,
    env: usize,
    allow_ready: bool,
) -> Attempt {
    if !resources::optimized() || !can_start(op) {
        return Attempt::Miss;
    }
    if allow_ready {
        let result = measured_ready(eval, root, env);
        if !matches!(result, Attempt::Miss) {
            return result;
        }
    }
    if eval.p.node(root).lift_mode == Some(LiftMode::LeftArray) {
        // A committed input remains eligible when ready speculation is
        // suppressed for an ordinary replay. Length follows expression depth,
        // not the ready engine's fixed tile-slot limit.
        let remaining = usize::from(eval.max_depth.saturating_sub(eval.depth));
        if let Some(region) = staged::Region::admit(eval.p, root, remaining) {
            return Attempt::Done(region.run(eval, env));
        }
    }
    Attempt::Miss
}

/// The VM has charged its verified root entry. This seam only tries ready
/// values: it never evaluates a staged input or enters the reference driver.
/// A miss or tentative fault leaves the verified ordinary instructions live.
pub(in crate::hir_eval) fn try_vm_ready(eval: &mut Eval<'_>, root: ExprId, env: usize) -> Attempt {
    if resources::optimized() {
        measured_ready(eval, root, env)
    } else {
        Attempt::Miss
    }
}

fn measured_ready(eval: &mut Eval<'_>, root: ExprId, env: usize) -> Attempt {
    let candidate = eval.numerical_metrics.is_some() && static_stage(eval.p, root);
    let result = try_ready(eval, root, env);
    if let Some(metrics) = &mut eval.numerical_metrics {
        if candidate {
            metrics.plan_candidates += 1;
        }
        match &result {
            Attempt::Done(Ok(value)) => {
                metrics.plan_fused += 1;
                if let V::Dense(result) = value {
                    metrics.fused_output_cells =
                        metrics.fused_output_cells.saturating_add(result.len());
                }
            }
            Attempt::Replay => metrics.plan_replayed += 1,
            Attempt::Done(Err(_)) | Attempt::Miss => {}
        }
    }
    result
}

fn try_ready(eval: &mut Eval<'_>, root: ExprId, env: usize) -> Attempt {
    if let ExprKind::Call(Target::Builtin(CoreOp::Map | CoreOp::ArrayMap), args) =
        &eval.p.node(root).kind
    {
        // A map alone cannot fuse. In particular, keep a common ready-input
        // map out of planner construction before specializing its callback.
        let Some(input) = args.get(1) else {
            return Attempt::Miss;
        };
        if !matches!(
            eval.p.node(*input).kind,
            ExprKind::Call(Target::Builtin(_), _)
        ) {
            return Attempt::Miss;
        }
    }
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
    // Native stack safety is physical, rather than a logical unit that a
    // fused plan may assume away. Keep regions with callbacks away from
    // the bridge limit, and only probe them near the entry expression.
    if checked.callbacks && !eval.native_leaf_headroom() {
        return Attempt::Miss;
    }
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
