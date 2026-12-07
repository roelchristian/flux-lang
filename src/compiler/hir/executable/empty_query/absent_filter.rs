//! Exact row callbacks over certified absent payloads.
use super::*;
use crate::{hir::TableSchema, resolve::SymbolId};

pub(super) fn checked_live_mapper(
    source: &HirProgram,
    operation: CoreOp,
    mapper: EmptyQueryMapper,
) -> bool {
    let relational_key = matches!(
        operation,
        CoreOp::QuerySort
            | CoreOp::QuerySortAsc
            | CoreOp::QuerySortDesc
            | CoreOp::QueryJoin
            | CoreOp::QueryLeft
            | CoreOp::QuerySemi
            | CoreOp::QueryAnti
            | CoreOp::QueryAggregate
    );
    let body = match mapper {
        EmptyQueryMapper::User(body) => body,
        EmptyQueryMapper::Projection(reference) => {
            return matches!(&source.node(reference).ty, Type::Fun(_, output)
                    if operation == CoreOp::QuerySelect && closed_output_row(source, output)
                        || relational_key && closed(output))
                && map_site::leaf_reference(source, reference, true, None, None);
        }
    };
    let Some(descriptor) = source.callable_descriptor(body) else {
        return false;
    };
    let ([formal], Type::Fun(row, output)) = (descriptor.formals.as_ref(), &descriptor.declared)
    else {
        return false;
    };
    let has_checked_result = match operation {
        CoreOp::QueryFilter => **output == Type::Prim(Prim::B),
        CoreOp::QuerySelect => closed_output_row(source, output),
        _ => relational_key && closed(output),
    };
    if !has_checked_result
        || !equivalent_type(&source.node(body).ty, output)
        || descriptor.open_rows
        || descriptor.shape_contract.is_some()
        || !matches!(row.as_ref(), Type::Record(_) | Type::Tuple(_))
    {
        return false;
    }
    let mut pending = vec![body];
    while let Some(origin) = pending.pop() {
        let node = source.node(origin);
        if checked_optional_tag(source, origin, *formal, row) {
            continue;
        }
        if closed(&node.ty) && reads_checked_projection(source, *formal, row, origin) {
            continue;
        }
        if !closed(&node.ty)
            || node.callee_type.as_ref().is_some_and(|ty| !closed(ty))
            || node
                .table_schema
                .as_deref()
                .is_some_and(|layout| match layout {
                    TableSchema::Named(fields) => fields.iter().any(|(_, ty)| !closed(ty)),
                    TableSchema::Positional(fields) => fields.iter().any(|ty| !closed(ty)),
                })
        {
            return false;
        }
        match &node.kind {
            ExprKind::Literal(_) | ExprKind::Load(_) => {}
            ExprKind::Tuple(items) if operation == CoreOp::QuerySelect || relational_key => {
                pending.extend(items)
            }
            ExprKind::Record(fields) if operation == CoreOp::QuerySelect || relational_key => {
                pending.extend(fields.iter().map(|(_, value)| *value));
            }
            ExprKind::Call(target, operands) => {
                if matches!(target, Target::Contextual(..) | Target::OrderedContext(..)) {
                    return false;
                }
                pending.extend(operands);
            }
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                pending.push(*otherwise);
                for (condition, result) in branches {
                    pending.extend([*condition, *result]);
                }
            }
            ExprKind::Block {
                steps,
                tail,
                suspended: false,
            } => {
                pending.extend(tail);
                for step in steps {
                    match step {
                        Step::Define(def)
                            if def.formals.is_empty()
                                && def.scheme.vars.is_empty()
                                && def.scheme.constraints.is_empty()
                                && closed(&def.scheme.ty) =>
                        {
                            pending.push(def.body)
                        }
                        Step::Evaluate { body, .. } => pending.push(*body),
                        _ => return false,
                    }
                }
            }
            _ => return false,
        }
    }
    true
}

fn closed_output_row(source: &HirProgram, ty: &Type) -> bool {
    if ty.nominal_parts().is_some() {
        return signed_join::closed_query_row(source, &Type::query(ty.clone())).is_some();
    }
    table_row_type(ty) && closed(ty)
}

fn closed(ty: &Type) -> bool {
    ty.find_map(Type::variable_id).is_none()
}

fn checked_optional_tag(source: &HirProgram, origin: ExprId, formal: SymbolId, row: &Type) -> bool {
    let ir = ExecutionIr::from_prepared(source);
    let Some(call) = ir.kernel_call(origin) else {
        return false;
    };
    let [field] = call.operands() else {
        return false;
    };
    if call.operation() != CoreOp::Has
        || crate::hir::NativeKernelSite::admit_generic_value_transport(ir, origin).is_none()
    {
        return false;
    }
    matches!(&source.node(*field).ty, Type::Optional(item) if !closed(item))
        && reads_checked_projection(source, formal, row, *field)
}

fn reads_checked_projection(
    source: &HirProgram,
    formal: SymbolId,
    row: &Type,
    mut origin: ExprId,
) -> bool {
    loop {
        let projection = source.node(origin);
        let ExprKind::Call(Target::Projection(field), operands) = &projection.kind else {
            return false;
        };
        let &[operand] = operands.as_slice() else {
            return false;
        };
        let read = source.node(operand);
        if projection.lift_mode.is_some()
            || projection.table_schema.is_some()
            || !projection.callee_type.as_ref().is_none_or(|signature| {
                matches!(signature, Type::Fun(input, output)
                    if equivalent_type(input, &read.ty)
                        && equivalent_type(output, &projection.ty))
            })
        {
            return false;
        }
        let selected = match &read.ty {
            Type::Record(row) if row.tail.is_none() => row
                .fields
                .iter()
                .find(|(name, _)| name == field.as_ref())
                .map(|(_, ty)| ty),
            Type::Tuple(items) => field
                .parse::<usize>()
                .ok()
                .and_then(|position| position.checked_sub(1))
                .and_then(|slot| items.get(slot)),
            _ => None,
        };
        if !selected.is_some_and(|ty| equivalent_type(ty, &projection.ty)) {
            return false;
        }
        if let ExprKind::Load(symbol) = read.kind {
            return symbol == formal && equivalent_type(&read.ty, row);
        }
        origin = operand;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_mappers_can_observe_closed_fields_and_symbolic_optional_tags() {
        for (operation, output, body, admissible) in [
            (CoreOp::QueryFilter, "b", "> (.id row) 1z", true),
            (CoreOp::QueryFilter, "b", "?+ (.value row)", true),
            (CoreOp::QueryFilter, "b", "?+ (?1 (?! (.value row)))", false),
            (CoreOp::QuerySelect, ".{id:z}", ".{id := .id row}", true),
            (
                CoreOp::QuerySelect,
                "(z,b)",
                "(.id row, ?+ (.value row))",
                true,
            ),
            (
                CoreOp::QuerySelect,
                ".{value:?~a}",
                ".{value := .value row}",
                false,
            ),
        ] {
            let syntax = crate::parser::parse(&format!(
                "test(row:.{{value:?~a,id:z}}):{output} := {body}\n"
            ))
            .unwrap();
            let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let source = ready.hir();
            let predicate = &source.groups[0][0];
            assert_eq!(
                checked_live_mapper(source, operation, EmptyQueryMapper::User(predicate.body)),
                admissible
            );
        }
    }
}
