//! Validate the live closed stage without reopening the symbolic prefix as a
//! fully concrete graph. Execution uses the ordinary unary cursor.
use super::*;
use crate::hir::{
    executable::{checked_closed_query_suffix, signature_instance_in, EmptyQueryMapper},
    ExecutionIr, HirProgram,
};

pub(super) fn check<'a>(
    node: &'a Query,
    stage: EmptyQueryCallbackStage,
    operation: CoreOp,
    summary: Option<EmptyQueryMapper>,
    program: &HirProgram,
) -> Option<&'a Child> {
    let site = checked_closed_query_suffix(ExecutionIr::from_prepared(program), stage.origin)?;
    let origin = program.node(stage.origin);
    let [Some(child), None] = node.kind.children() else {
        return None;
    };
    let live_operation = matches!(
        (&node.kind, operation),
        (Plan::Sort(_, _, _), CoreOp::QuerySort)
            | (Plan::Sort(_, false, _), CoreOp::QuerySortAsc)
            | (Plan::Sort(_, true, _), CoreOp::QuerySortDesc)
            | (Plan::Distinct(_), CoreOp::QueryDistinct)
            | (Plan::Aggregate(..), CoreOp::QueryAggregate)
            | (Plan::Window(..), CoreOp::QueryWindow)
    );
    if !live_operation
        || operation != site.operation
        || stage.input_class == QueryTableClass::AbsentOptionals
        || stage.output_class != stage.input_class
        || origin.span != node.span
        || !closed_row(&node.row)
        || !closed_row(&child.row)
        || !equivalent_type(origin.ty.query_row()?, &node.row)
        || !equivalent_type(program.node(site.input).ty.query_row()?, &child.row)
        || !schema_matches_row(program, &node.row, node.schema())
        || !schema_matches_row(program, &child.row, child.schema())
    {
        return None;
    }
    let callback_fits = |actual: &Mapper, authored: crate::hir::ExprId| {
        closed_row(&actual.ty)
            && signature_instance_in(Some(program), &program.node(authored).ty, &actual.ty)
    };
    if let Plan::Aggregate(key, reduce, _) = &node.kind {
        use crate::hir_eval::value::Function;

        let (Some(key_expr), Some(summary_expr), Some(key_proof)) =
            (site.callback, site.summary, stage.mapper)
        else {
            return None;
        };
        let (V::Fun(summarizer), Some(EmptyQueryMapper::User(body))) = (&reduce.callback, summary)
        else {
            return None;
        };
        if !graph::checked_aggregate(node)
            || !callback_fits(key, key_expr)
            || !callback_fits(reduce, summary_expr)
            || !matches_symbolic_mapper(program, key_proof, &key.callback, &key.ty)
            || summarizer.bound.is_some()
            || !matches!(&summarizer.code, Function::User { descriptor, .. } if descriptor.body == body)
            || !checked_user_callback(program, summarizer, &reduce.ty, 1..=2)
        {
            return None;
        }
        return Some(child);
    }
    if summary.is_some() || site.summary.is_some() {
        return None;
    }
    match (checked_unary(node)?, site.callback, stage.mapper) {
        (None, None, None) => Some(child),
        (Some(actual), Some(authored), Some(mapper))
            if callback_fits(actual, authored)
                && matches_symbolic_mapper(program, mapper, &actual.callback, &actual.ty) =>
        {
            Some(child)
        }
        _ => None,
    }
}
