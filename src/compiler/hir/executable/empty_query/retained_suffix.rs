//! Recover the authored operands of a saturated first-class unary query stage.
//! Each unary or tuple group retains its own application checkpoint.
use super::*;
use crate::hir::validate;

mod factory;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyQuerySuffixApplication {
    pub(crate) reference: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) bound: u8,
    pub(crate) width: u8,
    pub(crate) bundle: Option<ExprId>,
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
        CoreOp::QuerySort | CoreOp::QueryAggregate => Some(3),
        CoreOp::QuerySortAsc
        | CoreOp::QuerySortDesc
        | CoreOp::QuerySelect
        | CoreOp::QueryFilter
        | CoreOp::QueryWindow
        | CoreOp::QueryReshape => Some(2),
        _ => None,
    }
}

struct ArgumentGroup<'a> {
    origin: ExprId,
    callee: ExprId,
    operands: &'a [ExprId],
    types: Option<&'a [Type]>,
    bundle: Option<ArgumentBundle>,
}

impl<'a> ArgumentGroup<'a> {
    fn inputs(&self, source: &'a HirProgram) -> impl Iterator<Item = &'a Type> + '_ {
        self.operands
            .iter()
            .enumerate()
            .map(move |(index, &operand)| {
                self.types
                    .map_or(&source.node(operand).ty, |types| &types[index])
            })
    }
}

pub(super) struct ArgumentBundle {
    pub(super) literal: ExprId,
    pub(super) loads: Vec<ExprId>,
}

pub(super) struct RetainedSuffix {
    pub(super) reference: ExprId,
    pub(super) operation: CoreOp,
    pub(super) input: ExprId,
    pub(super) input_bundle: Option<ExprId>,
    pub(super) callback: Option<ExprId>,
    pub(super) callback_parent: ExprId,
    pub(super) summary: Option<(ExprId, ExprId)>,
    pub(super) operands: Vec<ExprId>,
    pub(super) callees: Vec<ExprId>,
    pub(super) bundles: Vec<ArgumentBundle>,
    pub(super) applications: Vec<(ExprId, EmptyQuerySuffixApplication)>,
    pub(super) symbolic: bool,
    pub(super) factory: Option<factory::SortFactory>,
}

impl RetainedSuffix {
    pub(super) fn admit(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        parents: &[Option<usize>],
        origin: ExprId,
    ) -> Option<Self> {
        let output = &source.node(origin).ty;
        if !fixed_query_in(source, output) || !fixed_type(output) {
            return None;
        }
        application(source, bindings, origin)?;
        let mut groups = Vec::<ArgumentGroup<'_>>::new();
        let mut callees = Vec::new();
        let mut factory = None;
        let mut arity = 0;
        let mut current = origin;
        for _ in 0..32 {
            let node = source.node(current);
            if node.lift_mode.is_some()
                || node.callee_type.is_some()
                    && !matches!(node.kind, ExprKind::Call(Target::Symbol(_), _))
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
                ExprKind::Call(Target::Symbol(_), _) => {
                    if factory.is_some() || arity == 0 {
                        return None;
                    }
                    let (producer, returned_path) =
                        factory::admit(source, bindings, parents, current)?;
                    current = *returned_path.last()?;
                    callees.extend(returned_path);
                    factory = Some(producer);
                }
                ExprKind::Reference(Target::Builtin(operation)) => {
                    if arity != usize::from(suffix_arity(operation)?) {
                        return None;
                    }
                    groups.reverse();
                    let input_bundle = groups.last()?.bundle.as_ref().map(|bundle| bundle.literal);
                    if matches!(
                        operation,
                        CoreOp::QuerySelect | CoreOp::QueryFilter | CoreOp::QueryAggregate
                    ) && input_bundle.is_none()
                    {
                        return None;
                    }
                    let first = groups.first()?;
                    let callback_parent = first
                        .bundle
                        .as_ref()
                        .map_or(first.origin, |bundle| bundle.literal);
                    let summary = if operation == CoreOp::QueryAggregate {
                        let (group, index) = if first.operands.len() == 1 {
                            (groups.get(1)?, 0)
                        } else {
                            (first, 1)
                        };
                        let parent = group
                            .bundle
                            .as_ref()
                            .map_or(group.origin, |bundle| bundle.literal);
                        Some((*group.operands.get(index)?, parent))
                    } else {
                        None
                    };
                    let operands: Vec<_> = groups
                        .iter()
                        .flat_map(|group| group.operands)
                        .copied()
                        .collect();
                    let mut inputs: Vec<_> = groups
                        .iter()
                        .flat_map(|group| group.inputs(source))
                        .collect();
                    let rebound_key;
                    if factory.is_some() {
                        rebound_key = factory::checked_key(source, inputs[0], *inputs.last()?)?;
                        inputs[0] = &rebound_key;
                    }
                    let signature = method_signature(inputs.iter().copied(), output);
                    let symbolic = signature.find_map(Type::variable_id).is_some();
                    if !signature_instance_in(Some(source), &node.ty, &signature) {
                        return None;
                    }
                    let mut applications = Vec::new();
                    let specialized_bundle = operands
                        .iter()
                        .zip(&inputs)
                        .any(|(&id, ty)| !equivalent_type(&source.node(id).ty, ty));
                    if symbolic || specialized_bundle || factory.is_some() {
                        if !validate::deferred_signature(Some(source), operation, &inputs, output) {
                            return None;
                        }
                        let mut bound = 0;
                        for group in &groups {
                            let width = u8::try_from(group.operands.len()).ok()?;
                            applications.push((
                                group.origin,
                                EmptyQuerySuffixApplication {
                                    reference: current,
                                    operation,
                                    bound,
                                    width,
                                    bundle: group.bundle.as_ref().map(|bundle| bundle.literal),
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
                        input_bundle,
                        callback: (arity > 1).then_some(operands[0]),
                        callback_parent,
                        summary,
                        operands,
                        callees,
                        bundles: groups
                            .into_iter()
                            .filter_map(|group| group.bundle)
                            .collect(),
                        applications,
                        symbolic,
                        factory,
                    });
                }
                _ => {
                    let group = application(source, bindings, current)?;
                    let mut signature = &source.node(group.callee).ty;
                    for actual in group.inputs(source) {
                        let Type::Fun(input, remaining) = signature else {
                            return None;
                        };
                        if !fixed_type(actual) || !equivalent_type(input, actual) {
                            return None;
                        }
                        signature = remaining;
                    }
                    if !equivalent_type(signature, &node.ty) {
                        return None;
                    }
                    arity += group.operands.len();
                    if arity > 3 {
                        return None;
                    }
                    current = group.callee;
                    callees.push(current);
                    groups.push(group);
                }
            }
        }
        None
    }
}

fn application<'a>(
    source: &'a HirProgram,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<ArgumentGroup<'a>> {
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
    let (operands, types, bundle) = match (operation, &node.evidence) {
        (CoreOp::Apply, Some(Operation::Builtin(name))) if name == "@" => (&args[1..], None, None),
        (CoreOp::ApplyTuple, Some(Operation::Builtin(name))) if name == "@@" => {
            let bundle = argument_bundle(source, bindings, *supplied)?;
            let literal = source.node(bundle.literal);
            let (ExprKind::Tuple(items), Type::Tuple(types)) = (&literal.kind, &literal.ty) else {
                return None;
            };
            let Type::Tuple(actual) = &source.node(*supplied).ty else {
                return None;
            };
            if literal.lift_mode.is_some()
                || literal.callee_type.is_some()
                || literal.table_schema.is_some()
                || !(2..=3).contains(&items.len())
                || items.len() != types.len()
                || !items
                    .iter()
                    .zip(types)
                    .all(|(&id, ty)| equivalent_type(&source.node(id).ty, ty))
                || !bundle.loads.iter().all(|&id| {
                    let load = source.node(id);
                    load.lift_mode.is_none()
                        && load.callee_type.is_none()
                        && load.table_schema.is_none()
                        && bundle_instance(source, &literal.ty, &load.ty)
                })
            {
                return None;
            }
            (items.as_slice(), Some(actual.as_slice()), Some(bundle))
        }
        _ => return None,
    };
    Some(ArgumentGroup {
        origin,
        callee: *callee,
        operands,
        types,
        bundle,
    })
}

pub(crate) fn bundle_instance(source: &HirProgram, literal: &Type, actual: &Type) -> bool {
    let (Type::Tuple(literal_types), Type::Tuple(actual_types)) = (literal, actual) else {
        return false;
    };
    literal_types.len() == actual_types.len()
        && signature_instance_in(Some(source), literal, actual)
        && literal_types
            .iter()
            .zip(actual_types)
            .all(|(authored, supplied)| {
                matches!((authored, supplied), (Type::Fun(..), Type::Fun(..)))
                    || equivalent_type(authored, supplied)
            })
}

pub(super) fn argument_bundle(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
) -> Option<ArgumentBundle> {
    let mut loads = Vec::new();
    for _ in 0..32 {
        match source.node(origin).kind {
            ExprKind::Tuple(_) => {
                return Some(ArgumentBundle {
                    literal: origin,
                    loads,
                })
            }
            ExprKind::Load(symbol) => {
                loads.push(origin);
                origin = bindings.immutable_value(symbol)?;
            }
            _ => return None,
        }
    }
    None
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

    #[test]
    fn retained_aggregate_requires_its_authored_summary_and_closure() {
        let text = include_str!(
            "../../../../../tests/fixtures/consummatio/first-class-query-tuple-summary-fault.flx"
        );
        let syntax = crate::parser::parse(text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified tuple aggregate");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let (index, reference, input, key, summary, closure) = image
            .empty_query_callbacks
            .iter()
            .enumerate()
            .find_map(|(index, stage)| match stage.source {
                EmptyQueryCallbackSource::RetainedUnary {
                    reference,
                    input,
                    callback: Some(key),
                    preserves_input: false,
                    summary: Some(summary),
                    summary_closure: Some(closure),
                } => Some((index, reference, input, key, summary, closure)),
                _ => None,
            })
            .expect("verified curried summary attached to a tuple aggregate");
        for (summary, summary_closure) in [((key, summary.1), closure), (summary, key)] {
            image.empty_query_callbacks[index].source = EmptyQueryCallbackSource::RetainedUnary {
                reference,
                input,
                callback: Some(key),
                preserves_input: false,
                summary: Some(summary),
                summary_closure: Some(summary_closure),
            };
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
    }
}
