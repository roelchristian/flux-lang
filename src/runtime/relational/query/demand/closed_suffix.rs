//! Validate the live unary stage against its exact symbolic prefix. The
//! ordinary cursor owns the callback and result consumer.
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
    summary_closure: Option<crate::hir::ExprId>,
    program: &HirProgram,
) -> Option<&'a Child> {
    let (input, callback, summary_operand) = match stage.source {
        EmptyQueryCallbackSource::RetainedUnary {
            input,
            callback,
            summary,
            ..
        } => (input, callback, summary.map(|(operand, _)| operand)),
        _ => {
            let site =
                checked_closed_query_suffix(ExecutionIr::from_prepared(program), stage.origin)?;
            if site.operation != operation {
                return None;
            }
            (site.input, site.callback, site.summary)
        }
    };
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
    let symbolic = !closed_row(&child.row) || !closed_row(&node.row);
    let same = |authored: &Type, actual: &Type| {
        if symbolic {
            signature_instance_in(Some(program), authored, actual)
                && signature_instance_in(Some(program), actual, authored)
        } else {
            equivalent_type(authored, actual)
        }
    };
    let output_class = if operation == CoreOp::QueryAggregate {
        stage.input_class.aggregate_output()
    } else {
        stage.input_class
    };
    if !live_operation
        || symbolic && stage.input_class == QueryTableClass::Closed
        || stage.output_class != output_class
        || origin.span != node.span
        || !same(origin.ty.query_row()?, &node.row)
        || !same(program.node(input).ty.query_row()?, &child.row)
        || !schema_matches_row_in(program, &node.row, node.schema(), same)
        || !schema_matches_row_in(program, &child.row, child.schema(), same)
    {
        return None;
    }
    let callback_fits = |actual: &Mapper, authored: crate::hir::ExprId| {
        (symbolic || closed_row(&actual.ty))
            && signature_instance_in(Some(program), &program.node(authored).ty, &actual.ty)
    };
    if let Plan::Aggregate(key, reduce, _) = &node.kind {
        use crate::hir_eval::value::Function;

        let (Some(key_expr), Some(summary_expr), Some(key_proof)) =
            (callback, summary_operand, stage.mapper)
        else {
            return None;
        };
        let (V::Fun(summarizer), Some(EmptyQueryMapper::User(body))) = (&reduce.callback, summary)
        else {
            return None;
        };
        let minimum_arity = if symbolic
            && stage.input_class == QueryTableClass::AbsentOptionals
            && summary_closure.is_none()
        {
            2
        } else {
            1
        };
        if !graph::checked_aggregate_in(node, same, symbolic)
            || !callback_fits(key, key_expr)
            || !callback_fits(reduce, summary_expr)
            || !matches_symbolic_mapper(program, key_proof, &key.callback, &key.ty)
            || summarizer.bound.is_some()
            || !matches!(&summarizer.code, Function::User { descriptor, .. } if descriptor.body == body)
            || !checked_user_callback(program, summarizer, &reduce.ty, minimum_arity..=2)
            || summary_closure
                .is_some_and(|inner| curried_summary_bodies(program, reduce) != Some((body, inner)))
        {
            return None;
        }
        return Some(child);
    }
    if summary.is_some() || summary_closure.is_some() || summary_operand.is_some() {
        return None;
    }
    match (
        checked_unary_in(node, same, symbolic)?,
        callback,
        stage.mapper,
    ) {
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

pub(super) fn curried_summary_bodies(
    program: &HirProgram,
    summary: &Mapper,
) -> Option<(crate::hir::ExprId, crate::hir::ExprId)> {
    use crate::hir::ExprKind;
    use crate::hir_eval::value::Function;

    let (V::Fun(factory), Type::Fun(_, residual)) = (&summary.callback, &summary.ty) else {
        return None;
    };
    let (Function::User { descriptor, .. }, Type::Fun(table, output)) =
        (&factory.code, residual.as_ref())
    else {
        return None;
    };
    let origin = program.arena.get(descriptor.body.0)?;
    let ExprKind::Closure { formals, body } = &origin.kind else {
        return None;
    };
    let inner = program.callable_descriptor(*body)?;
    (factory.bound.is_none()
        && descriptor.formals.len() == 1
        && formals.len() == 1
        && inner.formals.as_ref() == formals.as_slice()
        && inner.shape_contract.is_none()
        && equivalent_type(&inner.declared, &origin.ty)
        && matches!(table.as_ref(), Type::Table(_))
        && output.frame_free()
        && signature_instance_in(Some(program), &origin.ty, residual))
    .then_some((descriptor.body, *body))
}
