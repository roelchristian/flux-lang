//! Reconstruct an authored whole-table return and the table guarantee it
//! retains from the checked input or from its own producer.
use super::*;
use crate::hir::executable::table_operand::TableOperandProof;
use crate::hir::kernel_call::tabular_transport::TableMaterializer;

#[derive(Clone, Copy)]
pub(super) enum ReshapeResult {
    Input,
    Produced(QueryTableClass),
}

impl ReshapeResult {
    pub(super) fn output(self, input: QueryTableClass) -> QueryTableClass {
        match self {
            Self::Input => input,
            Self::Produced(output) => output,
        }
    }
}

pub(super) fn stage(
    ir: ExecutionIr<'_>,
    bindings: &captura::CapturaBindings,
    scopes: &evidence_scope::EvidenceScopes,
    origin: ExprId,
    closed: &mut Option<Vec<bool>>,
) -> Option<QueryStage> {
    let (callback, input) = signature(ir, origin)?;
    stage_for_operands(ir, bindings, scopes, closed, callback, input)
}

pub(super) fn stage_for_operands(
    ir: ExecutionIr<'_>,
    bindings: &captura::CapturaBindings,
    scopes: &evidence_scope::EvidenceScopes,
    closed: &mut Option<Vec<bool>>,
    callback: ExprId,
    input: ExprId,
) -> Option<QueryStage> {
    let source = ir.program();
    let (reference, EmptyQueryMapper::User(body)) = checked_mapper(source, bindings, callback)?
    else {
        return None;
    };
    let ExprKind::Reference(Target::Symbol(symbol)) = source.node(reference).kind else {
        return None;
    };
    let definition = source
        .groups
        .iter()
        .flatten()
        .find(|def| def.symbol == symbol && def.body == body)?;
    let ([formal], Type::Fun(parameter, result)) =
        (definition.formals.as_slice(), &definition.scheme.ty)
    else {
        return None;
    };
    if !matches!(
        (parameter.as_ref(), result.as_ref()),
        (Type::Table(_), Type::Table(_))
    ) || !definition.scheme.constraints.is_empty()
        || !definition.scheme.row_lacks.is_empty()
    {
        return None;
    }

    let closed = closed.get_or_insert_with(|| scopes.closed_table_regions(source));
    let mut result_expr = body;
    while let ExprKind::Block {
        steps,
        tail: Some(tail),
        suspended: false,
    } = &source.node(result_expr).kind
    {
        if !steps
            .iter()
            .all(|step| scopes.closed_table_step(step, closed))
        {
            return None;
        }
        result_expr = *tail;
    }
    let value = source.node(result_expr);
    if !control_types_match(&value.ty, result, true) {
        return None;
    }
    let output = if matches!(value.kind, ExprKind::Load(symbol) if symbol == *formal)
        && control_types_match(&value.ty, parameter, true)
    {
        ReshapeResult::Input
    } else if scopes.verified_table_layout(result_expr) == Some(TableValueKind::Empty)
        || literal_empty_table(ir, result_expr)
    {
        ReshapeResult::Produced(QueryTableClass::Empty)
    } else if literal_absent_table(ir, bindings, scopes, result_expr, closed) {
        ReshapeResult::Produced(QueryTableClass::AbsentOptionals)
    } else if closed[body.0] {
        ReshapeResult::Produced(QueryTableClass::Closed)
    } else {
        return None;
    };

    Some(QueryStage {
        input,
        kind: QueryStageKind::Reshape {
            body,
            reference,
            output,
        },
    })
}

fn literal_absent_table(
    ir: ExecutionIr<'_>,
    bindings: &captura::CapturaBindings,
    scopes: &evidence_scope::EvidenceScopes,
    origin: ExprId,
    closed: &[bool],
) -> bool {
    let Some(materializer) = TableMaterializer::at(ir, origin) else {
        return false;
    };
    let source = ir.program();
    if !materializer.has_optional_columns()
        || !matches!(
            source.node(materializer.operand).kind,
            ExprKind::Sequence(_) | ExprKind::Record(_)
        )
        || !literal_symbolic_cells(source, materializer.operand, closed)
    {
        return false;
    }
    // The callback's lexical witness already owns these authored operands.
    // Reuse the slot proof here without acquiring any new return authority.
    TableOperandProof::new(source, bindings, scopes, &[], &HashMap::new())
        .prove_operand(materializer.operand, TableValueKind::AbsentOptionals)
}

fn literal_symbolic_cells(source: &HirProgram, origin: ExprId, closed: &[bool]) -> bool {
    let mut pending = vec![origin];
    while let Some(id) = pending.pop() {
        if closed[id.0] {
            continue;
        }
        match &source.node(id).kind {
            ExprKind::Sequence(items) | ExprKind::Tuple(items) => pending.extend(items),
            ExprKind::Record(fields) => pending.extend(fields.iter().map(|(_, id)| *id)),
            ExprKind::Call(Target::Builtin(CoreOp::Absent), args) if args.is_empty() => {}
            _ => return false,
        }
    }
    true
}

fn literal_empty_table(ir: ExecutionIr<'_>, origin: ExprId) -> bool {
    let Some(materializer) = TableMaterializer::at(ir, origin) else {
        return false;
    };
    let source = ir.program();
    let value = source.node(materializer.operand);
    let empty_sequence = |origin| {
        let node = source.node(origin);
        node.lift_mode.is_none()
            && matches!(&node.kind, ExprKind::Sequence(items) if items.is_empty())
    };
    match &value.kind {
        ExprKind::Record(fields) if value.lift_mode.is_none() => {
            fields.iter().all(|(_, origin)| empty_sequence(*origin))
        }
        _ => empty_sequence(materializer.operand),
    }
}

pub(super) fn signature(ir: ExecutionIr<'_>, origin: ExprId) -> Option<(ExprId, ExprId)> {
    let call = ir.kernel_call(origin)?;
    let [callback, child] = call.operands() else {
        return None;
    };
    let source = ir.program();
    let node = source.node(origin);
    let input = &source.node(*child).ty;
    let Type::Fun(parameter, result) = &source.node(*callback).ty else {
        return None;
    };
    let (Type::Table(before), Type::Table(after)) = (parameter.as_ref(), result.as_ref()) else {
        return None;
    };
    (call.operation() == CoreOp::QueryReshape
        && call.lift().is_none()
        && node.callee_type.is_none()
        && call.source_operation_matches(ir)
        && fixed_query_in(source, input)
        && fixed_query_in(source, &node.ty)
        && node.table_schema.is_some()
        && node.table_schema == source.instance_schema(&node.ty)
        && control_types_match(before, input.query_row()?, true)
        && control_types_match(after, node.ty.query_row()?, true))
    .then_some((*callback, *child))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nominal_unary_stages_require_the_same_declared_row_instance() {
        let syntax = crate::parser::parse(
            r#"<< query
reading[~a] ::
    key : z
    note : s
keep(rows:#reading[s]):#reading[s] := rows
keep_row(row:reading[s]):b := 1b
same_row(row:reading[s]):reading[s] := row
first:#reading[s] := #[]
second:#reading[z] := #[]
left := query.from first
right := query.from second
!^ =>
    ! print (query.run (query.limit 1n left))
    ! print (query.run (query.reshape &keep left))
    ! print (query.run (query.filter &keep_row left))
    ! print (query.run (query.select &same_row left))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let find = |op| {
            (0..source.arena.len()).map(ExprId).filter(move |&id| {
                ir.kernel_call(id)
                    .is_some_and(|call| call.operation() == op)
            })
        };
        let right = find(CoreOp::QueryFrom)
            .find(|&id| {
                source.node(id).ty.query_row().is_some_and(|row| {
                    row.nominal_parts()
                        .is_some_and(|(_, args)| args == [Type::Prim(Prim::Z)])
                })
            })
            .unwrap();
        fn checked_input(ir: ExecutionIr<'_>, op: CoreOp, site: ExprId) -> Option<ExprId> {
            match op {
                CoreOp::QueryLimit => limit_input(ir, site),
                CoreOp::QueryReshape => signature(ir, site).map(|(_, input)| input),
                _ => callback_signature(ir, site).map(|(_, _, input)| input),
            }
        }
        for op in [
            CoreOp::QueryLimit,
            CoreOp::QueryReshape,
            CoreOp::QueryFilter,
            CoreOp::QuerySelect,
        ] {
            let site = find(op).next().unwrap();
            let input = checked_input(ir, op, site).unwrap();
            assert_ne!(source.node(input).ty, source.node(right).ty);
            assert_eq!(
                source.node(input).table_schema,
                source.node(right).table_schema
            );
            let mut forged = source.clone();
            forged.arena[input.0].ty = source.node(right).ty.clone();
            assert!(checked_input(ExecutionIr::from_prepared(&forged), op, site).is_none());
        }
    }

    #[test]
    fn reshape_link_rechecks_the_callback_and_output_extent() {
        let syntax = crate::parser::parse(
            r#"<< df
<< query
empty(unit:()):#.{id:z,cell:~a} := #[]
same(rows:#.{id:z,cell:~a}):#.{id:z,cell:~a} := rows
fill(rows:#.{id:z,cell:~a}):#.{id:z} := #[.{id := 1z}]
absent(rows:#.{id:z,cell:~a}):#.{item:?~a,id:z} := #[.{id := 2z, item := ?0}]
!^ =>
    plan := query.from (empty ())
    ! print (df.schema (query.run (query.reshape &same plan)))
    ! print (query.run (query.limit 1n (query.reshape &fill plan)))
    ! print (df.schema (query.run (query.reshape &absent plan)))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("checked Reshape links");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let [empty, live, absent] = image.empty_query_callbacks.as_slice() else {
            panic!("expected empty, closed, and absent-Optional return links");
        };
        let (empty, live, absent) = (*empty, *live, *absent);
        for stage in [empty, live, absent] {
            assert!(matches!(
                stage.source,
                EmptyQueryCallbackSource::Reshape { .. }
            ));
            assert_eq!(stage.input_class, QueryTableClass::Empty);
        }
        assert_eq!(empty.output_class, QueryTableClass::Empty);
        assert_eq!(live.output_class, QueryTableClass::Closed);
        assert_eq!(absent.output_class, QueryTableClass::AbsentOptionals);
        image.empty_query_callbacks[0].input_class = QueryTableClass::Closed;
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        image.empty_query_callbacks[0] = empty;
        image.empty_query_callbacks[2].output_class = QueryTableClass::Empty;
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        image.empty_query_callbacks[2] = absent;
        image.empty_query_callbacks[1].output_class = QueryTableClass::Empty;
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        image.empty_query_callbacks[1] = live;
        image.empty_query_callbacks[0].mapper = live.mapper;
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
    }
}
