//! A live symbolic row may be passed to a predicate that only projects closed fields.
use super::*;
use crate::{
    hir::{ExprNode, TableSchema},
    resolve::SymbolId,
};

pub(super) fn checked_predicate(source: &HirProgram, mapper: EmptyQueryMapper) -> bool {
    let EmptyQueryMapper::User(body) = mapper else {
        return false;
    };
    let Some(descriptor) = source.callable_descriptor(body) else {
        return false;
    };
    let ([formal], Type::Fun(row, output)) = (descriptor.formals.as_ref(), &descriptor.declared)
    else {
        return false;
    };
    if **output != Type::Prim(Prim::B)
        || source.node(body).ty != Type::Prim(Prim::B)
        || descriptor.open_rows
        || descriptor.shape_contract.is_some()
        || !matches!(row.as_ref(), Type::Record(_) | Type::Tuple(_))
    {
        return false;
    }
    let mut pending = vec![body];
    while let Some(origin) = pending.pop() {
        let node = source.node(origin);
        if let ExprKind::Call(Target::Projection(field), operands) = &node.kind {
            if reads_closed_field(source, *formal, row, field, operands, node) {
                continue;
            }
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

fn closed(ty: &Type) -> bool {
    ty.find_map(Type::variable_id).is_none()
}

fn reads_closed_field(
    source: &HirProgram,
    formal: SymbolId,
    row: &Type,
    field: &str,
    operands: &[ExprId],
    projection: &ExprNode,
) -> bool {
    let &[operand] = operands else {
        return false;
    };
    let read = source.node(operand);
    if !matches!(read.kind, ExprKind::Load(symbol) if symbol == formal)
        || !equivalent_type(&read.ty, row)
        || !closed(&projection.ty)
        || projection.lift_mode.is_some()
        || projection.table_schema.is_some()
    {
        return false;
    }
    let selected = match row {
        Type::Record(row) => row
            .fields
            .iter()
            .find(|(name, _)| name == field)
            .map(|(_, ty)| ty),
        Type::Tuple(items) => field
            .parse::<usize>()
            .ok()
            .and_then(|position| position.checked_sub(1))
            .and_then(|slot| items.get(slot)),
        _ => None,
    };
    selected.is_some_and(|ty| equivalent_type(ty, &projection.ty))
        && projection.callee_type.as_ref().is_none_or(|signature| {
            matches!(signature, Type::Fun(input, output)
                if equivalent_type(input.as_ref(), row)
                    && equivalent_type(output.as_ref(), &projection.ty))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_predicate_requires_closed_selected_fields() {
        for (body, admissible) in [("> (.id row) 1z", true), ("?+ (.value row)", false)] {
            let syntax =
                crate::parser::parse(&format!("test(row:.{{value:?~a,id:z}}):b := {body}\n"))
                    .unwrap();
            let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let source = ready.hir();
            let predicate = &source.groups[0][0];
            assert_eq!(
                checked_predicate(source, EmptyQueryMapper::User(predicate.body)),
                admissible
            );
        }
    }
}
