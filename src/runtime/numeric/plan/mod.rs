//! Verified numerical regions and reference fallback beneath checked HIR.
mod dag;

pub(in crate::hir_eval) use dag::{try_eval, try_vm_ready};

use crate::{
    hir::Literal,
    hir_eval::{R, V},
};

/// Decode checked real scalar literals. Callers must establish the domain
/// and the applicable schedule's admission requirements.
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

/// Inspect checked numerical operations without executing a source program.
pub(crate) fn describe(ir: crate::hir::ExecutionIr<'_>) -> String {
    use crate::hir::{CoreOp, ExprId, ExprKind, Target};
    use std::fmt::Write;

    const MAX_NODES: usize = 2048;
    let program = ir.program();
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
        let family = if dag::static_staged_prefix(program, ExprId(id)) {
            "candidate: staged single-input region; depth, evaluated layout and resource admission"
        } else if dag::can_start(*op) && dag::static_stage(program, ExprId(id)) {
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
        if let Some((occurrences, operands)) = dag::describe_pure(ir, ExprId(id)) {
            writeln!(
                report,
                "       verified pure occurrence tape: {occurrences} nodes, {operands} operand links (inspection only)"
            )
            .unwrap();
        }
    }
    if count == 0 {
        report.push_str("  No direct dense operations.\n");
    }
    report
}
