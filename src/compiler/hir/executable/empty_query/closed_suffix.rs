//! Closed relational stages may consume a verified symbolic plan only once
//! the input has a concrete row layout. Retain the exact authored callback.
use super::*;
use crate::{
    hir::{validate, NativeKernelSite},
    types::Class,
};

pub(crate) struct ClosedQuerySuffixSite {
    pub(crate) operation: CoreOp,
    pub(crate) input: ExprId,
    pub(crate) callback: Option<ExprId>,
}

pub(crate) fn checked_closed_query_suffix(
    ir: ExecutionIr<'_>,
    origin: ExprId,
) -> Option<ClosedQuerySuffixSite> {
    let call = ir.kernel_call(origin)?;
    let operation = call.operation();
    let (input, callback) = match (operation, call.operands()) {
        (CoreOp::QueryDistinct, [input]) => (*input, None),
        (CoreOp::QuerySort, [callback, _, input])
        | (CoreOp::QuerySortAsc | CoreOp::QuerySortDesc | CoreOp::QueryWindow, [callback, input]) => {
            (*input, Some(*callback))
        }
        _ => return None,
    };
    let source = ir.program();
    let input_row = source.node(input).ty.query_row()?;
    if !fixed_query(&source.node(input).ty) || !fixed_query(call.result()) {
        return None;
    }
    NativeKernelSite::admit_deferred_constructor(ir, origin)?;
    let expected = source.instance_schema(call.result())?;
    let inputs: Vec<_> = call
        .operands()
        .iter()
        .map(|arg| &source.node(*arg).ty)
        .collect();
    if call.schema() != Some(&expected)
        || !validate::deferred_signature(Some(source), operation, &inputs, call.result())
    {
        return None;
    }
    match operation {
        CoreOp::QueryDistinct if !validate::closed_capability(source, Class::Eq, input_row) => {
            return None;
        }
        CoreOp::QuerySort | CoreOp::QuerySortAsc | CoreOp::QuerySortDesc => {
            let Type::Fun(_, key) = &source.node(callback?).ty else {
                return None;
            };
            if !validate::closed_capability(source, Class::Ord, key) {
                return None;
            }
        }
        _ => {}
    }
    Some(ClosedQuerySuffixSite {
        operation,
        input,
        callback,
    })
}

pub(super) fn stage(
    ir: ExecutionIr<'_>,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<QueryStage> {
    let site = checked_closed_query_suffix(ir, origin)?;
    let mapper = match site.callback {
        Some(callback) => Some(checked_mapper(ir.program(), bindings, callback)?.1),
        None => None,
    };
    Some(QueryStage {
        input: site.input,
        kind: QueryStageKind::ClosedUnary {
            operation: site.operation,
            mapper,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_suffix_checks_each_authored_stage_and_mapper() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../../tests/fixtures/consummatio/symbolic-query-closed-window-length-fault.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified closed suffix");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let stage = |operation| {
            image
                .empty_query_callbacks
                .iter()
                .copied()
                .enumerate()
                .find(|(_, stage)| stage.source == EmptyQueryCallbackSource::ClosedUnary(operation))
                .unwrap()
        };
        let (_, sort) = stage(CoreOp::QuerySort);
        let (distinct_slot, distinct) = stage(CoreOp::QueryDistinct);
        let (window_slot, window) = stage(CoreOp::QueryWindow);
        assert!(sort.mapper.is_some());
        assert!(distinct.mapper.is_none());
        assert!(window.mapper.is_some());
        assert_eq!(distinct.previous, Some(sort.origin));
        assert_eq!(window.previous, Some(distinct.origin));
        assert_eq!(window.input_class, QueryTableClass::Closed);
        assert_eq!(window.output_class, QueryTableClass::Closed);

        for forged in [
            EmptyQueryCallbackStage {
                source: EmptyQueryCallbackSource::ClosedUnary(CoreOp::QuerySort),
                ..window
            },
            EmptyQueryCallbackStage {
                mapper: None,
                ..window
            },
            EmptyQueryCallbackStage {
                mapper: sort.mapper,
                ..window
            },
            EmptyQueryCallbackStage {
                previous: Some(sort.origin),
                ..window
            },
            EmptyQueryCallbackStage {
                input_class: QueryTableClass::AbsentOptionals,
                ..window
            },
            EmptyQueryCallbackStage {
                output_class: QueryTableClass::Empty,
                ..window
            },
        ] {
            image.empty_query_callbacks[window_slot] = forged;
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
        image.empty_query_callbacks[window_slot] = window;
        image.empty_query_callbacks[distinct_slot].mapper = sort.mapper;
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        image.empty_query_callbacks[distinct_slot] = distinct;
        verify::module_with_seeded_choices(ir, &image).unwrap();
    }
}
