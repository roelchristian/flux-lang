//! Verified numerical regions and reference fallback beneath checked HIR.
//! The narrow chain planner remains available when a multi-input DAG declines.
mod dag;
mod execution;
mod ir;
mod lowering;
mod validation;

#[cfg(test)]
mod tests;

use crate::{
    hir::{CoreOp, ExprId, Literal},
    hir_eval::{resources, Eval, R, V},
};

/// Decode the scalar literal subset shared by both planners. Callers must
/// have checked the real domain and keep their own admission requirements.
fn finite_real_literal(literal: &Literal) -> Option<f64> {
    let value: f64 = match literal {
        Literal::Integer(value) => *value as f64,
        Literal::Numeric(text) => text.strip_suffix('r').unwrap_or(text).parse().ok()?,
        _ => return None,
    };
    value.is_finite().then_some(value)
}

/// A speculative failure must replay checked execution, not report a lane error.
pub(in crate::hir_eval) enum Attempt {
    Miss,
    Replay,
    Done(R<V>),
}

#[inline]
pub(in crate::hir_eval) fn try_dag(
    eval: &mut Eval<'_>,
    op: CoreOp,
    root: ExprId,
    env: usize,
) -> Attempt {
    if !resources::optimized() || !dag::can_start(op) {
        return Attempt::Miss;
    }
    let candidate = eval.numerical_metrics.is_some() && dag::static_stage(eval.p, root);
    let attempt = dag::try_eval(eval, root, env);
    if let Some(metrics) = &mut eval.numerical_metrics {
        if candidate {
            metrics.plan_candidates += 1;
        }
        match &attempt {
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
    attempt
}

/// Cheap syntactic guard for the expression dispatcher; not a proof of eligibility.
#[inline]
pub(in crate::hir_eval) fn can_start(op: CoreOp) -> bool {
    ir::Kernel::supports(op)
}

/// Entered after the enclosing evaluator charges and admits the root expression.
pub(in crate::hir_eval) fn try_eval(eval: &mut Eval<'_>, root: ExprId, env: usize) -> Option<R<V>> {
    if !resources::optimized() {
        return None;
    }
    let remaining = usize::from(eval.max_depth.saturating_sub(eval.depth));
    let candidate = lowering::build(eval.p, root, remaining)?;
    let plan = validation::CheckedPlan::validate(eval.p, candidate, remaining)?;
    Some(plan.run(eval, env))
}

/// Inspect checked numerical operations without executing a source program.
pub(crate) fn describe(program: &crate::hir::HirProgram) -> String {
    use crate::hir::{ExprKind, Target};
    use std::fmt::Write;

    const MAX_NODES: usize = 2048;
    let mut report = String::from("Numerical plan (checked HIR; not executed)\n");
    let mut count = 0;
    for (id, node) in program.arena.iter().enumerate() {
        let ExprKind::Call(Target::Builtin(op), operands) = &node.kind else {
            continue;
        };
        let dense_result = node.ty.array_element().is_some();
        let dense_operand = operands
            .iter()
            .any(|&argument| program.node(argument).ty.array_element().is_some());
        if !dense_result && !dense_operand {
            continue;
        }
        if count == MAX_NODES {
            writeln!(report, "… further nodes omitted").unwrap();
            break;
        }
        count += 1;
        let name = crate::builtins::for_operation(*op).map_or("unknown", |entry| entry.canonical);
        let family = if dag::can_start(*op) && dag::static_stage(program, ExprId(id)) {
            if matches!(op, CoreOp::Map | CoreOp::ArrayMap) {
                "candidate: checked callback region; layout, callable and resource admission"
            } else {
                "candidate: packed numerical DAG; dynamic layout and resource admission"
            }
        } else if matches!(
            op,
            CoreOp::Transpose
                | CoreOp::ArrayAxes
                | CoreOp::ArraySection
                | CoreOp::ArrayForm
                | CoreOp::ArrayReshape
        ) {
            "view or construction boundary; layout determined at evaluation"
        } else if matches!(op, CoreOp::ArrayDot | CoreOp::ArrayMatMul) {
            "ordered contraction; packed or generic checked kernel"
        } else {
            "checked HIR boundary: operation or result is outside packed DAG eligibility"
        };
        write!(report, "  %{id} {name}(").unwrap();
        for (index, argument) in operands.iter().enumerate() {
            if index != 0 {
                report.push_str(", ");
            }
            write!(report, "%{}", argument.0).unwrap();
        }
        writeln!(
            report,
            ") -> {} [lift {:?}]\n       {family}",
            node.ty, node.lift_mode
        )
        .unwrap();
    }
    if count == 0 {
        report.push_str("  No direct dense operations.\n");
    }
    report
}
