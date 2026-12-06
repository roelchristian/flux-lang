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
    pub(crate) summary: Option<ExprId>,
}

pub(crate) fn checked_closed_query_suffix(
    ir: ExecutionIr<'_>,
    origin: ExprId,
) -> Option<ClosedQuerySuffixSite> {
    let call = ir.kernel_call(origin)?;
    let operation = call.operation();
    let (input, callback, summary) = match (operation, call.operands()) {
        (CoreOp::QueryDistinct, [input]) => (*input, None, None),
        (CoreOp::QueryAggregate, [callback, summary, input]) => {
            (*input, Some(*callback), Some(*summary))
        }
        (CoreOp::QuerySort, [callback, _, input])
        | (CoreOp::QuerySortAsc | CoreOp::QuerySortDesc | CoreOp::QueryWindow, [callback, input]) => {
            (*input, Some(*callback), None)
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
        CoreOp::QuerySort
        | CoreOp::QuerySortAsc
        | CoreOp::QuerySortDesc
        | CoreOp::QueryAggregate => {
            let Type::Fun(_, key) = &source.node(callback?).ty else {
                return None;
            };
            let class = if operation == CoreOp::QueryAggregate {
                Class::Eq
            } else {
                Class::Ord
            };
            if !validate::closed_capability(source, class, key) {
                return None;
            }
        }
        _ => {}
    }
    Some(ClosedQuerySuffixSite {
        operation,
        input,
        callback,
        summary,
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
    let summary = match site.summary {
        Some(origin) => {
            let (_, mapper @ EmptyQueryMapper::User(_)) =
                checked_mapper_arity(ir.program(), bindings, origin, 2)?
            else {
                return None;
            };
            Some(mapper)
        }
        None => None,
    };
    Some(QueryStage {
        input: site.input,
        kind: QueryStageKind::ClosedUnary {
            operation: site.operation,
            mapper,
            summary,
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
                .find(|(_, stage)| {
                    matches!(stage.source, EmptyQueryCallbackSource::ClosedUnary {
                        operation: actual,
                        summary: None,
                    } if actual == operation)
                })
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
                source: EmptyQueryCallbackSource::ClosedUnary {
                    operation: CoreOp::QuerySort,
                    summary: None,
                },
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

    #[test]
    fn aggregate_rechecks_the_key_and_summary_as_distinct_callbacks() {
        let syntax = crate::parser::parse(
            r#"<< df
<< query
input(unit:()):#.{hole:?~a,id:z} := #[.{hole := ?0, id := 1z}]
project(row:.{hole:?~a,id:z}):.{id:z} := .{id := .id row}
key(row:.{id:z}):z := .id row
summary(group_key:z, group:#.{id:z}):.{key:z,members:n} :=
    .{key := group_key, members := # group}
!^ =>
    plan := query.select &project (query.from (input ()))
    ! print (query.run (query.aggregate &key &summary plan))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified aggregate stage");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let (slot, stage) = image
            .empty_query_callbacks
            .iter()
            .copied()
            .enumerate()
            .find(|(_, stage)| {
                matches!(
                    stage.source,
                    EmptyQueryCallbackSource::ClosedUnary {
                        operation: CoreOp::QueryAggregate,
                        summary: Some(_),
                    }
                )
            })
            .unwrap();
        assert!(stage.mapper.is_some());
        for summary in [None, stage.mapper] {
            image.empty_query_callbacks[slot].source = EmptyQueryCallbackSource::ClosedUnary {
                operation: CoreOp::QueryAggregate,
                summary,
            };
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
    }
}
