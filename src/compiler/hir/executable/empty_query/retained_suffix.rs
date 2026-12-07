//! Recover the authored operands of a saturated first-class unary query stage.
//! Each unary or literal tuple group retains its own application checkpoint.
use super::*;

pub(super) struct RetainedSuffix {
    pub(super) reference: ExprId,
    pub(super) operation: CoreOp,
    pub(super) input: ExprId,
    pub(super) callback: Option<ExprId>,
    pub(super) operands: Vec<ExprId>,
    pub(super) callees: Vec<ExprId>,
    pub(super) bundles: Vec<ExprId>,
}

impl RetainedSuffix {
    pub(super) fn admit(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        origin: ExprId,
    ) -> Option<Self> {
        let output = &source.node(origin).ty;
        if !fixed_query_in(source, output) || !closed(output) {
            return None;
        }
        application(source, origin)?;
        let mut groups = Vec::new();
        let mut callees = Vec::new();
        let mut bundles = Vec::new();
        let mut arity = 0;
        let mut current = origin;
        for _ in 0..32 {
            let node = source.node(current);
            if node.lift_mode.is_some()
                || node.callee_type.is_some()
                || node.table_schema != source.instance_schema(&node.ty)
            {
                return None;
            }
            match node.kind {
                ExprKind::Load(symbol) => {
                    let value = bindings.immutable_value(symbol)?;
                    if !signature_instance_in(Some(source), &source.node(value).ty, &node.ty) {
                        return None;
                    }
                    current = value;
                    callees.push(value);
                }
                ExprKind::Reference(Target::Builtin(operation)) => {
                    let expected = match operation {
                        CoreOp::QueryDistinct => 1,
                        CoreOp::QuerySort => 3,
                        CoreOp::QuerySortAsc
                        | CoreOp::QuerySortDesc
                        | CoreOp::QueryWindow
                        | CoreOp::QueryReshape => 2,
                        _ => return None,
                    };
                    if arity != expected {
                        return None;
                    }
                    let operands: Vec<_> = groups.into_iter().rev().flatten().copied().collect();
                    let inputs: Vec<_> = operands.iter().map(|&id| &source.node(id).ty).collect();
                    let signature = method_signature(inputs.iter().copied(), output);
                    if !signature_instance_in(Some(source), &node.ty, &signature)
                        || NativeCallableContract::admit_reference(
                            Some(source),
                            operation,
                            &signature,
                            source.instance_schema(&signature).as_deref(),
                            false,
                        ) != Some(NativeCallableContract::DeferredConstructor)
                    {
                        return None;
                    }
                    return Some(Self {
                        reference: current,
                        operation,
                        input: *operands.last()?,
                        callback: (arity > 1).then_some(operands[0]),
                        operands,
                        callees,
                        bundles,
                    });
                }
                _ => {
                    let (callee, operands, bundle) = application(source, current)?;
                    let mut signature = &source.node(callee).ty;
                    for &operand in operands {
                        let Type::Fun(input, remaining) = signature else {
                            return None;
                        };
                        let actual = &source.node(operand).ty;
                        if !closed(actual) || !equivalent_type(input, actual) {
                            return None;
                        }
                        signature = remaining;
                    }
                    if !equivalent_type(signature, &node.ty) {
                        return None;
                    }
                    arity += operands.len();
                    if arity > 3 {
                        return None;
                    }
                    groups.push(operands);
                    bundles.extend(bundle);
                    current = callee;
                    callees.push(callee);
                }
            }
        }
        None
    }
}

pub(crate) fn suffix_input(program: &HirProgram, origin: ExprId) -> Option<ExprId> {
    application(program, origin)?.1.last().copied()
}

fn application(source: &HirProgram, origin: ExprId) -> Option<(ExprId, &[ExprId], Option<ExprId>)> {
    let node = source.arena.get(origin.0)?;
    let ExprKind::Call(Target::Builtin(operation), args) = &node.kind else {
        return None;
    };
    let [callee, supplied] = args.as_slice() else {
        return None;
    };
    if node.lift_mode.is_some() || node.callee_type.is_some() {
        return None;
    }
    match (operation, &node.evidence) {
        (CoreOp::Apply, Some(Operation::Builtin(name))) if name == "@" => {
            Some((*callee, &args[1..], None))
        }
        (CoreOp::ApplyTuple, Some(Operation::Builtin(name))) if name == "@@" => {
            let bundle = source.node(*supplied);
            let (ExprKind::Tuple(items), Type::Tuple(types)) = (&bundle.kind, &bundle.ty) else {
                return None;
            };
            (bundle.lift_mode.is_none()
                && bundle.callee_type.is_none()
                && bundle.table_schema.is_none()
                && (2..=3).contains(&items.len())
                && items.len() == types.len()
                && items
                    .iter()
                    .zip(types)
                    .all(|(&id, ty)| equivalent_type(&source.node(id).ty, ty)))
            .then_some((*callee, items, Some(*supplied)))
        }
        _ => None,
    }
}

fn closed(ty: &Type) -> bool {
    !has_residual_row(ty)
        && ty.find_map(Type::variable_id).is_none()
        && ty.find_map(Type::constructor_variable_id).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_query_stage_requires_its_authored_callback() {
        let syntax = crate::parser::parse(
            r#"<< df
<< query
make(unit:()):#.{id:z,hole:?~a} := #[.{id := 1z, hole := ?0}]
project(row:.{id:z,hole:?~a}):.{id:z} := .{id := .id row}
one(row:.{id:z}):z := .id row
two(row:.{id:z}):z := - 0z (.id row)
!^ =>
    source := query.select &project (query.from (make ()))
    ordering := &query.sort
    ! print (query.run (@ (@ (@ ordering &one) 0b) source))
    ! print (query.run (@ (@ (@ ordering &two) 0b) source))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified retained stages");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let stages: Vec<_> = image
            .empty_query_callbacks
            .iter()
            .enumerate()
            .filter(|(_, stage)| {
                matches!(stage.source, EmptyQueryCallbackSource::RetainedUnary { .. })
            })
            .map(|(index, stage)| (index, stage.source))
            .collect();
        let &[(first, left), (_, right)] = stages.as_slice() else {
            panic!("expected two first-class sort stages");
        };
        assert_ne!(left, right);
        image.empty_query_callbacks[first].source = right;
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
    }
}
