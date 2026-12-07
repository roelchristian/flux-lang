//! Recover the authored operands of a saturated first-class unary query stage.
//! Each unary or literal tuple group retains its own application checkpoint.
use super::*;
use crate::hir::validate;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyQuerySuffixApplication {
    pub(crate) reference: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) bound: u8,
    pub(crate) width: u8,
}

impl EmptyQuerySuffixApplication {
    pub(crate) fn saturated(self) -> bool {
        suffix_arity(self.operation)
            .is_some_and(|arity| self.bound.checked_add(self.width) == Some(arity))
    }
}

fn suffix_arity(operation: CoreOp) -> Option<u8> {
    match operation {
        CoreOp::QueryDistinct => Some(1),
        CoreOp::QuerySort => Some(3),
        CoreOp::QuerySortAsc
        | CoreOp::QuerySortDesc
        | CoreOp::QueryWindow
        | CoreOp::QueryReshape => Some(2),
        _ => None,
    }
}

struct ArgumentGroup<'a> {
    origin: ExprId,
    operands: &'a [ExprId],
    bundle: Option<ExprId>,
}

pub(super) struct RetainedSuffix {
    pub(super) reference: ExprId,
    pub(super) operation: CoreOp,
    pub(super) input: ExprId,
    pub(super) callback: Option<ExprId>,
    pub(super) callback_parent: ExprId,
    pub(super) operands: Vec<ExprId>,
    pub(super) callees: Vec<ExprId>,
    pub(super) bundles: Vec<ExprId>,
    pub(super) applications: Vec<(ExprId, EmptyQuerySuffixApplication)>,
}

impl RetainedSuffix {
    pub(super) fn admit(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        origin: ExprId,
    ) -> Option<Self> {
        let output = &source.node(origin).ty;
        if !fixed_query_in(source, output) || !fixed_type(output) {
            return None;
        }
        application(source, origin)?;
        let mut groups = Vec::<ArgumentGroup<'_>>::new();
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
                    if arity != usize::from(suffix_arity(operation)?) {
                        return None;
                    }
                    groups.reverse();
                    let first = groups.first()?;
                    let callback_parent = first.bundle.unwrap_or(first.origin);
                    let operands: Vec<_> = groups
                        .iter()
                        .flat_map(|group| group.operands)
                        .copied()
                        .collect();
                    let inputs: Vec<_> = operands.iter().map(|&id| &source.node(id).ty).collect();
                    let signature = method_signature(inputs.iter().copied(), output);
                    let symbolic = signature.find_map(Type::variable_id).is_some();
                    if !signature_instance_in(Some(source), &node.ty, &signature) {
                        return None;
                    }
                    let mut applications = Vec::new();
                    if symbolic {
                        if !validate::deferred_signature(Some(source), operation, &inputs, output) {
                            return None;
                        }
                        let mut bound = 0;
                        for group in groups {
                            let width = u8::try_from(group.operands.len()).ok()?;
                            applications.push((
                                group.origin,
                                EmptyQuerySuffixApplication {
                                    reference: current,
                                    operation,
                                    bound,
                                    width,
                                },
                            ));
                            bound += width;
                        }
                    } else if NativeCallableContract::admit_reference(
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
                        callback_parent,
                        operands,
                        callees,
                        bundles,
                        applications,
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
                        if !fixed_type(actual) || !equivalent_type(input, actual) {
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
                    groups.push(ArgumentGroup {
                        origin: current,
                        operands,
                        bundle,
                    });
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

fn fixed_type(ty: &Type) -> bool {
    !has_residual_row(ty) && ty.find_map(Type::constructor_variable_id).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbolic_query_application_requires_its_authored_prefix_width() {
        let text = include_str!(
            "../../../../../tests/fixtures/consummatio/first-class-query-symbolic-stages.flx"
        );
        let syntax = crate::parser::parse(text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified symbolic suffixes");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let partial = image
            .sites
            .iter_mut()
            .find(|site| {
                matches!(site.empty_query_application,
            Some(EmptyQueryApplication::Suffix(proof)) if proof.operation == CoreOp::QuerySort
                && proof.bound == 0 && proof.width == 2)
            })
            .expect("verified tuple prefix");
        let Some(EmptyQueryApplication::Suffix(proof)) = &mut partial.empty_query_application
        else {
            unreachable!("selected the verified prefix");
        };
        proof.bound = 1;
        assert!(verify::module_with_seeded_choices(ir, &image).is_err());
    }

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
