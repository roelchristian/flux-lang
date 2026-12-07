//! Only an authored zero count can prove that a retained Limit yields no rows.
use super::*;

pub(super) fn is_authored_zero(source: &HirProgram, origin: ExprId, kind: QueryStageKind) -> bool {
    let count = match kind {
        QueryStageKind::Limit => match &source.node(origin).kind {
            ExprKind::Call(Target::Builtin(CoreOp::QueryLimit), args) => match args.as_slice() {
                [count, _] => *count,
                _ => return false,
            },
            _ => return false,
        },
        QueryStageKind::StagedLimit(site) => match &source.node(site.origin).kind {
            ExprKind::Call(Target::Builtin(CoreOp::Apply), args) => match args.as_slice() {
                [_, count] => *count,
                _ => return false,
            },
            _ => return false,
        },
        QueryStageKind::TupleLimit(site) => match &source.node(site.bundle).kind {
            ExprKind::Tuple(items) => match items.as_slice() {
                [count, _] => *count,
                _ => return false,
            },
            _ => return false,
        },
        QueryStageKind::Callback { .. }
        | QueryStageKind::Join(_)
        | QueryStageKind::ClosedUnary { .. }
        | QueryStageKind::Reshape { .. } => return false,
    };

    let node = source.node(count);
    if node.ty != Type::Prim(Prim::N) {
        return false;
    }
    match &node.kind {
        ExprKind::Literal(Literal::Integer(0)) => true,
        ExprKind::Literal(Literal::Numeric(raw)) => {
            raw.strip_suffix('n').unwrap_or(raw).parse::<u64>() == Ok(0)
        }
        _ => false,
    }
}
