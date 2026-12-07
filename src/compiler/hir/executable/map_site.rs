//! Ordinary eager collection mapping. Source types establish the protocol;
//! the complete image and live callable epoch establish callback ownership.
use super::*;
use crate::core::operation::{ContextForm, ContextMethod, TraversalShape};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WitnessedContextSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) head: u32,
    pub(crate) source_head: Option<u32>,
    pub(crate) form: ContextForm,
}

pub(super) struct LexicalMethodEvidence {
    effect: (u32, crate::types::Class),
    source_head: Option<u32>,
}

impl LexicalMethodEvidence {
    pub(super) fn supplied_by(
        self,
        mut permits: impl FnMut(u32, crate::types::Class) -> bool,
    ) -> bool {
        permits(self.effect.0, self.effect.1)
            && self
                .source_head
                .is_none_or(|head| permits(head, crate::types::Class::Traversable))
    }
}

impl WitnessedContextSite {
    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
    ) -> Option<(Self, LexicalMethodEvidence)> {
        let node = source.arena.get(origin.0)?;
        let ExprKind::Call(Target::Contextual(operation, head), operands) = &node.kind else {
            return None;
        };
        let arity = crate::builtins::for_operation(*operation)?.arity;
        if operands.len() != arity || node.lift_mode.is_some() || node.callee_type.is_some() {
            return None;
        }
        let mut inputs = [&node.ty; 2];
        let inputs = inputs.get_mut(..arity)?;
        for (input, operand) in inputs.iter_mut().zip(operands) {
            *input = &source.arena.get(operand.0)?.ty;
        }
        let (form, evidence) =
            lexical_context_evidence((*operation, *head), inputs, &node.ty, node.span)?;
        Some((
            Self {
                origin,
                operation: *operation,
                head: *head,
                source_head: evidence.source_head,
                form,
            },
            evidence,
        ))
    }

    pub(crate) fn arity(self) -> usize {
        if self.operation.contextual_unary_alias() {
            1
        } else {
            2
        }
    }
}

fn lexical_context_evidence(
    (operation, head): (CoreOp, u32),
    inputs: &[&Type],
    output: &Type,
    span: Span,
) -> Option<(ContextForm, LexicalMethodEvidence)> {
    let form = ContextForm::evidence_form(operation)?;
    let source_head = if form.collects() {
        match TraversalShape::of(inputs.last()?)? {
            TraversalShape::Abstract(head) => Some(head),
            TraversalShape::Sequence | TraversalShape::Optional | TraversalShape::Result => None,
            TraversalShape::Dense => return None,
        }
    } else {
        ContextMethod::from_form(form)?;
        None
    };
    let capability = super::super::validate::abstract_contextual_signature(
        operation, head, inputs, output, span,
    )
    .ok()?;
    Some((
        form,
        LexicalMethodEvidence {
            effect: (head, capability),
            source_head,
        },
    ))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MapSite {
    pub(crate) origin: ExprId,
    pub(crate) head: Option<u32>,
    pub(crate) method: Option<(SymbolId, FunctionId)>,
    pub(crate) nominal_witness: bool,
}

impl MapSite {
    pub(super) fn admit_authored(
        source: &HirProgram,
        origin: ExprId,
        declaration: Origin,
        function: FunctionId,
    ) -> Option<Self> {
        let node = source.arena.get(origin.0)?;
        let ExprKind::Call(
            Target::NominalContext(crate::core::operation::ContextMethod::Map, method),
            operands,
        ) = &node.kind
        else {
            return None;
        };
        let [callback, collection] = operands.as_slice() else {
            return None;
        };
        let definition = declaration.definition(source)?;
        let callback = &source.node(*callback).ty;
        let collection = &source.node(*collection).ty;
        if !matches!(declaration, Origin::Named { .. })
            || definition.symbol != *method
            || definition.formals.len() != 2
            || node.lift_mode.is_some()
            || node.callee_type.is_some()
            || !map_evidence(&node.evidence, CoreOp::Map)
            || !nominal_map(source, *method, callback, collection, &node.ty)
        {
            return None;
        }
        signature_instance_in(
            Some(source),
            &definition.scheme.ty,
            &method_signature([callback, collection].into_iter(), &node.ty),
        )
        .then_some(Self {
            origin,
            head: None,
            method: Some((*method, function)),
            nominal_witness: false,
        })
    }

    pub(super) fn admit(source: &HirProgram, origin: ExprId) -> Option<Self> {
        Self::admit_with_witness(source, origin, false)
    }

    pub(super) fn admit_with_witness(
        source: &HirProgram,
        origin: ExprId,
        strict_action_claims: bool,
    ) -> Option<Self> {
        let node = source.arena.get(origin.0)?;
        let ExprKind::Call(target, operands) = &node.kind else {
            return None;
        };
        let (operation, head) = match target {
            Target::Builtin(
                operation @ (CoreOp::Map
                | CoreOp::ArrayMap
                | CoreOp::OptMap
                | CoreOp::ResMap
                | CoreOp::ResMapErr),
            ) => (*operation, None),
            Target::Contextual(CoreOp::Map, head) => (CoreOp::Map, Some(*head)),
            _ => return None,
        };
        if node.lift_mode.is_some()
            || node.callee_type.is_some()
            || !map_evidence(&node.evidence, operation)
        {
            return None;
        }
        let [callback, collection] = operands.as_slice() else {
            return None;
        };
        let callback = &source.node(*callback).ty;
        let collection = &source.node(*collection).ty;
        (map_types(operation, head, callback, collection, &node.ty)
            || strict_action_claims
                && head.is_none()
                && dense_map_types(operation, callback, collection, &node.ty))
        .then_some(Self {
            origin,
            head,
            method: None,
            nominal_witness: strict_action_claims
                && head.is_some()
                && source
                    .contextual_methods
                    .keys()
                    .any(|(_, method)| *method == crate::core::operation::ContextMethod::Map),
        })
    }
}

fn map_types(
    operation: CoreOp,
    head: Option<u32>,
    callback: &Type,
    collection: &Type,
    result: &Type,
) -> bool {
    let Type::Fun(input, output) = callback else {
        return false;
    };
    let (item, mapped) = match (collection, result) {
        (Type::ApplyCtor(input_head, item), Type::ApplyCtor(output_head, mapped))
            if head == Some(*input_head) && input_head == output_head =>
        {
            (item, mapped)
        }
        (Type::Optional(item), Type::Optional(mapped))
            if head.is_none() && matches!(operation, CoreOp::Map | CoreOp::OptMap) =>
        {
            (item, mapped)
        }
        (Type::Result(item, error), Type::Result(mapped, output_error))
            if head.is_none()
                && matches!(operation, CoreOp::Map | CoreOp::ResMap)
                && equivalent_type(error, output_error) =>
        {
            (item, mapped)
        }
        (Type::Result(ok, item), Type::Result(output_ok, mapped))
            if head.is_none()
                && operation == CoreOp::ResMapErr
                && equivalent_type(ok, output_ok) =>
        {
            (item, mapped)
        }
        (Type::Seq(item) | Type::Table(item), Type::Seq(mapped))
            if head.is_none() && operation == CoreOp::Map =>
        {
            (item, mapped)
        }
        (Type::Dict(key, item), Type::Dict(mapped_key, mapped))
            if head.is_none() && operation == CoreOp::Map && equivalent_type(key, mapped_key) =>
        {
            (item, mapped)
        }
        _ => return false,
    };
    equivalent_type(input, item) && equivalent_type(output, mapped)
}

fn dense_map_types(operation: CoreOp, callback: &Type, input: &Type, output: &Type) -> bool {
    matches!(operation, CoreOp::Map | CoreOp::ArrayMap)
        && matches!((callback, input.array_element(), output.array_element()),
            (Type::Fun(from, to), Some(item), Some(mapped))
                if equivalent_type(from, item) && equivalent_type(to, mapped))
}

pub(crate) fn eager_map_reference(operation: CoreOp, signature: &Type) -> bool {
    if !matches!(
        operation,
        CoreOp::Map | CoreOp::ArrayMap | CoreOp::OptMap | CoreOp::ResMap | CoreOp::ResMapErr
    ) {
        return false;
    }
    let Type::Fun(callback, tail) = signature else {
        return false;
    };
    let Type::Fun(input, output) = tail.as_ref() else {
        return false;
    };
    map_types(operation, None, callback, input, output)
        || dense_map_types(operation, callback, input, output)
}

pub(super) fn lexical_method_reference(
    node: &crate::hir::ExprNode,
    head: u32,
) -> Option<LexicalMethodEvidence> {
    let ExprKind::Reference(Target::Contextual(operation, selected)) = node.kind else {
        return None;
    };
    if selected != head || node.lift_mode.is_some() || node.callee_type.is_some() {
        return None;
    }
    let arity = crate::builtins::for_operation(operation)?.arity;
    let mut output = &node.ty;
    let mut inputs = [&node.ty; 2];
    let inputs = inputs.get_mut(..arity)?;
    for input in inputs.iter_mut() {
        let Type::Fun(argument, next) = output else {
            return None;
        };
        *input = argument;
        output = next;
    }
    let (_, evidence) = lexical_context_evidence((operation, head), inputs, output, node.span)?;
    Some(evidence)
}

pub(crate) fn action_map_reference(signature: &Type) -> bool {
    matches!(signature, Type::Fun(callback, residual) if
        matches!((callback.as_ref(), residual.as_ref()),
            (Type::Fun(from, to), Type::Fun(input, output))
                if matches!((input.as_ref(), output.as_ref()), (Type::Action(item), Type::Action(mapped))
                    if equivalent_type(from, item) && equivalent_type(to, mapped))))
}

pub(super) fn nominal_method_reference(
    source: &HirProgram,
    origin: ExprId,
    declaration: Origin,
    method: SymbolId,
) -> bool {
    let node = source.node(origin);
    let ExprKind::Reference(Target::NominalContext(role, selected)) = node.kind else {
        return false;
    };
    selected == method
        && role.form().is_some()
        && node.lift_mode.is_none()
        && node.callee_type.is_none()
        && nominal_method_arrow(source, role, method, &node.ty)
        && authored_method_declaration(source, declaration, role, method, &node.ty)
}

pub(super) fn nominal_method_call(
    source: &HirProgram,
    origin: ExprId,
    declaration: Origin,
) -> bool {
    let node = source.node(origin);
    let ExprKind::Call(Target::NominalContext(role, method), operands) = &node.kind else {
        return false;
    };
    if operands.len() != role.arity() || node.lift_mode.is_some() || node.callee_type.is_some() {
        return false;
    }
    let signature = method_signature(operands.iter().map(|id| &source.node(*id).ty), &node.ty);
    nominal_method_arrow(source, *role, *method, &signature)
        && authored_method_declaration(source, declaration, *role, *method, &signature)
}

fn authored_method_declaration(
    source: &HirProgram,
    declaration: Origin,
    role: ContextMethod,
    method: SymbolId,
    signature: &Type,
) -> bool {
    matches!(declaration, Origin::Named { .. })
        && declaration.definition(source).is_some_and(|definition| {
            definition.symbol == method
                && definition.formals.len() == role.arity()
                && signature_instance_in(Some(source), &definition.scheme.ty, signature)
        })
}

pub(crate) fn method_signature<'a>(
    inputs: impl DoubleEndedIterator<Item = &'a Type>,
    output: &Type,
) -> Type {
    inputs.rev().fold(output.clone(), |tail, input| {
        Type::Fun(Box::new(input.clone()), Box::new(tail))
    })
}

pub(crate) fn nominal_method_arrow(
    source: &HirProgram,
    role: ContextMethod,
    method: SymbolId,
    signature: &Type,
) -> bool {
    if matches!(role, ContextMethod::Fold | ContextMethod::Traverse) {
        return super::super::validate::authored_structure_arrow(source, role, method, signature);
    }
    if role != ContextMethod::Map {
        return role.form().is_some()
            && super::super::validate::nominal_method_arrow(source, role, method, signature);
    }
    let Type::Fun(callback, remaining) = signature else {
        return false;
    };
    let Type::Fun(input, output) = remaining.as_ref() else {
        return false;
    };
    nominal_map(source, method, callback, input, output)
}

fn map_evidence(evidence: &Option<Operation>, operation: CoreOp) -> bool {
    matches!(evidence, Some(Operation::Builtin(name))
        if crate::builtins::for_operation(operation).is_some_and(|spec| name == spec.canonical)
            || crate::builtins::lookup(name).is_some_and(|spec| spec.op == Some(operation)))
}

fn nominal_map(
    source: &HirProgram,
    method: crate::resolve::SymbolId,
    callback: &Type,
    input: &Type,
    output: &Type,
) -> bool {
    use crate::core::operation::ContextMethod;
    let (Some((owner, fixed)), Type::Fun(from, to)) = (input.nominal_parts(), callback) else {
        return false;
    };
    let Some(&position) = source.nominal_payload_positions.get(owner) else {
        return false;
    };
    source
        .contextual_methods
        .get(&(owner.clone(), ContextMethod::Map))
        == Some(&method)
        && fixed
            .get(position)
            .is_some_and(|item| equivalent_type(from, item))
        && crate::types::checked_nominal_payload(output, owner, position, fixed, equivalent_type)
            .is_some_and(|mapped| equivalent_type(to, mapped))
}

/// A native function value is constructed without running its kernel. Only
/// an independently checked immediate-value contract may subsequently use
/// synchronous saturated application. An effect or callback-bearing reference
/// still needs its own verified demand continuation.
pub(super) fn leaf_reference(
    source: &HirProgram,
    origin: ExprId,
    complete_demand: bool,
    owner: Option<Origin>,
    lexical: Option<(&evidence_scope::EvidenceScopes, ExprId)>,
) -> bool {
    let node = source.node(origin);
    if let ExprKind::Reference(Target::Projection(field)) = &node.kind {
        return matches!(&node.ty, Type::Fun(input, output)
            if structural_projection(Some(source), input, field, output, complete_demand).is_some())
            && node.lift_mode.is_none()
            && node.callee_type.is_none();
    }
    if node.lift_mode.is_some() || node.callee_type.is_some() {
        return false;
    }
    match node.kind {
        ExprKind::Reference(Target::OrderedContext(operation, ref effect)) if complete_demand => {
            OrderedTraversalSite::reference_owner(operation, &node.ty) == Some(effect)
                && matches!(
                    CollectionReference::admit(
                        source,
                        operation,
                        &node.ty,
                        node.table_schema.as_deref(),
                        None
                    ),
                    Some(
                        CollectionReference::OrderedTraversal(_)
                            | CollectionReference::NominalStructure(_)
                    )
                )
        }
        ExprKind::Reference(Target::Builtin(op)) if op.action_combinator() => {
            ContextSite::admit_reference(source, origin).is_some()
        }
        ExprKind::Reference(Target::Builtin(
            op @ (CoreOp::Distinct | CoreOp::TableDistinct | CoreOp::TableUnion),
        )) => {
            let schema = node.table_schema.as_deref();
            complete_demand
                && (NativeCallableContract::admit_reference(
                    Some(source),
                    op,
                    &node.ty,
                    schema,
                    false,
                )
                .is_some()
                    || lexical.is_some_and(|scope| {
                        NativeCallableContract::set_reference_item(op, &node.ty).is_some_and(
                            |item| {
                                let layout_matches =
                                    if op == CoreOp::Distinct || matches!(item, Type::Var(_)) {
                                        schema.is_none()
                                    } else {
                                        schema.is_some()
                                            && source.instance_schema(&node.ty).as_deref() == schema
                                    };
                                item.find_map(Type::variable_id).is_some()
                                    && layout_matches
                                    && scalar_evidence::structural_class_in(
                                        crate::types::Class::Eq,
                                        item,
                                        None,
                                        Some(scope),
                                    )
                            },
                        )
                    }))
        }
        ExprKind::Reference(Target::Builtin(op)) => {
            if !complete_demand
                && matches!(
                    op,
                    CoreOp::ArrowFold
                        | CoreOp::ArrowFoldUntil
                        | CoreOp::Flatten
                        | CoreOp::Fill
                        | CoreOp::PresentOnly
                        | CoreOp::TableSchemaInfo
                        | CoreOp::TableDescribeInfo
                        | CoreOp::Concat
                        | CoreOp::Extend
                        | CoreOp::TableFrom
                        | CoreOp::Reverse
                        | CoreOp::Transpose
                        | CoreOp::ArraySection
                        | CoreOp::ArrayShape
                        | CoreOp::ArrayRavel
                )
            {
                return false;
            }
            // A retained scalar arithmetic template needs the lexical or
            // declaration witness before it can be used in a complete image.
            let numeric_template = complete_demand
                && matches!(op, CoreOp::Add | CoreOp::Sub | CoreOp::Mul)
                && matches!(&node.ty, Type::Fun(input, _) if matches!(input.as_ref(), Type::Var(_)));
            !numeric_template
                && NativeCallableContract::reference_contract(
                    Some(source),
                    op,
                    &node.ty,
                    node.table_schema.as_deref(),
                    true,
                    if complete_demand {
                        ResidualRowEvidence {
                            definition: owner
                                .and_then(|owner| owner.definition(source))
                                .map(|def| (def, def.formals.len())),
                            lexical,
                        }
                    } else {
                        ResidualRowEvidence::default()
                    },
                )
                .is_some_and(|contract| {
                    complete_demand || contract != NativeCallableContract::LiftedMath
                })
                || StreamSite::fold_reference(op, &node.ty).is_some()
                || complete_demand
                    && (lexical.is_some_and(|(scopes, body)| {
                        scopes.local_native_reference(origin)
                            || scalar_evidence::numeric_reference(node, |variable| {
                                scopes.scalar_permits(body, variable, crate::types::Class::Num)
                            })
                    }) || matches!(owner, Some(Origin::Initializer { .. }))
                        && owner
                            .and_then(|owner| owner.definition(source))
                            .is_some_and(|def| {
                                def.body == origin
                                    && scalar_evidence::numeric_reference_definition(def, node)
                            })
                        || CollectionReference::admit(
                            source,
                            op,
                            &node.ty,
                            node.table_schema.as_deref(),
                            owner.and_then(|owner| owner.definition(source)),
                        )
                        .is_some())
        }
        ExprKind::Reference(Target::Constructor(ctor)) => {
            constructor_reference_arity(source, ctor, &node.ty).is_some()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "inc(x:z):z := + x 1z\n!^ =>\n    ! print (@: &inc [1z])\n    ! print (@: &inc [2z])\n    ! print (@: &-: [1z])\n";

    #[test]
    fn residual_query_reference_requires_the_owning_callable_and_complete_demand() {
        let syntax = crate::parser::parse(
            "<< query\nsource(rows:#.{x:z, | ~r}):query[.{x:z, | ~r}] := @ &query.from rows\n",
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let origin = program
            .arena
            .iter()
            .position(|node| {
                matches!(
                    node.kind,
                    ExprKind::Reference(Target::Builtin(CoreOp::QueryFrom))
                )
            })
            .map(ExprId)
            .unwrap();
        let owner = Some(Origin::Named { group: 0, slot: 0 });
        assert!(leaf_reference(program, origin, true, owner, None));
        assert!(!leaf_reference(program, origin, false, owner, None));
        assert!(!leaf_reference(program, origin, true, None, None));
    }

    #[test]
    fn residual_table_references_prove_the_result_layout_and_formal_row() {
        for (definition, operation) in [
            (
                "pair(left:#.{x:z, | ~r}, right:#.{y:z, | ~s}):#(.{x:z, | ~r}, .{y:z, | ~s}) := @@ &df.cross (left, right)",
                CoreOp::CrossJoin,
            ),
            (
                "reverse(rows:#.{x:z, | ~r}):#.{x:z, | ~r} := @ &rev rows",
                CoreOp::Reverse,
            ),
            (
                "prefix(rows:#.{x:z, | ~r}):#.{x:z, | ~r} := @@ &df.take (1n, rows)",
                CoreOp::Take,
            ),
            (
                "count(rows:#.{x:z, | ~r}):n := @ & # rows",
                CoreOp::Count,
            ),
            (
                "unpack(rows:#.{x:z, | ~r}):[.{x:z, | ~r}] := @ & :# rows",
                CoreOp::Rows,
            ),
        ] {
            let syntax = crate::parser::parse(&format!("<< df\n{definition}\n")).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let program = prepared.hir();
            let origin = program
                .arena
                .iter()
                .position(|node| matches!(
                    node.kind,
                    ExprKind::Reference(Target::Builtin(actual)) if actual == operation
                ))
                .map(ExprId)
                .unwrap();
            let owner = Some(Origin::Named { group: 0, slot: 0 });
            assert!(leaf_reference(program, origin, true, owner, None), "{operation:?}");
            assert!(!leaf_reference(program, origin, false, owner, None));
            assert!(!leaf_reference(program, origin, true, None, None));

            let mut forged = program.clone();
            forged.arena[origin.0].table_schema =
                Some(std::rc::Rc::new(crate::hir::TableSchema::Positional(
                    vec![Type::Prim(Prim::N)],
                )));
            assert!(!leaf_reference(&forged, origin, true, owner, None));
        }
    }

    #[test]
    fn map_protocol_rejects_foreign_origin_operands_return_and_callable_reference() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_actions(ir).unwrap().unwrap();
        verify::module(ir, &image).unwrap();
        let maps: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, site)| {
                if let Callee::Map(proof) = site.callee {
                    Some((index, proof))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(maps.len(), 3);
        let (first, original) = maps[0];
        image.sites[first].callee = Callee::Map(maps[1].1);
        assert!(verify::module(ir, &image).is_err());
        image.sites[first].callee = Callee::Map(original);
        let operands = image.sites[first].operands;
        image.sites[first].operands.first.0 += 1;
        assert!(verify::module(ir, &image).is_err());
        image.sites[first].operands = operands;
        let at = image
            .code
            .iter()
            .position(|loc| {
                matches!(loc.op,
            Instruction::Call { site, .. } if site.0 as usize == first)
            })
            .unwrap();
        let finish = image.code[at + 1].clone();
        image.code[at + 1].op = Instruction::Finish(Reg(u32::MAX));
        assert!(verify::module(ir, &image).is_err());
        image.code[at + 1] = finish;
        let at = image
            .code
            .iter()
            .position(|loc| matches!(loc.op, Instruction::Capture(Capture::Native { .. })))
            .unwrap();
        let original = image.code[at].source;
        image.code[at].source = maps[0].1.origin;
        assert!(verify::module(ir, &image).is_err());
        image.code[at].source = original;
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn nominal_map_rejects_a_foreign_method_owner_and_changed_fixed_arguments() {
        let source = include_str!("../../../../tests/fixtures/consummatio/nominal-map.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_strict_actions(ir).unwrap().unwrap();
        let maps: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(at, call)| match call.callee {
                Callee::Map(site) if site.method.is_some() => Some((at, site)),
                _ => None,
            })
            .collect();
        let [(index, boxed), _, (tagged_index, tagged)] = maps.as_slice() else {
            panic!("expected two unary maps and one fixed-argument map");
        };
        image.sites[*index].callee = Callee::Map(MapSite {
            method: tagged.method,
            ..*boxed
        });
        assert!(verify::module_with_local_streams(ir, &image).is_err());
        image.sites[*index].callee = Callee::Map(*boxed);
        let (method, function) = tagged.method.unwrap();
        let (_, foreign) = boxed.method.unwrap();
        image.sites[*tagged_index].callee = Callee::Map(MapSite {
            method: Some((method, foreign)),
            ..*tagged
        });
        assert!(verify::module_with_local_streams(ir, &image).is_err());

        let mut source = ir.program().clone();
        let Type::Applied(_, arguments) = &mut source.arena[tagged.origin.0].ty else {
            panic!("expected a fixed-argument nominal output");
        };
        arguments[0] = Type::Prim(Prim::B);
        let declaration = image.functions[function.0 as usize].origin;
        assert!(MapSite::admit_authored(&source, tagged.origin, declaration, function).is_none());
    }

    #[test]
    fn witnessed_call_rejects_a_foreign_head_form_or_return_edge() {
        let source =
            include_str!("../../../../tests/fixtures/consummatio/witnessed-method-calls.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        let (index, call) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, site)| match site.callee {
                Callee::WitnessedContext(call) if call.form == ContextForm::Bind => {
                    Some((index, call))
                }
                _ => None,
            })
            .expect("verified direct contextual bind");
        for forged in [
            WitnessedContextSite {
                head: call.head ^ 1,
                ..call
            },
            WitnessedContextSite {
                form: ContextForm::Apply,
                ..call
            },
        ] {
            image.sites[index].callee = Callee::WitnessedContext(forged);
            assert!(verify::module(ir, &image).is_err());
        }
        image.sites[index].callee = Callee::WitnessedContext(call);
        let instruction = image.code.iter_mut().find(|instruction| {
            matches!(instruction.op, Instruction::Call { site, .. } if site.0 as usize == index)
        }).unwrap();
        let Instruction::Call { resume, .. } = &mut instruction.op else {
            unreachable!();
        };
        assert!(resume.take().is_some());
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn nominal_method_rejects_another_owner_with_the_same_arrow() {
        let source = include_str!("../../../../tests/fixtures/consummatio/nominal-methods.flx")
            .replace(
                "functor tag[2] ::",
                "other_point(x:~a):tag[~l, ~a, ~r] := injected x\n\nfunctor tag[2] ::",
            );
        let syntax = crate::parser::parse(&source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        verify::module(ir, &image).unwrap();
        let (at, function) = image
            .code
            .iter()
            .find_map(|loc| match loc.op {
                Instruction::Call { site, .. }
                    if matches!(
                        ir.program().node(loc.source).kind,
                        ExprKind::Call(Target::NominalContext(ContextMethod::Pure, _), _)
                    ) =>
                {
                    let Callee::NominalMethod(function) = image.sites[site.0 as usize].callee
                    else {
                        return None;
                    };
                    Some((site.0 as usize, function))
                }
                _ => None,
            })
            .expect("owned authored injection");
        let registered = image.functions[function.0 as usize]
            .origin
            .definition(ir.program())
            .unwrap();
        let foreign = image
            .functions
            .iter()
            .enumerate()
            .find_map(|(index, entry)| {
                let definition = entry.origin.definition(ir.program())?;
                (definition.symbol != registered.symbol
                    && signature_instance(&definition.scheme.ty, &registered.scheme.ty)
                    && signature_instance(&registered.scheme.ty, &definition.scheme.ty))
                .then_some(FunctionId(index as u32))
            })
            .expect("same-arrow authored function");
        image.sites[at].callee = Callee::NominalMethod(foreign);
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn nominal_map_reference_rejects_a_foreign_method_or_return_register() {
        let source = include_str!("../../../../tests/fixtures/consummatio/nominal-map.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_strict_actions(ir).unwrap().unwrap();
        let refs: Vec<_> = image
            .code
            .iter()
            .enumerate()
            .filter_map(|(index, loc)| match loc.op {
                Instruction::Capture(Capture::NominalMethod {
                    dest,
                    method,
                    function,
                }) => Some((index, dest, method, function)),
                _ => None,
            })
            .collect();
        let [(at, dest, method, function), (_, _, foreign, foreign_body)] = refs.as_slice() else {
            panic!("expected references to both nominal methods");
        };
        for bad in [
            Capture::NominalMethod {
                dest: *dest,
                method: *foreign,
                function: *foreign_body,
            },
            Capture::NominalMethod {
                dest: *dest,
                method: *method,
                function: *foreign_body,
            },
            Capture::NominalMethod {
                dest: Reg(u32::MAX),
                method: *method,
                function: *function,
            },
        ] {
            image.code[*at].op = Instruction::Capture(bad);
            assert!(verify::module_with_local_streams(ir, &image).is_err());
        }
    }

    #[test]
    fn lexical_nominal_map_checks_fixed_arguments_and_the_witness_return_edge() {
        let source = include_str!("../../../../tests/fixtures/consummatio/nominal-map.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let lift = source
            .groups
            .iter()
            .flatten()
            .find(|definition| {
                matches!(
                    source.node(definition.body).kind,
                    ExprKind::Call(Target::Contextual(CoreOp::Map, _), _)
                )
            })
            .unwrap();
        let relay = source
            .groups
            .iter()
            .flatten()
            .find(|definition| {
                matches!(source.node(definition.body).kind,
                ExprKind::Call(Target::Symbol(symbol), _) if symbol == lift.symbol)
            })
            .unwrap();
        let instance = source
            .arena
            .iter()
            .find_map(|node| {
                let (_, arguments) = node.ty.nominal_parts()?;
                (arguments.len() > 1
                    && matches!(node.kind,
                ExprKind::Call(Target::Symbol(symbol), _) if symbol == relay.symbol))
                .then_some(node.callee_type.as_ref())
                .flatten()
            })
            .unwrap();
        assert!(signature_instance_in(
            Some(source),
            &lift.scheme.ty,
            instance
        ));
        assert!(!signature_instance(&lift.scheme.ty, instance));
        let mut changed = instance.clone();
        let Type::Fun(_, tail) = &mut changed else {
            panic!("callback")
        };
        let Type::Fun(_, result) = tail.as_mut() else {
            panic!("carrier argument")
        };
        let Type::Applied(owner, arguments) = result.as_mut() else {
            panic!("nominal result")
        };
        let mut missing_slot = source.clone();
        missing_slot.nominal_payload_positions.remove(owner);
        assert!(!signature_instance_in(
            Some(&missing_slot),
            &lift.scheme.ty,
            instance
        ));
        arguments[0] = Type::Prim(Prim::B);
        assert!(!signature_instance_in(
            Some(source),
            &lift.scheme.ty,
            &changed
        ));

        let mut image = ExecutableModule::admit_strict_actions(ir).unwrap().unwrap();
        let call = image
            .sites
            .iter_mut()
            .find(|call| matches!(call.callee, Callee::Map(site) if site.nominal_witness))
            .unwrap();
        let Callee::Map(site) = &mut call.callee else {
            unreachable!()
        };
        site.nominal_witness = false;
        assert!(verify::module_with_local_streams(ir, &image).is_err());
    }

    #[test]
    fn lexical_map_reference_rejects_a_forged_head() {
        let source = include_str!("../../../../tests/fixtures/consummatio/nominal-map.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_strict_actions(ir).unwrap().unwrap();
        let capture = image
            .code
            .iter_mut()
            .find_map(|loc| match &mut loc.op {
                Instruction::Capture(Capture::WitnessedMethod { head, .. }) => Some(head),
                _ => None,
            })
            .unwrap();
        *capture = u32::MAX;
        assert!(verify::module_with_local_streams(ir, &image).is_err());
    }

    #[test]
    fn dense_map_requires_strict_admission_and_the_checked_element_types() {
        let source = include_str!("../../../../tests/fixtures/consummatio/dense-map.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let mut checked = 0;
        for (index, node) in source.arena.iter().enumerate() {
            let ExprKind::Call(Target::Builtin(CoreOp::Map | CoreOp::ArrayMap), _) = node.kind
            else {
                continue;
            };
            let origin = ExprId(index);
            assert!(MapSite::admit(source, origin).is_none());
            assert!(MapSite::admit_with_witness(source, origin, true).is_some());
            let mut forged = source.clone();
            let Type::Applied(_, arguments) = &mut forged.arena[index].ty else {
                panic!("dense map output must be an applied type");
            };
            arguments[0] = Type::Prim(Prim::B);
            assert!(MapSite::admit_with_witness(&forged, origin, true).is_none());
            checked += 1;
        }
        assert_eq!(checked, 3);
    }

    #[test]
    fn map_collection_protocol_rechecks_dictionary_keys_and_callback_relations() {
        let source = include_str!("../../../../tests/fixtures/consummatio/map-collections.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let mut tables = 0;
        let mut dictionaries = 0;
        for (index, node) in source.arena.iter().enumerate() {
            let ExprKind::Call(Target::Builtin(CoreOp::Map), operands) = &node.kind else {
                continue;
            };
            let origin = ExprId(index);
            let [callback, collection] = operands.as_slice() else {
                panic!("checked Map operands")
            };
            assert!(MapSite::admit(source, origin).is_some());
            let mut forged = source.clone();
            let Type::Fun(input, _) = &mut forged.arena[callback.0].ty else {
                panic!("checked callback signature")
            };
            **input = Type::Prim(Prim::B);
            assert!(MapSite::admit(&forged, origin).is_none());
            match &source.node(*collection).ty {
                Type::Table(_) => {
                    tables += 1;
                    let mut forged = source.clone();
                    forged.arena[origin.0].ty =
                        Type::Dict(Box::new(Type::Prim(Prim::S)), Box::new(Type::Prim(Prim::Z)));
                    assert!(MapSite::admit(&forged, origin).is_none());
                }
                Type::Dict(..) => {
                    dictionaries += 1;
                    for key in [true, false] {
                        let mut forged = source.clone();
                        let Type::Dict(out_key, output) = &mut forged.arena[origin.0].ty else {
                            panic!("checked dictionary output")
                        };
                        if key {
                            **out_key = Type::Prim(Prim::Z);
                        } else {
                            **output = Type::Prim(Prim::B);
                        }
                        assert!(MapSite::admit(&forged, origin).is_none());
                    }
                }
                _ => panic!("collection regression must cover tables and dictionaries"),
            }
        }
        assert_eq!((tables, dictionaries), (2, 1));
    }

    #[test]
    fn constructor_map_aliases_recheck_exact_operation_evidence_and_carrier() {
        let source = include_str!("../../../../tests/fixtures/consummatio/constructor-map.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let mut operations = Vec::new();
        for (index, node) in source.arena.iter().enumerate() {
            let ExprKind::Call(Target::Builtin(operation @ (CoreOp::OptMap | CoreOp::ResMap)), _) =
                node.kind
            else {
                continue;
            };
            let origin = ExprId(index);
            assert!(MapSite::admit(source, origin).is_some());
            if !operations.contains(&operation) {
                operations.push(operation);
            }
            for foreign in [CoreOp::SeqBind, CoreOp::ResMapErr] {
                let mut forged = source.clone();
                forged.arena[index].evidence = Some(Operation::Builtin(
                    crate::builtins::for_operation(foreign)
                        .unwrap()
                        .canonical
                        .into(),
                ));
                assert!(MapSite::admit(&forged, origin).is_none());
            }
            let mut forged = source.clone();
            let ExprKind::Call(target, _) = &mut forged.arena[index].kind else {
                unreachable!()
            };
            *target = Target::Builtin(match operation {
                CoreOp::OptMap => CoreOp::ResMap,
                CoreOp::ResMap => CoreOp::OptMap,
                _ => unreachable!(),
            });
            assert!(MapSite::admit(&forged, origin).is_none());
            forged.arena[index].evidence = Some(Operation::Builtin(
                crate::builtins::for_operation(match operation {
                    CoreOp::OptMap => CoreOp::ResMap,
                    CoreOp::ResMap => CoreOp::OptMap,
                    _ => unreachable!(),
                })
                .unwrap()
                .canonical
                .into(),
            ));
            assert!(MapSite::admit(&forged, origin).is_none());
        }
        assert_eq!(operations.len(), 2);
    }
}
