//! Exact relational suffixes retain the authored callback and the input's row
//! guarantee. Symbolic payloads may remain absent when a stage cannot read them.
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
    let checked = checked_operands(ir.program(), origin, call.operation(), call.operands())?;
    NativeKernelSite::admit_deferred_constructor(ir, origin)
        .or_else(|| NativeKernelSite::admit_typed_deferred(ir, origin, Default::default()))?;
    let inputs: Vec<_> = call
        .operands()
        .iter()
        .map(|arg| &ir.program().node(*arg).ty)
        .collect();
    validate::deferred_signature(Some(ir.program()), call.operation(), &inputs, call.result())
        .then_some(checked)
}

pub(super) fn checked_operands(
    source: &HirProgram,
    origin: ExprId,
    operation: CoreOp,
    operands: &[ExprId],
) -> Option<ClosedQuerySuffixSite> {
    let (input, callback, summary) = match (operation, operands) {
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
    let input_row = source.node(input).ty.query_row()?;
    let node = source.node(origin);
    if !fixed_query_in(source, &source.node(input).ty) || !fixed_query_in(source, &node.ty) {
        return None;
    }
    let expected = source.instance_schema(&node.ty)?;
    if node.table_schema.as_ref() != Some(&expected) {
        return None;
    }
    match operation {
        CoreOp::QueryDistinct
            if input_row.find_map(Type::variable_id).is_none()
                && !validate::closed_capability(source, Class::Eq, input_row) =>
        {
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
                Class::Hash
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
    scopes: &evidence_scope::EvidenceScopes,
    origin: ExprId,
    closed: &mut Option<Vec<bool>>,
) -> Option<QueryStage> {
    let site = checked_closed_query_suffix(ir, origin)?;
    stage_for_site(ir, bindings, scopes, origin, closed, site)
}

pub(super) fn stage_for_site(
    ir: ExecutionIr<'_>,
    bindings: &captura::CapturaBindings,
    scopes: &evidence_scope::EvidenceScopes,
    origin: ExprId,
    closed: &mut Option<Vec<bool>>,
    site: ClosedQuerySuffixSite,
) -> Option<QueryStage> {
    let source = ir.program();
    let row = source.node(site.input).ty.query_row()?;
    let capture = |operand: ExprId, reference| {
        source
            .node(operand)
            .ty
            .find_map(Type::variable_id)
            .is_some()
            .then_some((operand, reference))
    };
    let (reference, mapper) = match site.callback {
        Some(operand) => {
            let (reference, mapper) = checked_mapper(source, bindings, operand)?;
            (capture(operand, reference), Some(mapper))
        }
        None => (None, None),
    };
    let (summary_reference, summary) = match site.summary {
        Some(operand) => {
            let (reference, mapper @ EmptyQueryMapper::User(_)) =
                checked_mapper_arity(source, bindings, operand, 2)?
            else {
                return None;
            };
            (capture(operand, reference), Some(mapper))
        }
        None => (None, None),
    };
    let mut summary_closure = None;
    let accepts_absent = match site.operation {
        CoreOp::QueryDistinct => equality_with_absent_payloads(source, row),
        CoreOp::QuerySort | CoreOp::QuerySortAsc | CoreOp::QuerySortDesc => {
            row.find_map(Type::variable_id).is_none()
                || absent_filter::checked_live_mapper(source, site.operation, mapper?)
        }
        CoreOp::QueryWindow if row.find_map(Type::variable_id).is_some() => {
            let EmptyQueryMapper::User(body) = mapper? else {
                return None;
            };
            // Window runs on empty tables as well. Only exact whole-table
            // reads can observe this formal, and its score has a closed type.
            if !closed.get_or_insert_with(|| scopes.closed_table_regions(source))[body.0] {
                return None;
            }
            true
        }
        CoreOp::QueryWindow => true,
        CoreOp::QueryAggregate if row.find_map(Type::variable_id).is_some() => {
            let EmptyQueryMapper::User(body) = summary? else {
                return None;
            };
            absent_filter::checked_live_mapper(source, site.operation, mapper?)
                && match source.callable_descriptor(body)?.formals.len() {
                    2 => closed.get_or_insert_with(|| scopes.closed_table_regions(source))[body.0],
                    1 => {
                        summary_closure = scopes.curried_table_summary(body);
                        summary_closure.is_some()
                    }
                    _ => false,
                }
        }
        CoreOp::QueryAggregate => true,
        _ => return None,
    };
    let checked_result: &Type = match site.operation {
        CoreOp::QueryWindow => {
            let Type::Fun(_, output) = &source.node(site.callback?).ty else {
                return None;
            };
            output
        }
        CoreOp::QueryAggregate => source.node(origin).ty.query_row()?,
        _ => row,
    };
    if matches!(site.operation, CoreOp::QueryAggregate | CoreOp::QueryWindow)
        && (checked_result.find_map(Type::variable_id).is_some()
            || checked_result
                .find_map(Type::constructor_variable_id)
                .is_some())
    {
        return None;
    }
    Some(QueryStage {
        input: site.input,
        kind: QueryStageKind::ClosedUnary {
            operation: site.operation,
            mapper,
            references: [reference, summary_reference],
            accepts_absent,
            summary,
            summary_closure,
        },
    })
}

fn equality_with_absent_payloads(source: &HirProgram, ty: &Type) -> bool {
    if ty.find_map(Type::variable_id).is_none() {
        return validate::closed_capability(source, Class::Eq, ty);
    }
    match ty {
        // The physical absence check excludes any reached unresolved value.
        Type::Var(_) => true,
        Type::Optional(item) => match item.as_ref() {
            Type::Optional(_) | Type::Tuple(_) | Type::Record(_) => {
                equality_with_absent_payloads(source, item)
            }
            // An opaque unresolved leaf can only be carried by an absent
            // Optional. A present payload needs a checked structural shape.
            _ => true,
        },
        Type::Tuple(fields) => fields
            .iter()
            .all(|ty| equality_with_absent_payloads(source, ty)),
        Type::Record(row) if row.tail.is_none() => row
            .fields
            .iter()
            .all(|(_, ty)| equality_with_absent_payloads(source, ty)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curried_aggregate_requires_its_exact_returned_closure() {
        let syntax = crate::parser::parse(
            r#"<< df
<< query
make(unit:()):#.{id:z,ghost:?~a} := #[.{id := 3z, ghost := ?0}]
key(row:.{id:z,ghost:?~a}):z := .id row
summary(group_key:z):(#.{id:z,ghost:?~a} -> .{id:z,count:n}) :=
    \ rows -> .{id := group_key, count := # rows}
!^ =>
    ! print (query.run (query.aggregate &key &summary (query.from (make ()))))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified curried summary");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let (slot, factory, closure) = image
            .empty_query_callbacks
            .iter()
            .enumerate()
            .find_map(|(slot, stage)| match stage.source {
                EmptyQueryCallbackSource::ClosedUnary {
                    operation: CoreOp::QueryAggregate,
                    summary: Some(EmptyQueryMapper::User(factory)),
                    summary_closure: Some(closure),
                } => Some((slot, factory, closure)),
                _ => None,
            })
            .unwrap();
        assert!(
            matches!(ir.program().node(factory).kind, ExprKind::Closure { body, .. } if body == closure)
        );
        for summary_closure in [None, Some(factory)] {
            image.empty_query_callbacks[slot].source = EmptyQueryCallbackSource::ClosedUnary {
                operation: CoreOp::QueryAggregate,
                summary: Some(EmptyQueryMapper::User(factory)),
                summary_closure,
            };
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
    }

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
                        summary_closure: None,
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
                    summary_closure: None,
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
                        summary_closure: None,
                    }
                )
            })
            .unwrap();
        assert!(stage.mapper.is_some());
        for summary in [None, stage.mapper] {
            image.empty_query_callbacks[slot].source = EmptyQueryCallbackSource::ClosedUnary {
                operation: CoreOp::QueryAggregate,
                summary,
                summary_closure: None,
            };
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
    }
}
