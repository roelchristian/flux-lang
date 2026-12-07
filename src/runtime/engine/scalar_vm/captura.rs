//! Use the checked reference-independent callable primitives, not Eval::eval.
use super::super::call_args::CallArgs;
use super::{
    native_demand::{CallbackSignature, NativeFamily, NativeRequest, NativeStep},
    numerical_demand::{prepare_numerical, NumericalArgs},
    *,
};
use crate::core::operation::{ContextForm, ContextMethod};
use crate::hir::{
    executable::{
        equivalent_type, method_signature, AxisReductionSite, CollectionReference,
        EmptyQueryApplication, EmptyQueryMapper, EmptyQueryMapperApplication,
        EmptyQuerySuffixApplication, EmptyTableObserver, NativeCallableContract, NativePrefixSite,
        NominalStructureSite, QueryPlanAnchor, QuerySite, TableValueKind,
    },
    CoreOp, ExprNode,
};
use crate::hir_eval::relational::query::{
    checked_user_predicate, retained_filter_predicate, retained_sort_key,
};
use crate::hir_eval::value::{function, native_template, BoundArgs, CallableOrigin, Fun};

/// Resolve the live callable epoch and residual signature, not merely an
/// equal source body number or a declared value tag. Both ordinary dynamic
/// invocation and native-demand callbacks use this check.
pub(super) fn checked_user_callable(
    image: &Image,
    program: &HirProgram,
    descriptors: Option<&crate::hir::CallableDescriptors>,
    callable: &V,
    signature: &Type,
    span: Span,
) -> R<(FunctionId, u16)> {
    checked_user_callable_at(image, program, descriptors, callable, signature, None, span)
}

fn checked_user_callable_at(
    image: &Image,
    program: &HirProgram,
    descriptors: Option<&crate::hir::CallableDescriptors>,
    callable: &V,
    signature: &Type,
    at: Option<Pc>,
    span: Span,
) -> R<(FunctionId, u16)> {
    use super::super::evidence::result_type;
    use crate::hir::executable::signature_instance_in;

    let invalid = || {
        invariant(
            span,
            "dynamic VM callable has no verified body or signature",
        )
    };
    let V::Fun(fun) = callable else {
        return Err(invalid());
    };
    let Function::User { descriptor, .. } = &fun.code else {
        return Err(invalid());
    };
    let checked = descriptors
        .and_then(|items| items.get(&descriptor.body))
        .ok_or_else(invalid)?;
    let function = image.body(descriptor.body).ok_or_else(invalid)?;
    let bound = fun.bound.as_ref().map_or(0, |prefix| prefix.values.len());
    if !Rc::ptr_eq(descriptor, checked)
        || bound >= descriptor.formals.len()
        || if !image.code.functions[function.0 as usize].has_signature_evidence() {
            !equivalent_type(result_type(&descriptor.declared, bound), signature)
        } else {
            !image.code.generic_calls()
                || !signature_instance_in(
                    Some(program),
                    result_type(&descriptor.declared, bound),
                    signature,
                )
        }
        || fun.instance.as_ref().is_some_and(|actual| {
            !(equivalent_type(actual, signature)
                || image.code.generic_calls()
                    && crate::hir::executable::equivalent_value_template(program, actual, signature)
                // A factory and its immediate caller can give the same
                // unfilled column type different names.
                || at.is_some_and(|at| {
                    bound == 0
                        && image.code.deferred_extension_return(at, function).is_some()
                        && actual.find_map(Type::variable_id).is_some()
                        && signature.find_map(Type::variable_id).is_some()
                        && signature_instance_in(Some(program), actual, signature)
                        && signature_instance_in(Some(program), signature, actual)
                }))
        })
    {
        return Err(invalid());
    }
    Ok((function, u16::try_from(bound).map_err(|_| invalid())?))
}

fn query_plan_reference(operation: CoreOp, signature: &Type) -> bool {
    operation.deferred_query()
        && crate::builtins::for_operation(operation).is_some_and(|spec| {
            super::super::evidence::result_type(signature, spec.arity)
                .query_row()
                .is_some()
        })
}

fn native_template_source(
    program: &HirProgram,
    origin: ExprId,
    operation: CoreOp,
) -> Option<&ExprNode> {
    program.arena.get(origin.0).filter(|node| {
        matches!(node.kind, ExprKind::Reference(Target::Builtin(op)) if op == operation)
            && node.callee_type.is_none()
            && node.lift_mode.is_none()
    })
}

fn pending_native_arity(operation: CoreOp, signature: &Type) -> Option<usize> {
    let arity = usize::from(NativePrefixSite::arity(operation)?);
    (!matches!(operation, CoreOp::Take | CoreOp::Drop | CoreOp::Slice)
        || matches!(
            super::super::evidence::result_type(signature, arity),
            Type::Table(_)
        ))
    .then_some(arity)
}

fn closed_limit_reference(program: &HirProgram, template: &ExprNode) -> bool {
    use crate::hir::executable::NativeCallableContract;

    template.table_schema.is_some()
        && template
            .ty
            .find_map(Type::constructor_variable_id)
            .is_none()
        && template.table_schema == program.instance_schema(&template.ty)
        && NativeCallableContract::admit_reference(
            Some(program),
            CoreOp::QueryLimit,
            &template.ty,
            template.table_schema.as_deref(),
            false,
        ) == Some(NativeCallableContract::DeferredConstructor)
}

fn retained_native_types(bound: &BoundArgs, arity: usize) -> Option<&[Type]> {
    (!bound.types.is_empty()
        && bound.types.len() == bound.values.len()
        && bound.types.len() < arity
        && bound
            .types
            .iter()
            .all(|prefix| prefix.find_map(Type::variable_id).is_none()))
    .then_some(&bound.types)
}

fn signature_with_prefix(prefix: &[Type], residual: &Type) -> Type {
    prefix.iter().rev().fold(residual.clone(), |output, input| {
        Type::Fun(Box::new(input.clone()), Box::new(output))
    })
}

/// A startup template retains the declared type. A verified read supplies a
/// concrete instance before native application. An intervening alias can
/// retain a renamed template with its own checked restrictions.
pub(super) fn instantiate_native_reference(
    program: &HirProgram,
    value: V,
    instance: impl FnOnce() -> Option<Type>,
    span: Span,
) -> R<V> {
    use crate::hir::executable::{equivalent_type, signature_instance_in, NativeCallableContract};

    let V::Fun(fun) = &value else {
        return Ok(value);
    };
    let Function::Core(operation, declared, schema) = &fun.code else {
        return Ok(value);
    };
    let invalid = || invariant(span, "invalid instance of a native callable template");
    let residual_template = if let CallableOrigin::NativeTemplate(origin) = fun.origin {
        if !native_template_source(program, origin, *operation)
            .is_some_and(|node| node.ty == *declared && node.table_schema == *schema)
        {
            return Err(invalid());
        }
        true
    } else {
        false
    };
    if residual_template && *operation == CoreOp::QueryFilter && fun.bound.is_some() {
        let signature = instance().ok_or_else(invalid)?;
        retained_filter_predicate(program, fun, &signature).ok_or_else(invalid)?;
        // Saturation owns the copied argument packet. A read of this alias
        // leaves its generic callback and original backing intact.
        return Ok(value);
    }
    if residual_template && *operation == CoreOp::QuerySort {
        let signature = instance().ok_or_else(invalid)?;
        retained_sort_key(program, fun, &signature).ok_or_else(invalid)?;
        return Ok(value);
    }
    let retained_type = if let Some(bound) = &fun.bound {
        if !residual_template {
            return Ok(value);
        }
        let arity = pending_native_arity(*operation, declared).ok_or_else(invalid)?;
        let prefix = retained_native_types(bound, arity).ok_or_else(invalid)?;
        if fun.instance.is_none() {
            return Err(invalid());
        }
        Some(prefix)
    } else {
        None
    };
    let admissible = |signature: &Type, layout: Option<&crate::hir::TableSchema>, template| {
        let contract = NativeCallableContract::admit_reference(
            Some(program),
            *operation,
            signature,
            layout,
            template,
        );
        if residual_template {
            return contract.is_some_and(|contract| {
                contract.admits_template_layout()
                    || contract == NativeCallableContract::Leaf
                        && (NativeCallableContract::residual_carrier_operation(*operation)
                            || *operation == CoreOp::Count
                                && layout.is_none()
                                && matches!(signature, Type::Fun(input, _) if matches!(input.as_ref(), Type::Table(_))))
            });
        }
        contract.is_some_and(|contract| layout.is_none() || contract.admits_template_layout())
            || template
                && layout.is_none()
                && (NativeCallableContract::numeric_math_template(*operation, signature, |_| true)
                    || NativeCallableContract::numeric_reduction_template(
                        *operation,
                        signature,
                        |_| true,
                    ))
            || CollectionReference::admit(program, *operation, signature, layout, None).is_some()
    };
    if declared.find_map(Type::variable_id).is_none()
        || !residual_template && !admissible(declared, schema.as_deref(), true)
    {
        return Ok(value);
    }
    let Some(instance) = instance() else {
        return Err(invariant(
            span,
            "native callable template lost its verified type",
        ));
    };
    let symbolic = instance.find_map(Type::variable_id).is_some();
    if symbolic && !residual_template {
        return Ok(value);
    }
    let fits = |pattern: &Type, actual: &Type| {
        signature_instance_in(residual_template.then_some(program), pattern, actual)
    };
    let whole = retained_type.map(|prefix| signature_with_prefix(prefix, &instance));
    let checked = whole.as_ref().unwrap_or(&instance);
    let alias_matches = |existing: &Type| {
        if let Some(prefix) = retained_type {
            // The earlier alias must agree with the same retained argument.
            // Comparing just the remaining arrow can lose a repeated row.
            return fits(declared, &signature_with_prefix(prefix, existing))
                && (equivalent_type(existing, &instance)
                    || existing.find_map(Type::variable_id).is_some()
                        && fits(existing, &instance));
        }
        equivalent_type(existing, declared)
            || equivalent_type(existing, &instance)
            || existing.find_map(Type::variable_id).is_some()
                && fits(declared, existing)
                && fits(existing, &instance)
    };
    if fun
        .instance
        .as_ref()
        .is_some_and(|existing| !alias_matches(existing))
        || !fits(declared, checked)
    {
        return Err(invalid());
    }
    if symbolic {
        return Ok(value);
    }
    let instance_schema = if schema.is_some() || query_plan_reference(*operation, checked) {
        Some(program.instance_schema(checked).ok_or_else(|| {
            invariant(
                span,
                "native callable instance lost its verified table schema",
            )
        })?)
    } else if residual_template {
        program.instance_schema(checked)
    } else {
        None
    };
    if !admissible(checked, instance_schema.as_deref(), false) {
        return Err(invalid());
    }
    if let Some(signature) = whole {
        return Ok(V::Fun(Rc::new(crate::hir_eval::value::Fun {
            code: Function::Core(*operation, signature, instance_schema),
            bound: fun.bound.clone(),
            origin: CallableOrigin::None,
            instance: Some(instance),
        })));
    }
    Ok(crate::hir_eval::value::function_with_context(
        Function::Core(*operation, instance, instance_schema),
        fun.context_origin(),
    ))
}

/// A native value call uses the same complete contract for a direct dynamic
/// application and for a native-demand callback. Neither a matching runtime
/// tag nor a partial prefix grants permission to invoke authored code.
pub(super) fn checked_native_core_callable(
    program: Option<&HirProgram>,
    callable: &V,
    signature: &Type,
    span: Span,
) -> R<bool> {
    checked_core_callable(program, callable, signature, false, span)
}

fn check_empty_table_observer(
    program: &HirProgram,
    observer: EmptyTableObserver,
    (callable, argument): (&V, &V),
    signature: &Type,
    actual_input: &Type,
    span: Span,
) -> R<()> {
    use crate::hir::executable::{equivalent_type, signature_instance_in};

    let invalid = || invariant(span, "table observer lost its verified call");
    let (V::Fun(fun), Type::Fun(input, output)) = (callable, signature) else {
        return Err(invalid());
    };
    let Function::Core(operation, declared, schema) = &fun.code else {
        return Err(invalid());
    };
    let source = native_template_source(program, observer.reference, observer.operation)
        .ok_or_else(invalid)?;
    let fits =
        |pattern: &Type, actual: &Type| signature_instance_in(Some(program), pattern, actual);
    let verified_table = match observer.table_kind() {
        Some(kind) => empty_extension::matches_observed(program, kind, actual_input, argument),
        None => matches!((actual_input, argument), (Type::Table(row), V::Table(table))
            if table.matches_schema_instance(program, row)),
    };
    if *operation != observer.operation
        || !matches!(fun.origin, CallableOrigin::None)
        || fun.bound.is_some()
        || !observer.admits_signature(input, output)
        || source.table_schema != program.instance_schema(&source.ty)
        || *schema != program.instance_schema(signature)
        || !fits(&source.ty, declared)
        || !fits(declared, signature)
        || fun
            .instance
            .as_ref()
            .is_some_and(|earlier| !fits(earlier, signature))
        || !equivalent_type(input, actual_input)
        || !verified_table
    {
        return Err(invalid());
    }
    Ok(())
}

fn checked_unbound_native_reference<'a>(
    program: &HirProgram,
    (reference, expected): (ExprId, CoreOp),
    callable: &'a V,
    signature: &Type,
) -> Option<&'a Rc<Fun>> {
    use crate::hir::executable::signature_instance_in;

    let V::Fun(fun) = callable else {
        return None;
    };
    let Function::Core(operation, declared, schema) = &fun.code else {
        return None;
    };
    let source = native_template_source(program, reference, expected)?;
    let fits = |pattern, actual| signature_instance_in(Some(program), pattern, actual);
    // A generic Run reference can close its arrow without acquiring a
    // layout. Its exact plan ticket checks the materialized layout instead.
    let layout_matches = *schema == program.instance_schema(declared)
        || expected == CoreOp::QueryMaterialize
            && schema.is_none()
            && source.table_schema.is_none()
            && source.ty.find_map(Type::variable_id).is_some();
    let origin_matches = match fun.origin {
        CallableOrigin::None => true,
        CallableOrigin::NativeTemplate(origin) => {
            expected == CoreOp::QueryFilter
                && origin == reference
                && source.ty == *declared
                && source.table_schema == *schema
        }
        CallableOrigin::Context(_) => false,
    };
    (*operation == expected
        && origin_matches
        && fun.bound.is_none()
        && layout_matches
        && fits(&source.ty, declared)
        && fits(declared, signature)
        && fun.instance.as_ref().is_none_or(|ty| fits(ty, signature)))
    .then_some(fun)
}

fn check_empty_query_limit(
    program: &HirProgram,
    (reference, prefix): (ExprId, ExprId),
    callable: &V,
    signature: &Type,
    span: Span,
) -> R<()> {
    use crate::hir::executable::signature_instance_in;

    let invalid = || invariant(span, "empty query lost its verified Limit prefix");
    let source =
        native_template_source(program, reference, CoreOp::QueryLimit).ok_or_else(invalid)?;
    let prefix = program.arena.get(prefix.0).ok_or_else(invalid)?;
    let ExprKind::Call(Target::Builtin(CoreOp::Apply), operands) = &prefix.kind else {
        return Err(invalid());
    };
    let [_, count] = operands.as_slice() else {
        return Err(invalid());
    };
    let natural = Type::Prim(Prim::N);
    let V::Fun(fun) = callable else {
        return Err(invalid());
    };
    let Function::Core(CoreOp::QueryLimit, declared, schema) = &fun.code else {
        return Err(invalid());
    };
    let retained = fun
        .bound
        .as_deref()
        .and_then(|args| retained_native_types(args, 2))
        .filter(|types| *types == std::slice::from_ref(&natural))
        .ok_or_else(invalid)?;
    let fits =
        |pattern: &Type, actual: &Type| signature_instance_in(Some(program), pattern, actual);
    let whole = signature_with_prefix(retained, signature);
    if prefix.lift_mode.is_some()
        || prefix.callee_type.is_some()
        || program.node(*count).ty != natural
        || !fits(&prefix.ty, signature)
        || !fits(&source.ty, &whole)
    {
        return Err(invalid());
    }
    match fun.origin {
        CallableOrigin::NativeTemplate(origin)
            if origin == reference
                && *declared == source.ty
                && *schema == source.table_schema
                && fun.instance.as_ref().is_some_and(|earlier| {
                    fits(&source.ty, &signature_with_prefix(retained, earlier))
                        && fits(earlier, signature)
                }) =>
        {
            Ok(())
        }
        CallableOrigin::None
            if signature.find_map(Type::variable_id).is_none()
                && !checked_native_core_callable(Some(program), callable, signature, span)? =>
        {
            Ok(())
        }
        _ => Err(invalid()),
    }
}

pub(super) fn checked_query_suffix_application(
    program: &HirProgram,
    proof: EmptyQuerySuffixApplication,
    callable: &V,
    signature: &Type,
    (arguments, inputs): (&[V], &[Type]),
    result: &Type,
) -> bool {
    use crate::hir::executable::signature_instance_in;

    let operation = proof.operation;
    if !matches!(
        operation,
        CoreOp::QueryDistinct
            | CoreOp::QuerySort
            | CoreOp::QuerySortAsc
            | CoreOp::QuerySortDesc
            | CoreOp::QuerySelect
            | CoreOp::QueryFilter
            | CoreOp::QueryAggregate
            | CoreOp::QueryWindow
            | CoreOp::QueryReshape
    ) {
        return false;
    }
    let Some(spec) = crate::builtins::for_operation(operation) else {
        return false;
    };
    let (bound, width) = (usize::from(proof.bound), usize::from(proof.width));
    if width == 0
        || bound + width > spec.arity
        || proof.saturated() != (bound + width == spec.arity)
        || arguments.len() != width
        || inputs.len() != width
    {
        return false;
    }

    let Some(reference) = native_template_source(program, proof.reference, operation) else {
        return false;
    };
    let V::Fun(fun) = callable else {
        return false;
    };
    let Function::Core(live_operation, declared, schema) = &fun.code else {
        return false;
    };
    let (retained, retained_types) = match fun.bound.as_deref() {
        None if bound == 0 => (&[][..], &[][..]),
        Some(retained)
            if bound != 0 && retained.values.len() == bound && retained.types.len() == bound =>
        {
            (retained.values.as_slice(), retained.types.as_slice())
        }
        _ => return false,
    };
    let fits =
        |pattern: &Type, actual: &Type| signature_instance_in(Some(program), pattern, actual);
    let same = |first: &Type, second: &Type| {
        equivalent_type(first, second) || fits(first, second) && fits(second, first)
    };
    let admits = |signature: &Type, layout: Option<&crate::hir::TableSchema>| {
        NativeCallableContract::admit_reference(Some(program), operation, signature, layout, true)
            == Some(NativeCallableContract::DeferredConstructor)
    };
    let retained_key = if operation == CoreOp::QuerySort
        && matches!(fun.origin, CallableOrigin::NativeTemplate(origin) if origin == proof.reference)
    {
        retained_sort_key(program, fun, signature)
    } else {
        None
    };
    let whole;
    let checked = if retained_types.is_empty() {
        signature
    } else if let Some(key) = &retained_key {
        whole = method_signature(std::iter::once(key).chain(&retained_types[1..]), signature);
        &whole
    } else {
        whole = signature_with_prefix(retained_types, signature);
        &whole
    };
    let origin_matches = match fun.origin {
        CallableOrigin::None => true,
        CallableOrigin::NativeTemplate(origin) => {
            origin == proof.reference
                && (retained_key.is_some()
                    || operation == CoreOp::QueryFilter
                        && bound == 0
                        && width == 2
                        && *declared == reference.ty
                        && *schema == reference.table_schema)
        }
        _ => false,
    };
    if *live_operation != operation
        || !origin_matches
        || reference.table_schema != program.instance_schema(&reference.ty)
        || *schema != program.instance_schema(declared)
        || !admits(&reference.ty, reference.table_schema.as_deref())
        || !admits(checked, None)
        || !fits(&reference.ty, declared)
        || !fits(declared, checked)
        || !fun
            .instance
            .as_ref()
            .map_or(bound == 0, |live| same(live, signature))
    {
        return false;
    }

    let mut residual = signature;
    for actual in inputs {
        let Type::Fun(expected, remaining) = residual else {
            return false;
        };
        if !equivalent_type(expected, actual) {
            return false;
        }
        residual = remaining;
    }
    equivalent_type(residual, result)
        && retained
            .iter()
            .zip(retained_types)
            .chain(arguments.iter().zip(inputs))
            .enumerate()
            .all(|(index, (value, ty))| {
                if index + 1 == spec.arity {
                    matches!((value, ty.query_row()), (V::Query(plan), Some(row))
                        if same(row, plan.row_type()))
                } else if index == 0 || operation == CoreOp::QueryAggregate {
                    matches!((value, ty), (V::Fun(_), Type::Fun(..)))
                } else {
                    operation == CoreOp::QuerySort
                        && matches!((value, ty), (V::Bool(_), Type::Prim(Prim::B)))
                }
            })
}

fn matches_empty_query_mapper(
    program: &HirProgram,
    mapper: EmptyQueryMapper,
    value: &V,
    signature: &Type,
) -> bool {
    let V::Fun(callback) = value else {
        return false;
    };
    if callback.bound.is_some() {
        return false;
    }
    match (mapper, &callback.code) {
        (EmptyQueryMapper::User(body), Function::User { descriptor, .. }) => {
            descriptor.body == body && checked_user_predicate(program, callback, signature)
        }
        (EmptyQueryMapper::Projection(reference), Function::Projection(field, slot)) => {
            program.arena.get(reference.0).is_some_and(|node| {
                matches!(&node.kind, ExprKind::Reference(Target::Projection(name)) if name == field)
                    && *slot == program.record_slot(reference)
                    && crate::hir::executable::signature_instance_in(
                        Some(program),
                        &node.ty,
                        signature,
                    )
            })
        }
        _ => false,
    }
}

fn checked_empty_query_mapper_prefix(
    program: &HirProgram,
    proof: EmptyQueryMapperApplication,
    source: ExprId,
    argument: &V,
    signature: &Type,
) -> bool {
    let Type::Fun(mapper, residual) = signature else {
        return false;
    };
    let Type::Fun(input, output) = residual.as_ref() else {
        return false;
    };
    proof.prefix == source
        && proof.operands(program).is_some()
        && proof.admits_signature(program, mapper, input, output)
        && matches_empty_query_mapper(program, proof.mapper, argument, mapper)
}

fn checked_empty_query_mapper_saturation(
    program: &HirProgram,
    proof: EmptyQueryMapperApplication,
    callable: &V,
    argument: &V,
    signature: &Type,
) -> Option<bool> {
    use crate::hir::executable::signature_instance_in;

    let (V::Fun(fun), V::Query(plan), Type::Fun(input, output)) = (callable, argument, signature)
    else {
        return None;
    };
    let Function::Core(operation, declared, schema) = &fun.code else {
        return None;
    };
    let reference = native_template_source(program, proof.reference, proof.operation)?;
    let [prefix_callee, mapper_operand] = proof.operands(program)?;
    let prefix = program.arena.get(proof.prefix.0)?;
    let bound = fun.bound.as_deref()?;
    let ([mapper], [mapper_type]) = (bound.values.as_slice(), bound.types.as_slice()) else {
        return None;
    };
    let whole = signature_with_prefix(&bound.types, signature);
    let fits =
        |pattern: &Type, actual: &Type| signature_instance_in(Some(program), pattern, actual);
    let retained_filter = match fun.origin {
        CallableOrigin::None => false,
        CallableOrigin::NativeTemplate(origin)
            if proof.operation == CoreOp::QueryFilter
                && origin == proof.reference
                && retained_filter_predicate(program, fun, signature).is_some() =>
        {
            true
        }
        _ => return None,
    };
    (*operation == proof.operation
        && *schema == program.instance_schema(declared)
        && fits(&reference.ty, declared)
        && fits(declared, &whole)
        && fits(&program.node(prefix_callee).ty, &whole)
        && fits(&program.node(mapper_operand).ty, mapper_type)
        && fits(&prefix.ty, signature)
        && fun
            .instance
            .as_ref()
            .is_some_and(|earlier| fits(earlier, signature))
        && plan.matches_row(input.query_row()?)
        && proof.admits_signature(program, mapper_type, input, output)
        && matches_empty_query_mapper(program, proof.mapper, mapper, mapper_type))
    .then_some(retained_filter)
}

pub(super) fn checked_native_prefix_result(
    program: &HirProgram,
    value: V,
    template: ExprId,
    signature: Type,
    span: Span,
) -> R<V> {
    let invalid = || invariant(span, "native prefix return lost its verified producer");
    let V::Fun(fun) = &value else {
        return Err(invalid());
    };
    let Function::Core(operation, declared, _) = &fun.code else {
        return Err(invalid());
    };
    if *operation == CoreOp::QueryFilter
        && matches!(fun.origin, CallableOrigin::NativeTemplate(origin) if origin == template)
    {
        return instantiate_native_reference(program, value, || Some(signature), span);
    }
    let source = native_template_source(program, template, *operation).ok_or_else(invalid)?;
    if *operation == CoreOp::QuerySort && matches!(fun.origin, CallableOrigin::None) {
        if !crate::hir::executable::signature_instance_in(Some(program), &source.ty, declared) {
            return Err(invalid());
        }
        if signature.find_map(Type::variable_id).is_none() {
            // This invocation resolved the row before constructing the key.
            // Its one retained argument must satisfy the ordinary contract.
            if !fun
                .bound
                .as_deref()
                .is_some_and(|bound| matches!(bound.values.as_slice(), [V::Fun(_)]))
                || !checked_native_core_callable(Some(program), &value, &signature, span)?
            {
                return Err(invalid());
            }
            return Ok(value);
        }
        let V::Fun(mut prefix) = value else {
            unreachable!("checked Sort prefix")
        };
        let fun = Rc::make_mut(&mut prefix);
        fun.code = Function::Core(
            CoreOp::QuerySort,
            source.ty.clone(),
            source.table_schema.clone(),
        );
        fun.origin = CallableOrigin::NativeTemplate(template);
        retained_sort_key(program, fun, &signature).ok_or_else(invalid)?;
        return Ok(V::Fun(prefix));
    }
    let arity = pending_native_arity(*operation, &source.ty).ok_or_else(invalid)?;
    let prefix = fun
        .bound
        .as_deref()
        .and_then(|bound| retained_native_types(bound, arity))
        .ok_or_else(invalid)?;
    if !matches!(&signature, Type::Fun(..))
        || !crate::hir::executable::signature_instance_in(
            Some(program),
            &source.ty,
            &signature_with_prefix(prefix, &signature),
        )
    {
        return Err(invalid());
    }
    match fun.origin {
        CallableOrigin::NativeTemplate(origin) if origin == template => {
            instantiate_native_reference(program, value, || Some(signature), span)
        }
        CallableOrigin::None
            if crate::hir::executable::signature_instance_in(
                Some(program),
                &source.ty,
                declared,
            ) && !checked_native_core_callable(Some(program), &value, &signature, span)? =>
        {
            Ok(value)
        }
        _ => Err(invalid()),
    }
}

/// Only a complete consumer scheduler can use this proof. Ordinary native
/// applications still reject a saturated fold as an immediate value call.
fn checked_fold_callback(callable: &V, signature: &Type, span: Span) -> R<bool> {
    let V::Fun(fun) = callable else {
        return Ok(false);
    };
    if !matches!(fun.code, Function::Core(op, ..) if op.stream_fold_seed().is_some())
        || fun
            .bound
            .as_ref()
            .is_none_or(|bound| bound.values.len() != 2)
    {
        return Ok(false);
    }
    checked_core_callable(None, callable, signature, true, span)?;
    Ok(true)
}

fn is_saturated_eager_map(callable: &V) -> bool {
    matches!(callable, V::Fun(fun)
        if fun.bound.is_some()
            && matches!(&fun.code, Function::Core(operation, declared, None)
                if crate::hir::executable::eager_map_reference(*operation, declared)))
}

pub(super) fn is_saturated_action_map(callable: &V) -> bool {
    matches!(callable, V::Fun(fun)
        if fun.context_origin().is_none()
            && fun.bound.is_some()
            && matches!(&fun.code, Function::Core(CoreOp::ActionMap, declared, None)
                if crate::hir::executable::action_map_reference(declared)))
}

fn checked_core_callable(
    program: Option<&HirProgram>,
    callable: &V,
    signature: &Type,
    demand_continuation: bool,
    span: Span,
) -> R<bool> {
    use super::super::evidence::{fun_arg, result_type};
    use crate::hir::executable::{ContextSite, NativeCallableContract};
    let invalid = || {
        invariant(
            span,
            "native callable has no checked immediate-value contract",
        )
    };
    let V::Fun(fun) = callable else {
        return Err(invalid());
    };
    let Function::Core(operation, declared, schema) = &fun.code else {
        return Err(invalid());
    };
    if matches!(fun.origin, CallableOrigin::NativeTemplate(_)) {
        return (signature.find_map(Type::variable_id).is_none()
            && program.is_some_and(|program| {
                retained_filter_predicate(program, fun, signature).is_some()
            }))
        .then_some(false)
        .ok_or_else(invalid);
    }
    let spec = crate::builtins::for_operation(*operation).ok_or_else(invalid)?;
    let prefix = fun.bound.as_ref();
    let count = prefix.map_or(0, |bound| bound.values.len());
    let partial = count + 1 < spec.arity;
    let verified_fold = (partial || demand_continuation)
        && operation.stream_fold_seed().is_some()
        && declared.find_map(Type::variable_id).is_none()
        && crate::hir::executable::StreamSite::fold_reference(*operation, declared).is_some();
    let verified_map = (partial || demand_continuation)
        && schema.is_none()
        && (crate::hir::executable::eager_map_reference(*operation, declared)
            || *operation == CoreOp::ActionMap
                && fun.context_origin().is_none()
                && crate::hir::executable::action_map_reference(declared));
    let symbolic = declared.find_map(Type::variable_id).is_some();
    let query_terminal = matches!(operation, CoreOp::QueryMaterialize | CoreOp::QueryProfile);
    let verified_collection = (partial || demand_continuation)
        && (!symbolic || query_terminal)
        && program.is_some_and(|program| {
            CollectionReference::admit(program, *operation, declared, schema.as_deref(), None)
                .is_some()
        });
    // These readers inspect only the carrier or its checked schema. Query
    // constructors retain callbacks; terminals use a separate demand lane.
    let symbolic_reference = symbolic
        && (operation.deferred_query()
            || *operation == CoreOp::TableSchemaInfo
            || *operation == CoreOp::Count
                && matches!(declared, Type::Fun(input, _) if matches!(input.as_ref(), Type::Seq(_) | Type::Table(_))))
        && NativeCallableContract::admit_reference(
            program,
            *operation,
            declared,
            schema.as_deref(),
            true,
        )
        .is_some();
    let same = |a: &Type, b: &Type| {
        equivalent_type(a, b)
            || (symbolic_reference || verified_collection && query_terminal)
                && program.is_some_and(|program| {
                    crate::hir::executable::equivalent_value_template(program, a, b)
                })
    };
    if count >= spec.arity
        || !verified_fold
            && !verified_map
            && !verified_collection
            && !symbolic_reference
            && !NativeCallableContract::admit_reference(
                program,
                *operation,
                declared,
                schema.as_deref(),
                false,
            )
            .is_some_and(|contract| {
                contract != NativeCallableContract::InertContext
                    || program
                        .zip(fun.context_origin())
                        .is_some_and(|(source, origin)| {
                            ContextSite::admit_reference_instance(
                                source, origin, *operation, declared,
                            )
                            .is_some()
                        })
            })
        || !same(result_type(declared, count), signature)
        || fun
            .instance
            .as_ref()
            .is_some_and(|actual| !same(actual, signature))
        || prefix.is_some_and(|bound| {
            bound.types.len() != count
                || bound.types.iter().enumerate().any(|(index, actual)| {
                    !fun_arg(declared, index).is_some_and(|expected| {
                        crate::hir::executable::equivalent_type(expected, actual)
                    })
                })
        })
    {
        return Err(invalid());
    }
    Ok(partial)
}

pub(super) enum CoreDemand {
    StreamFold,
    Map,
    Collection(CollectionReference),
}

pub(super) fn nominal_structure_args(
    args: CallArgs<V>,
    inputs: CallArgs<Type>,
    identity_item: Option<Type>,
    span: Span,
) -> R<(CallArgs<V>, CallArgs<Type>)> {
    let Some(item) = identity_item else {
        return Ok((args, inputs));
    };
    let (CallArgs::Unary([source]), CallArgs::Unary([source_type])) = (args, inputs) else {
        return Err(invariant(span, "invalid verified nominal Collect operands"));
    };
    let identity = Type::Fun(Box::new(item.clone()), Box::new(item));
    Ok((
        CallArgs::Binary([function(Function::Identity), source]),
        CallArgs::Binary([identity, source_type]),
    ))
}

/// Called only after checking the native contract, at an actual application.
/// A curried prefix constructs a function, not an action.
pub(super) fn saturated_host_constructor(callable: &V) -> bool {
    let V::Fun(fun) = callable else {
        return false;
    };
    let Function::Core(operation, ..) = fun.code else {
        return false;
    };
    !operation.action_combinator()
        && crate::builtins::for_operation(operation).is_some_and(|spec| {
            spec.effect == crate::builtins::Effect::ConstructAction
                && fun.bound.as_ref().map_or(0, |prefix| prefix.values.len()) + 1 == spec.arity
        })
}

/// Restrict initial dynamic ownership to callback-free, pure kernels. Other
/// instances are declined on image ingress, before evaluating any operand.
pub(super) fn injection(eval: &Eval<'_>, head: u32, env: usize) -> Option<CoreOp> {
    use super::super::evidence::ContextualMethod;
    match eval.contextual_method(CoreOp::ContextPure, head, env)? {
        ContextualMethod::Native(
            op @ (CoreOp::Present | CoreOp::ResultSuccess | CoreOp::SequencePure),
        ) => Some(op),
        _ => None,
    }
}

impl Machine<'_> {
    pub(super) fn checked_core_demand(
        &self,
        program: &HirProgram,
        callable: &V,
        signature: &Type,
        span: Span,
    ) -> R<Option<CoreDemand>> {
        if !self.image.code.generic_calls() {
            return Ok(None);
        }
        let V::Fun(fun) = callable else {
            return Ok(None);
        };
        let Function::Core(operation, declared, schema) = &fun.code else {
            return Ok(None);
        };
        if checked_fold_callback(callable, signature, span)? {
            return Ok(Some(CoreDemand::StreamFold));
        }
        if is_saturated_eager_map(callable) {
            if checked_core_callable(None, callable, signature, true, span)? {
                return Err(invariant(span, "invalid verified map saturation"));
            }
            return Ok(Some(CoreDemand::Map));
        }
        let bound = fun.bound.as_ref().map_or(0, |prefix| prefix.values.len());
        if crate::builtins::for_operation(*operation).is_some_and(|spec| bound + 1 == spec.arity) {
            if let Some(collection) =
                CollectionReference::admit(program, *operation, declared, schema.as_deref(), None)
            {
                checked_core_callable(Some(program), callable, signature, true, span)?;
                return Ok(Some(CoreDemand::Collection(collection)));
            }
        }
        Ok(None)
    }

    pub(super) fn prepare_core_demand(
        &self,
        eval: &mut Eval<'_>,
        demand: CoreDemand,
        (callable, argument): (V, V),
        signature: &Type,
        tail_target: bool,
        span: Span,
    ) -> R<(NativeFamily, NativeStep)> {
        match demand {
            CoreDemand::StreamFold => self
                .prepare_saturated_fold(
                    eval,
                    (callable, argument),
                    signature,
                    None,
                    tail_target,
                    span,
                )
                .map(|step| (NativeFamily::StreamFold, step)),
            CoreDemand::Map => Self::prepare_saturated_map(
                eval,
                (callable, argument),
                signature,
                tail_target,
                span,
            )
            .map(|step| (NativeFamily::Map, step)),
            CoreDemand::Collection(collection) => {
                let invalid = || invariant(span, "invalid verified collection saturation");
                let (V::Fun(fun), Type::Fun(input, output)) = (callable, signature) else {
                    return Err(invalid());
                };
                let origin = fun.context_origin();
                eval.record(Event::VmIndirectCall);
                if fun.bound.is_none() {
                    eval.begin_native_application(&fun, tail_target, span)?;
                    return match (collection, argument) {
                        (CollectionReference::StreamCollect, V::Stream(plan)) => {
                            eval.tick(span)?;
                            let step =
                                self.open_verified_stream(eval, &plan, (true, None), span)?;
                            Ok((NativeFamily::Stream, step))
                        }
                        (CollectionReference::QueryTerminal(operation), V::Query(plan)) => {
                            let row = match (operation, output.as_ref()) {
                                (CoreOp::QueryMaterialize, Type::Table(row)) => row,
                                (CoreOp::QueryProfile, _) => {
                                    input.query_row().ok_or_else(invalid)?
                                }
                                _ => return Err(invalid()),
                            };
                            let step =
                                self.prepare_generic_query(eval, operation, plan, row, span)?;
                            Ok((NativeFamily::Query, step))
                        }
                        (CollectionReference::NominalStructure(operation), source) => self
                            .prepare_nominal_structure_reference(
                                eval,
                                operation,
                                (
                                    CallArgs::unary(source),
                                    CallArgs::unary(input.as_ref().clone()),
                                ),
                                output,
                                None,
                                span,
                            ),
                        (CollectionReference::OrderedTraversal(operation), source) => {
                            let step = super::ordered_traversal::prepare(
                                eval,
                                (operation, origin),
                                (
                                    CallArgs::unary(source),
                                    CallArgs::unary(input.as_ref().clone()),
                                ),
                                output,
                                None,
                                span,
                            )?;
                            Ok((NativeFamily::OrderedTraversal, step))
                        }
                        _ => Err(invalid()),
                    };
                }
                let schema = match (&fun.code, collection) {
                    (Function::Core(_, _, schema), CollectionReference::Join(_)) => schema.clone(),
                    _ => None,
                };
                let crate::hir_eval::value::BoundArgs {
                    values,
                    mut types,
                    _memory,
                } = eval.prepare_native_saturation(fun, argument, input, tail_target, span)?;
                match collection {
                    CollectionReference::StreamCollect | CollectionReference::QueryTerminal(_) => {
                        Err(invalid())
                    }
                    CollectionReference::NominalStructure(operation) => self
                        .prepare_nominal_structure_reference(
                            eval,
                            operation,
                            (CallArgs::Owned(values), CallArgs::Owned(types)),
                            output,
                            Some(_memory),
                            span,
                        ),
                    CollectionReference::StructuralFold(operation) => {
                        super::structural_fold_demand::prepare(
                            eval,
                            operation,
                            (CallArgs::Owned(values), CallArgs::Owned(types)),
                            output,
                            Some(_memory),
                            span,
                        )
                    }
                    CollectionReference::OrderedTraversal(operation) => {
                        let step = super::ordered_traversal::prepare(
                            eval,
                            (operation, origin),
                            (CallArgs::Owned(values), CallArgs::Owned(types)),
                            output,
                            Some(_memory),
                            span,
                        )?;
                        Ok((NativeFamily::OrderedTraversal, step))
                    }
                    CollectionReference::Spectral => {
                        let step = super::spectral_demand::prepare_spectral(
                            eval,
                            &values,
                            Some(_memory),
                            span,
                        )?;
                        Ok((NativeFamily::Spectral, step))
                    }
                    CollectionReference::SeqBind => {
                        let [callback, V::Sequence(source)] =
                            <[V; 2]>::try_from(values).map_err(|_| invalid())?
                        else {
                            return Err(invalid());
                        };
                        let signature = types.into_iter().next().ok_or_else(invalid)?;
                        let step = super::seq_bind_demand::prepare_seq_bind(
                            eval,
                            (callback, source),
                            (signature, Some(_memory)),
                            span,
                        )?;
                        Ok((NativeFamily::SeqBind, step))
                    }
                    CollectionReference::SequenceApplicative => {
                        let signature = CallbackSignature::retained(types, 0, _memory, span)?;
                        let step =
                            super::sequence_applicative_demand::prepare_sequence_applicative(
                                eval,
                                CallArgs::Owned(values),
                                signature,
                                span,
                            )?;
                        Ok((NativeFamily::SequenceApplicative, step))
                    }
                    CollectionReference::ContextTraversal(operation, shape) => {
                        let [callback, source] =
                            <[V; 2]>::try_from(values).map_err(|_| invalid())?;
                        let signature = CallbackSignature::retained(types, 0, _memory, span)?;
                        let step = super::traversal_demand::prepare_context_traversal(
                            eval,
                            (operation, shape),
                            (callback, source),
                            signature,
                            span,
                        )?;
                        Ok((NativeFamily::Traversal, step))
                    }
                    CollectionReference::PartialContext(operation) => {
                        let step = super::partial_context_demand::prepare_partial_context(
                            eval,
                            operation,
                            CallArgs::Owned(values),
                            |index| CallbackSignature::retained(types, index, _memory, span),
                            span,
                        )?;
                        Ok((NativeFamily::PartialContext, step))
                    }
                    CollectionReference::Numerical(operation) => {
                        let step = prepare_numerical(
                            eval,
                            operation,
                            NumericalArgs::Stored {
                                values,
                                storage: _memory,
                            },
                            span,
                        )?;
                        Ok((NativeFamily::Numerical, step))
                    }
                    CollectionReference::SequenceReduction(operation) => {
                        let [reducer, V::Sequence(source)] =
                            <[V; 2]>::try_from(values).map_err(|_| invalid())?
                        else {
                            return Err(invalid());
                        };
                        let callback = types.into_iter().next().ok_or_else(invalid)?;
                        super::sequence_reduction_demand::prepare_sequence_reduction(
                            eval,
                            operation,
                            (reducer, source),
                            |_| (callback, Some(_memory)),
                            span,
                        )
                    }
                    CollectionReference::AxisReduction(operation) => {
                        let input = types.pop().ok_or_else(invalid)?;
                        let callback = types
                            .into_iter()
                            .nth(usize::from(!AxisReductionSite::implicit_axis(operation)))
                            .ok_or_else(invalid)?;
                        let step = super::axis_reduction_demand::prepare_axis_reduction(
                            eval,
                            operation,
                            &values,
                            |_| (callback, Some(_memory)),
                            |_| input,
                            span,
                        )?;
                        Ok((NativeFamily::AxisReduction, step))
                    }
                    CollectionReference::Pairwise(operation) => {
                        let [callback, left, right] =
                            <[V; 3]>::try_from(values).map_err(|_| invalid())?;
                        let signature = types.into_iter().next().ok_or_else(invalid)?;
                        let step = super::pairwise_demand::prepare_pairwise(
                            eval,
                            operation,
                            (callback, left, right),
                            |_| (signature, Some(_memory)),
                            span,
                        )?;
                        Ok((NativeFamily::Pairwise, step))
                    }
                    CollectionReference::CellMap(operation) => {
                        let signature = types.into_iter().rev().nth(1).ok_or_else(invalid)?;
                        let step = super::cell_map_demand::prepare_cell_map(
                            eval,
                            operation,
                            values,
                            |_| (signature, Some(_memory)),
                            span,
                        )?;
                        Ok((NativeFamily::CellMap, step))
                    }
                    CollectionReference::RankPair => {
                        let signature = types.into_iter().nth(1).ok_or_else(invalid)?;
                        let step = super::multi_input_demand::prepare_multi_input(
                            eval,
                            (CoreOp::ArrayRankPair, 2),
                            &values,
                            None,
                            |_| (signature, Some(_memory)),
                            span,
                        )?;
                        Ok((NativeFamily::MultiInput, step))
                    }
                    CollectionReference::Join(operation) => {
                        let step = super::join_demand::prepare_join(
                            eval,
                            operation,
                            values,
                            &types,
                            (output, schema.as_ref()),
                            Some(_memory),
                            span,
                        )?;
                        Ok((NativeFamily::Join, step))
                    }
                    CollectionReference::Filter(mode) => {
                        let [predicate, source] =
                            <[V; 2]>::try_from(values).map_err(|_| invalid())?;
                        let callback = types.into_iter().next().ok_or_else(invalid)?;
                        super::filter_demand::prepare_filter(
                            eval,
                            mode,
                            (predicate, source),
                            |_| (callback, Some(_memory)),
                            span,
                        )
                    }
                    CollectionReference::TableSelect => {
                        let [callback, source] =
                            <[V; 2]>::try_from(values).map_err(|_| invalid())?;
                        let signature = types.into_iter().next().ok_or_else(invalid)?;
                        let step = super::table_select_demand::prepare_table_select(
                            eval,
                            (callback, source),
                            |eval| eval.p.instance_schema(output),
                            |_| (signature, Some(_memory)),
                            span,
                        )?;
                        Ok((NativeFamily::TableSelect, step))
                    }
                    CollectionReference::RecordUpdate { optional } => {
                        let operands = <[V; 3]>::try_from(values).map_err(|_| invalid())?;
                        let callback = types.into_iter().nth(1).ok_or_else(invalid)?;
                        let step = super::record_update_demand::prepare_record_update(
                            eval,
                            optional,
                            operands,
                            |_| (callback, Some(_memory)),
                            span,
                        )?;
                        Ok((NativeFamily::RecordUpdate, step))
                    }
                    CollectionReference::Sort(operation) => {
                        let [selector, source] =
                            <[V; 2]>::try_from(values).map_err(|_| invalid())?;
                        let callback = types.into_iter().next().ok_or_else(invalid)?;
                        super::sort_demand::prepare_sort(
                            eval,
                            operation,
                            (selector, source),
                            (callback, Some(_memory)),
                            span,
                        )
                    }
                    CollectionReference::Group(operation) => {
                        let step = super::group_demand::prepare_group(
                            eval,
                            operation,
                            CallArgs::Owned(values),
                            CallArgs::Owned(types),
                            output,
                            Some(_memory),
                            span,
                        )?;
                        Ok((NativeFamily::Group, step))
                    }
                    CollectionReference::GroupSummary(operation) => {
                        let step = super::group_summary_demand::prepare_group_summary(
                            eval,
                            operation,
                            &values,
                            &types,
                            output,
                            Some(_memory),
                            span,
                        )?;
                        Ok((NativeFamily::GroupSummary, step))
                    }
                    CollectionReference::TableReshape(operation) => {
                        let schema = eval.p.instance_schema(output);
                        let step = super::table_reshape_demand::prepare_table_reshape(
                            eval,
                            operation,
                            CallArgs::Owned(values),
                            CallArgs::Owned(types),
                            schema.as_ref(),
                            Some(_memory),
                            span,
                        )?;
                        Ok((NativeFamily::TableReshape, step))
                    }
                    CollectionReference::WindowMap(operation) => {
                        let input = types.pop().ok_or_else(invalid)?;
                        let signature = types.pop().ok_or_else(invalid)?;
                        let step = match Self::stage_windows(eval, operation, values, output, span)?
                        {
                            super::map_demand::WindowInput::Builtin(value) => {
                                eval.record(Event::VmOwnedMap);
                                NativeStep::Done(value)
                            }
                            super::map_demand::WindowInput::Slices(callback, windows) => {
                                Self::prepare_eager_map(
                                    eval,
                                    CoreOp::Map,
                                    (callback, windows),
                                    (
                                        signature,
                                        Type::Seq(Box::new(input)),
                                        output.as_ref().clone(),
                                    ),
                                    Some(_memory),
                                    span,
                                )?
                            }
                        };
                        Ok((NativeFamily::Map, step))
                    }
                    CollectionReference::WindowColumn(operation) => {
                        let step = super::window_column_demand::prepare_window_column(
                            eval,
                            operation,
                            CallArgs::Owned(values),
                            CallArgs::Owned(types),
                            output.as_ref().clone(),
                            Some(_memory),
                            span,
                        )?;
                        Ok((NativeFamily::WindowColumn, step))
                    }
                }
            }
        }
    }

    fn prepare_nominal_structure_reference(
        &self,
        eval: &Eval<'_>,
        operation: CoreOp,
        (args, inputs): (CallArgs<V>, CallArgs<Type>),
        output: &Type,
        argument_storage: Option<crate::hir_eval::resources::MemoryReservation>,
        span: Span,
    ) -> R<(NativeFamily, NativeStep)> {
        let (role, method, identity) =
            NominalStructureSite::live_selection(eval.p, operation, &inputs, output)
                .ok_or_else(|| invariant(span, "invalid verified nominal structural reference"))?;
        let identity = identity.cloned();
        let (args, inputs) = nominal_structure_args(args, inputs, identity, span)?;
        let signature = method_signature(inputs.iter(), output);
        let (callable, target) =
            self.checked_nominal_method(eval, role, method, None, &signature, span)?;
        self.preflight_inherited_callable(eval, target, &callable, span)?;
        let step = NativeRequest::nominal_structure(
            (callable, target),
            args.into_vec(),
            inputs.into_vec(),
            output.clone(),
            argument_storage,
            span,
        )?;
        Ok((NativeFamily::NominalStructure, step))
    }

    pub(super) fn native_prefix(
        &mut self,
        eval: &mut Eval<'_>,
        site: NativePrefixSite,
        dest: Reg,
        (mut callable, argument): (V, V),
        mut mark: usize,
        span: Span,
    ) -> R<()> {
        use crate::hir::executable::{equivalent_type, signature_instance_in};

        let invalid = || invariant(span, "invalid verified native callable prefix");
        let template =
            native_template_source(eval.p, site.template, site.operation).ok_or_else(invalid)?;
        let arity = pending_native_arity(site.operation, &template.ty).ok_or_else(invalid)?;
        let bound = usize::from(site.bound);
        let width = usize::from(site.width);
        if bound + width >= arity {
            return Err(invalid());
        }
        let source = eval.p.arena.get(site.origin.0).ok_or_else(invalid)?;
        let ExprKind::Call(Target::Builtin(operation), args) = &source.kind else {
            return Err(invalid());
        };
        let [callee, operand] = args.as_slice() else {
            return Err(invalid());
        };
        let env = self.active.env;
        let signature = eval.type_at(&eval.p.node(*callee).ty, env);
        let input = eval.type_at(&eval.p.node(*operand).ty, env);
        let output = eval.type_at(&source.ty, env);
        let tuple;
        let (arguments, inputs) = match (operation, width, argument, input) {
            (CoreOp::Apply, 1, argument, input) => {
                (CallArgs::unary(argument), CallArgs::unary(input))
            }
            (CoreOp::ApplyTuple, 2, V::Tuple(values), Type::Tuple(types))
                if site.operation == CoreOp::Slice =>
            {
                tuple = values;
                let [first, second] = &tuple[..] else {
                    return Err(invalid());
                };
                let [start, size] = types.try_into().map_err(|_| invalid())?;
                (
                    CallArgs::Binary([first.clone(), second.clone()]),
                    CallArgs::Binary([start, size]),
                )
            }
            _ => return Err(invalid()),
        };
        if let Some(proof) = site.predicate {
            let [V::Fun(predicate)] = &arguments[..] else {
                return Err(invalid());
            };
            let Function::User { descriptor, .. } = &predicate.code else {
                return Err(invalid());
            };
            let expected = NativePrefixSite::query_filter_predicate(&output).ok_or_else(invalid)?;
            if site.operation != CoreOp::QueryFilter
                || descriptor.body != proof.body
                || predicate
                    .bound
                    .as_ref()
                    .map_or(0, |bound| bound.values.len())
                    != usize::from(proof.bound)
                || !checked_user_predicate(eval.p, predicate, &expected)
                || !matches!(&inputs[..], [actual] if equivalent_type(&expected, actual))
            {
                return Err(invalid());
            }
        }
        let V::Fun(fun) = &callable else {
            return Err(invalid());
        };
        let Function::Core(operation, declared, schema) = &fun.code else {
            return Err(invalid());
        };
        let retained = match fun.bound.as_deref() {
            Some(prefix) => retained_native_types(prefix, arity).ok_or_else(invalid)?,
            None => &[],
        };
        let whole;
        let checked = if retained.is_empty() {
            &signature
        } else {
            whole = signature_with_prefix(retained, &signature);
            &whole
        };
        let fits = |pattern: &Type, instance: &Type| {
            signature_instance_in(Some(eval.p), pattern, instance)
        };
        if *operation != site.operation
            || retained.len() != bound
            || site.predicate.is_none()
                && inputs
                    .iter()
                    .any(|input| input.find_map(Type::variable_id).is_some())
            || !matches!(&output, Type::Fun(..))
            || !fits(&template.ty, checked)
        {
            return Err(invalid());
        }
        match fun.origin {
            CallableOrigin::NativeTemplate(origin)
                if origin == site.template
                    && *declared == template.ty
                    && *schema == template.table_schema =>
            {
                let valid = if output.find_map(Type::variable_id).is_some() {
                    fun.instance.as_ref().is_some_and(|ty| {
                        // A verified factory can return a pending arrow whose
                        // unresolved row has a different name at the next site.
                        equivalent_type(ty, &signature)
                            || bound != 0
                                && fits(ty, &signature)
                                && fits(&signature, ty)
                                && fits(declared, &signature_with_prefix(retained, ty))
                    })
                } else {
                    // The precise bare Limit reference can already be closed
                    // in HIR. Finishing the capture can record that signature.
                    fun.bound.is_none()
                        && fun
                            .instance
                            .as_ref()
                            .is_none_or(|ty| equivalent_type(ty, &signature))
                        && site.operation == CoreOp::QueryLimit
                        && matches!(&inputs[..], [Type::Prim(Prim::N)])
                        && equivalent_type(declared, &signature)
                        && closed_limit_reference(eval.p, template)
                };
                if !valid {
                    return Err(invalid());
                }
            }
            CallableOrigin::None
                if checked_native_core_callable(Some(eval.p), &callable, &signature, span)? => {}
            _ => return Err(invalid()),
        }
        let mut residual = &signature;
        for (index, (argument, input)) in arguments.into_iter().zip(inputs).enumerate() {
            let Type::Fun(expected, remaining) = residual else {
                return Err(invalid());
            };
            let last = index + 1 == width;
            if !equivalent_type(expected, &input) || last && !equivalent_type(remaining, &output) {
                return Err(invalid());
            }
            eval.record(Event::VmIndirectCall);
            let args = if last {
                CallArgs::unary(argument)
            } else {
                eval.record(Event::UnaryValueBuffer);
                CallArgs::Owned(vec![argument])
            };
            let result = if last { &output } else { remaining };
            let pending = eval.prepare_apply(
                callable,
                args,
                Some(CallArgs::unary(input)),
                Some(result.clone()),
                span,
                last.then_some(&mut mark),
            )?;
            let Evaluation::Value(value @ V::Fun(_)) = pending else {
                return Err(invalid());
            };
            eval.record(Event::VmPartialCall);
            callable = value;
            residual = remaining;
        }
        self.put(dest, callable, span)
    }

    /// Resolve a live checked callable in a complete action image. The
    /// independent action-coverage verifier enumerates all authored bodies;
    /// neither producer-flow cardinality nor its lexical capture shape
    /// selects eligibility. The same ordinary frame/return protocol remains
    /// responsible for every actual application and result shape check.
    pub(super) fn dynamic_call(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        dest: Reg,
        (mut callable, argument): (V, V),
        mut mark: usize,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "dynamic VM callable has no verified body or leaf");
        let located = &self.image.code.code[at.0 as usize];
        let Instruction::Call { site, .. } = located.op else {
            return Err(invalid());
        };
        let source = located.source;
        let ExprKind::Call(Target::Builtin(CoreOp::Apply), args) = &eval.p.node(source).kind else {
            return Err(invalid());
        };
        let [callee, operand] = args.as_slice() else {
            return Err(invalid());
        };
        let signature = eval.type_at(&eval.p.node(*callee).ty, self.active.env);
        let Type::Fun(input, output) = &signature else {
            return Err(invalid());
        };
        let call_site = &self.image.code.sites[site.0 as usize];
        let observer = call_site.empty_table_observer;
        let query_application = call_site.empty_query_application;
        let checked_prefix = match query_application {
            Some(EmptyQueryApplication::MapperPrefix(_)) => true,
            Some(EmptyQueryApplication::Suffix(proof)) => !proof.saturated(),
            _ => false,
        };
        if let Some(application) = query_application {
            if !equivalent_type(
                input,
                &eval.type_at(&eval.p.node(*operand).ty, self.active.env),
            ) {
                return Err(invalid());
            }
            let check_reference = || {
                checked_unbound_native_reference(
                    eval.p,
                    application.reference(),
                    &callable,
                    &signature,
                )
                .ok_or_else(|| invariant(span, "empty query lost its verified reference"))
            };
            match application {
                EmptyQueryApplication::Source { anchor, .. } => {
                    check_reference()?;
                    let (Type::Table(row), V::Table(table)) = (input.as_ref(), &argument) else {
                        return Err(invalid());
                    };
                    let Type::Table(authored_row) = &eval.p.node(*operand).ty else {
                        return Err(invalid());
                    };
                    let verified = match anchor.table_kind().ok_or_else(invalid)? {
                        TableValueKind::Empty => table.matches_empty_schema(eval.p, row),
                        TableValueKind::AbsentOptionals => {
                            table.matches_schema_instance(eval.p, row)
                                && (matches!(anchor, QueryPlanAnchor::MaterializedTable(_))
                                    && table.len() == 0
                                    || table.matches_absent_optionals(authored_row))
                        }
                    };
                    if !verified
                        || !output
                            .query_row()
                            .is_some_and(|output| equivalent_type(row, output))
                    {
                        return Err(invalid());
                    }
                }
                EmptyQueryApplication::Terminal {
                    operation,
                    plan: proof,
                    ..
                } => {
                    let function = check_reference()?;
                    let V::Query(plan) = argument else {
                        return Err(invalid());
                    };
                    if !QuerySite::terminal_signature(operation, input, output) {
                        return Err(invalid());
                    }
                    let row = match (operation, output.as_ref()) {
                        (CoreOp::QueryMaterialize, Type::Table(row)) => row.as_ref(),
                        (CoreOp::QueryProfile, Type::Record(_)) => {
                            input.query_row().ok_or_else(invalid)?
                        }
                        _ => return Err(invalid()),
                    };
                    let owner = self
                        .image
                        .code
                        .indirect_demand_return_site(self.active.function, at)
                        .filter(|owner| owner.resume == self.active.pc && owner.dest == dest)
                        .ok_or_else(invalid)?;
                    eval.record(Event::VmIndirectCall);
                    eval.begin_native_application(function, true, span)?;
                    let step =
                        self.prepare_symbolic_query(eval, operation, plan, row, proof, span)?;
                    return self.advance_native(eval, owner, NativeFamily::Query, step, None, span);
                }
                EmptyQueryApplication::Explain { .. } => {
                    use crate::hir::executable::signature_instance_in;

                    check_reference()?;
                    let (Some(row), Type::Prim(Prim::S), V::Query(plan)) =
                        (input.query_row(), output.as_ref(), &argument)
                    else {
                        return Err(invalid());
                    };
                    let actual = plan.row_type();
                    let matches_row = plan.matches_row(row)
                        || signature_instance_in(Some(eval.p), row, actual)
                            && signature_instance_in(Some(eval.p), actual, row);
                    if !matches_row {
                        return Err(invalid());
                    }
                }
                EmptyQueryApplication::Suffix(proof) => {
                    let actual_output = eval.type_at(&eval.p.node(source).ty, self.active.env);
                    if proof.width != 1
                        || !checked_query_suffix_application(
                            eval.p,
                            proof,
                            &callable,
                            &signature,
                            (
                                std::slice::from_ref(&argument),
                                std::slice::from_ref(input.as_ref()),
                            ),
                            &actual_output,
                        )
                    {
                        return Err(invariant(span, "invalid verified symbolic query suffix"));
                    }
                }
                EmptyQueryApplication::Limit { reference, prefix } => {
                    if !matches!(&argument, V::Query(_))
                        || input.query_row().is_none()
                        || !equivalent_type(input, output)
                    {
                        return Err(invalid());
                    }
                    check_empty_query_limit(
                        eval.p,
                        (reference, prefix),
                        &callable,
                        &signature,
                        span,
                    )?;
                }
                EmptyQueryApplication::MapperPrefix(proof) => {
                    check_reference()?;
                    if !checked_empty_query_mapper_prefix(
                        eval.p, proof, source, &argument, &signature,
                    ) {
                        return Err(invariant(
                            span,
                            "empty query lost its verified mapper argument",
                        ));
                    }
                    if let (EmptyQueryMapper::Projection(_), V::Fun(fun)) =
                        (proof.mapper, &mut callable)
                    {
                        if matches!(fun.origin, CallableOrigin::NativeTemplate(_)) {
                            // The verified projection supplies this prefix's row.
                            // Other uses keep the unbound reference witness.
                            Rc::make_mut(fun).origin = CallableOrigin::None;
                        }
                    }
                }
                EmptyQueryApplication::Mapper(proof) => {
                    let retained_filter = checked_empty_query_mapper_saturation(
                        eval.p, proof, &callable, &argument, &signature,
                    )
                    .ok_or_else(|| {
                        invariant(span, "empty query lost its verified mapper prefix")
                    })?;
                    if retained_filter {
                        let V::Fun(fun) = &mut callable else {
                            return Err(invalid());
                        };
                        // This checked saturation has its own row witness.
                        // Other loads of the shared prefix keep their template.
                        Rc::make_mut(fun).origin = CallableOrigin::None;
                    }
                }
                EmptyQueryApplication::TupleLimit(_) => return Err(invalid()),
            }
        }
        let empty_materializer = call_site.empty_table_materializer;
        if let Some(reference) = empty_materializer {
            let invalid = || invariant(span, "empty table materializer lost its verified call");
            checked_unbound_native_reference(
                eval.p,
                (reference, CoreOp::TableFrom),
                &callable,
                &signature,
            )
            .ok_or_else(invalid)?;
        }
        if let Some(observer) = observer {
            check_empty_table_observer(
                eval.p,
                observer,
                (&callable, &argument),
                &signature,
                &eval.type_at(&eval.p.node(*operand).ty, self.active.env),
                span,
            )?;
        }
        let checked_native =
            observer.is_some() || query_application.is_some() || empty_materializer.is_some();
        let demand = if checked_native {
            None
        } else {
            self.checked_core_demand(eval.p, &callable, &signature, span)?
        };
        if let Some(demand) = demand {
            let owner = self
                .image
                .code
                .indirect_demand_return_site(self.active.function, at)
                .filter(|owner| owner.resume == self.active.pc && owner.dest == dest)
                .ok_or_else(|| invariant(span, "missing verified indirect native return owner"))?;
            let (family, step) = self.prepare_core_demand(
                eval,
                demand,
                (callable, argument),
                &signature,
                true,
                span,
            )?;
            return self.advance_native(eval, owner, family, step, None, span);
        }
        let V::Fun(fun) = &callable else {
            return Err(invalid());
        };
        match &fun.code {
            Function::User { .. } => {
                let (function, bound) = checked_user_callable_at(
                    self.image,
                    eval.p,
                    eval.callable_descriptors.as_deref(),
                    &callable,
                    &signature,
                    Some(at),
                    span,
                )?;
                self.captured_call(
                    eval,
                    at,
                    dest,
                    (function, bound),
                    (callable, argument),
                    mark,
                    span,
                )
            }
            Function::Core(..) if is_saturated_action_map(&callable) => {
                let source = self.image.code.code[at.0 as usize].source;
                let value = Self::prepare_action_map(
                    eval,
                    (callable, argument),
                    &signature,
                    source,
                    span,
                    Some(&mut mark),
                )?;
                self.put(dest, value, span)
            }
            // The checked Core contract distinguishes ordinary leaf values
            // from inert host-action construction. Both complete without an
            // authored callback; forcing the resulting action is separate.
            Function::Core(..)
            | Function::Identity
            | Function::Projection(..)
            | Function::Constructor(..)
            | Function::LinearSolver(_) => {
                let partial = if checked_native {
                    checked_prefix
                } else if matches!(fun.code, Function::Core(..)) {
                    checked_native_core_callable(Some(eval.p), &callable, &signature, span)?
                } else {
                    matches!(&fun.code, Function::Constructor(_, arity)
                        if fun.bound.as_ref().map_or(0, |prefix| prefix.values.len()) + 1 < *arity)
                };
                let authored_types = if matches!(fun.code, Function::Core(CoreOp::TableFrom, ..))
                    || matches!(
                        query_application,
                        Some(
                            EmptyQueryApplication::MapperPrefix(_)
                                | EmptyQueryApplication::Mapper(_)
                                | EmptyQueryApplication::Suffix(_)
                        )
                    ) {
                    // Use the authored argument and result layout.
                    // The retained reference can declare the same fields in
                    // another order, even at a fully concrete call.
                    let actual_input = eval.type_at(&eval.p.node(*operand).ty, self.active.env);
                    let actual_output = eval.type_at(&eval.p.node(source).ty, self.active.env);
                    if !equivalent_type(input, &actual_input)
                        || !equivalent_type(output, &actual_output)
                    {
                        return Err(invalid());
                    }
                    if empty_materializer.is_some()
                        && (!crate::hir::NativeKernelSite::passive_empty_table_from_reference(
                            &actual_input,
                            &actual_output,
                        ) || !empty_extension::matches_producer(&actual_input, &argument))
                    {
                        return Err(invariant(
                            span,
                            "empty table materializer lost its verified operand",
                        ));
                    }
                    Some((actual_input, actual_output))
                } else {
                    None
                };
                if saturated_host_constructor(&callable) {
                    eval.record(Event::VmNativeHostConstructorCall);
                }
                eval.record(Event::VmIndirectCall);
                let (input, output) = match &authored_types {
                    Some((input, output)) => (input, output),
                    None => (input.as_ref(), output.as_ref()),
                };
                let pending = eval.prepare_apply(
                    callable,
                    CallArgs::unary(argument),
                    Some(CallArgs::unary(input.clone())),
                    Some(output.clone()),
                    span,
                    Some(&mut mark),
                )?;
                let Evaluation::Value(value) = pending else {
                    return Err(invalid());
                };
                if checked_prefix && !matches!(value, V::Fun(_))
                    || matches!(query_application, Some(EmptyQueryApplication::Suffix(proof)) if proof.saturated())
                        && !matches!(value, V::Query(_))
                {
                    return Err(invalid());
                }
                if empty_materializer.is_some()
                    && !empty_extension::matches_materialized(TableValueKind::Empty, output, &value)
                {
                    return Err(invariant(
                        span,
                        "empty table materializer lost its verified schema",
                    ));
                }
                if partial {
                    eval.record(Event::VmPartialCall);
                }
                self.put(dest, value, span)
            }
            Function::OrderedCarrier(_) => Err(invalid()),
        }
    }

    pub(super) fn prepare_action_map(
        eval: &mut Eval<'_>,
        (callable, argument): (V, V),
        signature: &Type,
        source: ExprId,
        span: Span,
        mark: Option<&mut usize>,
    ) -> R<V> {
        let invalid = || invariant(span, "invalid verified Action map application");
        let Type::Fun(input, output) = signature else {
            return Err(invalid());
        };
        let owner = crate::hir::executable::ContextSite::action_functor(source);
        if !is_saturated_action_map(&callable)
            || checked_core_callable(Some(eval.p), &callable, signature, true, span)?
            || !owner.owns_dynamic_origin(eval.p)
        {
            return Err(invalid());
        }
        eval.record(Event::VmIndirectCall);
        let arguments = if mark.is_some() {
            CallArgs::unary(argument)
        } else {
            eval.record(Event::UnaryValueBuffer);
            CallArgs::Owned(vec![argument])
        };
        let pending = eval.prepare_apply(
            callable,
            arguments,
            Some(CallArgs::unary(input.as_ref().clone())),
            Some(output.as_ref().clone()),
            span,
            mark,
        )?;
        let Evaluation::Value(mut value) = pending else {
            return Err(invalid());
        };
        super::super::contexts::own_context(&mut value, owner, span)?;
        eval.record(Event::VmContextActionConstructed);
        Ok(value)
    }

    fn prepare_saturated_map(
        eval: &mut Eval<'_>,
        (callable, argument): (V, V),
        signature: &Type,
        tail_target: bool,
        span: Span,
    ) -> R<super::native_demand::NativeStep> {
        let invalid = || invariant(span, "invalid verified map saturation");
        let (V::Fun(fun), Type::Fun(input, output)) = (callable, signature) else {
            return Err(invalid());
        };
        let Function::Core(operation, _, None) = &fun.code else {
            return Err(invalid());
        };
        let operation = *operation;
        eval.record(Event::VmIndirectCall);
        let crate::hir_eval::value::BoundArgs {
            values,
            types,
            _memory,
        } = eval.prepare_native_saturation(fun, argument, input, tail_target, span)?;
        let [callback, source] = values.try_into().map_err(|_| invalid())?;
        let [callback_type, input_type] = types.try_into().map_err(|_| invalid())?;
        Self::prepare_eager_map(
            eval,
            operation,
            (callback, source),
            (callback_type, input_type, output.as_ref().clone()),
            Some(_memory),
            span,
        )
    }

    pub(super) fn apply_saturated_fold(
        &mut self,
        eval: &mut Eval<'_>,
        owner: ReturnSite,
        (callable, argument): (V, V),
        signature: &Type,
        tuple: Option<crate::hir_eval::resources::SharedValues<V>>,
        span: Span,
    ) -> R<()> {
        if !checked_fold_callback(&callable, signature, span)? {
            return Err(invariant(span, "invalid verified fold saturation"));
        }
        let step =
            self.prepare_saturated_fold(eval, (callable, argument), signature, tuple, true, span)?;
        self.advance_native(
            eval,
            owner,
            super::native_demand::NativeFamily::StreamFold,
            step,
            None,
            span,
        )
    }

    fn prepare_saturated_fold(
        &self,
        eval: &mut Eval<'_>,
        (callable, argument): (V, V),
        signature: &Type,
        tuple: Option<crate::hir_eval::resources::SharedValues<V>>,
        tail_target: bool,
        span: Span,
    ) -> R<super::native_demand::NativeStep> {
        let invalid = || invariant(span, "invalid verified fold saturation");
        let (V::Fun(fun), Type::Fun(input, _)) = (callable, signature) else {
            return Err(invalid());
        };
        let Function::Core(operation, ..) = &fun.code else {
            return Err(invalid());
        };
        let seed = operation.stream_fold_seed().ok_or_else(invalid)?;
        eval.record(Event::VmIndirectCall);
        let crate::hir_eval::value::BoundArgs {
            values,
            mut types,
            _memory,
        } = eval.prepare_native_saturation(fun, argument, input, tail_target, span)?;
        // The canonical witnessed stream application charges the terminal
        // after preparing the complete argument bundle.
        eval.tick(span)?;
        let values = values.try_into().map_err(|_| invalid())?;
        let signature = crate::hir_eval::streams::FoldSignature::Applied {
            ty: types.swap_remove(1 - seed),
            _memory,
            _tuple: tuple,
        };
        self.stream_fold_step(eval, values, seed, signature, span)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn evidence_call(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        dest: Reg,
        transfer: crate::hir::executable::EvidenceSite,
        (callable, operands): (V, super::super::call_args::CallArgs<V>),
        mut mark: usize,
        span: Span,
    ) -> R<()> {
        use crate::hir::executable::CallWitness;
        let invalid = || invariant(span, "verified named call changed lexical evidence");
        let V::Fun(fun) = &callable else {
            return Err(invalid());
        };
        let Function::User { descriptor, .. } = &fun.code else {
            return Err(invalid());
        };
        let checked = eval
            .callable_descriptor(transfer.body)
            .ok_or_else(invalid)?;
        if fun.bound.is_some()
            || !Rc::ptr_eq(descriptor, &checked)
            || self.image.body(transfer.body) != Some(transfer.function)
            || operands.len() != descriptor.formals.len()
        {
            return Err(invalid());
        }
        let expected = match transfer.witness {
            CallWitness::Optional => CoreOp::Present,
            CallWitness::Sequence => CoreOp::SequencePure,
            CallWitness::Lexical(head) => injection(eval, head, self.active.env)
                .filter(|op| matches!(op, CoreOp::Present | CoreOp::SequencePure))
                .ok_or_else(invalid)?,
        };
        let source = self.image.code.code[at.0 as usize].source;
        let signature = eval
            .p
            .node(source)
            .callee_type
            .as_ref()
            .ok_or_else(invalid)?;
        let callable = eval.specialize_fun(callable, signature, self.active.env);
        self.preflight_inherited_callable(eval, transfer.function, &callable, span)?;
        let frame_free = self.call_result_frame_free(eval, dest);
        eval.record(Event::VmDirectCall);
        if operands.len() > 2 {
            eval.record(Event::DirectValueBuffer);
        }
        self.prepare_return_instance(eval, at, transfer.function, span)?;
        let pending = eval.prepare_apply(callable, operands, None, None, span, Some(&mut mark))?;
        let guarded = matches!(pending, Evaluation::Guarded(..));
        let (Evaluation::Next(body, env) | Evaluation::Guarded(body, env)) = pending else {
            return Err(invalid());
        };
        if body != transfer.body || injection(eval, transfer.head, env) != Some(expected) {
            return Err(invalid());
        }
        self.enter_checked_call(
            eval,
            transfer.function,
            env,
            at,
            (mark, guarded, frame_free, None),
            span,
        )
    }

    fn checked_nominal_method(
        &self,
        eval: &Eval<'_>,
        role: ContextMethod,
        method: crate::resolve::SymbolId,
        known: Option<FunctionId>,
        signature: &Type,
        span: Span,
    ) -> R<(V, FunctionId)> {
        let invalid = || invariant(span, "invalid verified authored contextual method");
        if !crate::hir::executable::nominal_method_arrow(eval.p, role, method, signature) {
            return Err(invalid());
        }
        let callable = eval.load(0, method, span)?;
        let (function, bound) = checked_user_callable(
            self.image,
            eval.p,
            eval.callable_descriptors.as_deref(),
            &callable,
            signature,
            span,
        )?;
        if bound != 0
            || known.is_some_and(|known| known != function)
            || self
                .image
                .declaration(eval.p, function)
                .map(|def| def.symbol)
                != Some(method)
        {
            return Err(invalid());
        }
        Ok((callable, function))
    }

    pub(super) fn authored_context_call(
        &mut self,
        eval: &mut Eval<'_>,
        (origin, at, dest): (ExprId, Pc, Reg),
        (role, method, known): (ContextMethod, crate::resolve::SymbolId, Option<FunctionId>),
        args: CallArgs<V>,
        mark: usize,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified authored contextual call");
        let node = eval.p.node(origin);
        let ExprKind::Call(_, operands) = &node.kind else {
            return Err(invalid());
        };
        if operands.len() != role.arity() || args.len() != operands.len() {
            return Err(invalid());
        }
        let inputs = CallArgs::from_exact(
            operands
                .iter()
                .map(|id| eval.type_at(&eval.p.node(*id).ty, self.active.env)),
        );
        let output = eval.type_at(&node.ty, self.active.env);
        self.transfer_authored_context_call(
            eval,
            (at, dest),
            (role, method, known),
            (args, inputs, output),
            mark,
            span,
        )
    }

    pub(super) fn authored_structure_call(
        &mut self,
        eval: &mut Eval<'_>,
        destination: (Pc, Reg),
        site: NominalStructureSite,
        args: CallArgs<V>,
        mark: usize,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified nominal structural call");
        let node = eval.p.node(site.origin);
        let ExprKind::Call(target, operands) = &node.kind else {
            return Err(invalid());
        };
        if operands.len() != args.len() || node.span != span {
            return Err(invalid());
        }
        let inputs = CallArgs::from_exact(
            operands
                .iter()
                .map(|id| eval.type_at(&eval.p.node(*id).ty, self.active.env)),
        );
        let output = eval.type_at(&node.ty, self.active.env);
        let operation = match (target, site.effect_head) {
            (Target::Builtin(operation), None) if *operation == site.operation => *operation,
            (Target::OrderedContext(operation, owner), None)
                if *operation == site.operation
                    && eval.ordered_effect_owner(*operation, &output) == Some(owner) =>
            {
                *operation
            }
            (Target::Contextual(operation, head), Some(expected))
                if *operation == site.operation && *head == expected =>
            {
                use super::super::evidence::ContextualMethod;
                match eval.contextual_method(*operation, *head, self.active.env) {
                    Some(ContextualMethod::Native(selected)) => selected,
                    Some(ContextualMethod::Ordered(owner))
                        if eval.ordered_effect_owner(*operation, &output) == Some(&owner) =>
                    {
                        *operation
                    }
                    _ => return Err(invalid()),
                }
            }
            _ => return Err(invalid()),
        };
        let identity = site
            .checked_inputs(eval.p, operation, &inputs, &output)
            .ok_or_else(invalid)?
            .cloned();
        let (args, inputs) = nominal_structure_args(args, inputs, identity, span)?;
        self.transfer_authored_context_call(
            eval,
            destination,
            (site.role, site.method, Some(site.target)),
            (args, inputs, output),
            mark,
            span,
        )
    }

    pub(super) fn transfer_authored_context_call(
        &mut self,
        eval: &mut Eval<'_>,
        (at, dest): (Pc, Reg),
        (role, method, known): (ContextMethod, crate::resolve::SymbolId, Option<FunctionId>),
        (args, inputs, output): (CallArgs<V>, CallArgs<Type>, Type),
        mut mark: usize,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "invalid verified authored contextual call");
        let signature = method_signature(inputs.iter(), &output);
        let (callable, function) =
            self.checked_nominal_method(eval, role, method, known, &signature, span)?;
        self.preflight_inherited_callable(eval, function, &callable, span)?;
        let frame_free = self.call_result_frame_free(eval, dest);
        self.prepare_return_instance(eval, at, function, span)?;
        let pending = eval.prepare_apply(
            callable,
            args,
            Some(inputs),
            Some(output),
            span,
            Some(&mut mark),
        )?;
        let (body, env, guarded, shape) = match pending {
            Evaluation::Next(body, env) => (body, env, false, None),
            Evaluation::Guarded(body, env) => (body, env, true, None),
            Evaluation::ShapeReturn(body, env, guard) => (body, env, false, Some(guard)),
            _ => return Err(invalid()),
        };
        if self.image.body(body) != Some(function) {
            return Err(invalid());
        }
        if role == ContextMethod::Map {
            eval.record(Event::VmContextualMapSelection);
        }
        eval.record(Event::VmDirectCall);
        self.enter_checked_call(
            eval,
            function,
            env,
            at,
            (mark, guarded, frame_free, shape),
            span,
        )
    }

    pub(super) fn capture(
        &mut self,
        eval: &mut Eval<'_>,
        source: ExprId,
        op: Capture,
        span: Span,
    ) -> R<()> {
        let env = self.active.env;
        let (dest, value, event) = match op {
            Capture::Make { dest, body } => (
                dest,
                eval.user_function(body, eval.capture_environment(source, env), span)?,
                Event::VmClosureConstruction,
            ),
            Capture::Reify { dest, symbol } => (
                dest,
                eval.snapshot_named_reference(eval.load_at(env, source, symbol, span)?),
                Event::VmNamedReification,
            ),
            Capture::NominalMethod {
                dest,
                method,
                function,
            } => {
                let node = eval.p.node(source);
                let ExprKind::Reference(Target::NominalContext(role, selected)) = node.kind else {
                    return Err(invariant(
                        span,
                        "invalid authored contextual reference source",
                    ));
                };
                if selected != method {
                    return Err(invariant(
                        span,
                        "invalid authored contextual reference owner",
                    ));
                }
                let signature = eval.type_at(&node.ty, env);
                let (callable, _) = self.checked_nominal_method(
                    eval,
                    role,
                    method,
                    Some(function),
                    &signature,
                    span,
                )?;
                let value = Eval::specialize_result(callable, signature);
                (dest, value, Event::VmNamedReification)
            }
            Capture::WitnessedMethod { dest, head } => {
                use super::super::evidence::ContextualMethod;
                use crate::hir::executable::{
                    action_map_reference, eager_map_reference, NativeCallableContract,
                };
                let invalid = || invariant(span, "invalid verified contextual reference");
                let node = eval.p.node(source);
                let ExprKind::Reference(Target::Contextual(operation, actual)) = node.kind else {
                    return Err(invalid());
                };
                if actual != head {
                    return Err(invalid());
                }
                let form = ContextForm::evidence_form(operation).ok_or_else(invalid)?;
                let signature = eval.type_at(&node.ty, env);
                let method = eval
                    .contextual_method(operation, head, env)
                    .ok_or_else(invalid)?;
                if form == ContextForm::Map {
                    eval.record(Event::VmContextualMapSelection);
                }
                match method {
                    ContextualMethod::Source(method) => {
                        let role = ContextMethod::from_form(form).ok_or_else(invalid)?;
                        let (callable, _) = self
                            .checked_nominal_method(eval, role, method, None, &signature, span)?;
                        let value = Eval::specialize_result(callable, signature);
                        (dest, value, Event::VmNamedReification)
                    }
                    ContextualMethod::Ordered(owner)
                        if crate::hir::executable::OrderedTraversalSite::reference_owner(
                            operation, &signature,
                        ) == Some(&owner)
                            && matches!(
                                CollectionReference::admit(
                                    eval.p, operation, &signature, None, None
                                ),
                                Some(
                                    CollectionReference::OrderedTraversal(_)
                                        | CollectionReference::NominalStructure(_)
                                )
                            ) =>
                    {
                        return self.put(
                            dest,
                            crate::hir_eval::value::function_with_context(
                                Function::Core(operation, signature, None),
                                Some(source),
                            ),
                            span,
                        );
                    }
                    ContextualMethod::Native(operation)
                        if eager_map_reference(operation, &signature)
                            || operation == CoreOp::ActionMap
                                && action_map_reference(&signature)
                            || operation.context_signature().is_some_and(|checked| {
                                checked.form == form
                                    && (NativeCallableContract::admit_in(
                                        Some(eval.p),
                                        operation,
                                        &signature,
                                        false,
                                    )
                                    .is_some()
                                        || CollectionReference::admit(
                                            eval.p, operation, &signature, None, None,
                                        )
                                        .is_some())
                            }) =>
                    {
                        let context_origin =
                            if operation.action_combinator() && operation != CoreOp::ActionMap {
                                Some(
                                    crate::hir::executable::ContextSite::admit_reference_instance(
                                        eval.p, source, operation, &signature,
                                    )
                                    .ok_or_else(invalid)?
                                    .origin,
                                )
                            } else {
                                None
                            };
                        return self.put(
                            dest,
                            crate::hir_eval::value::function_with_context(
                                Function::Core(operation, signature, None),
                                context_origin,
                            ),
                            span,
                        );
                    }
                    _ => return Err(invalid()),
                }
            }
            Capture::Native { dest } => {
                let node = eval.p.node(source);
                let code = match &node.kind {
                    ExprKind::Reference(Target::Builtin(op) | Target::OrderedContext(op, _)) => {
                        let signature = eval.type_at(&node.ty, env);
                        let schema = if node.ty != signature
                            && (matches!(
                                op,
                                CoreOp::TableDistinct
                                    | CoreOp::TableUnion
                                    | CoreOp::CrossJoin
                                    | CoreOp::Concat
                                    | CoreOp::Extend
                                    | CoreOp::TableFrom
                                    | CoreOp::Reverse
                            ) || query_plan_reference(*op, &signature)
                                || node.table_schema.is_some()
                                    && (NativeCallableContract::residual_carrier_operation(*op)
                                        || CollectionReference::admit(
                                            eval.p, *op, &signature, None, None,
                                        )
                                        .is_some()))
                        {
                            eval.p.instance_schema(&signature)
                        } else {
                            node.table_schema.clone()
                        };
                        Function::Core(*op, signature, schema)
                    }
                    ExprKind::Reference(Target::Projection(field)) => {
                        Function::Projection(field.clone(), eval.p.record_slot(source))
                    }
                    ExprKind::Reference(Target::Constructor(ctor)) => {
                        let signature = eval.type_at(&node.ty, env);
                        let arity = crate::hir::executable::constructor_reference_arity(
                            eval.p, *ctor, &signature,
                        )
                        .ok_or_else(|| invariant(span, "invalid verified constructor reference"))?;
                        Function::Constructor(*ctor, arity)
                    }
                    _ => {
                        return Err(invariant(
                            span,
                            "invalid verified native function reference",
                        ))
                    }
                };
                let context_origin =
                    if matches!(node.kind, ExprKind::Reference(Target::OrderedContext(..))) {
                        Some(source)
                    } else {
                        crate::hir::executable::ContextSite::admit_reference(eval.p, source)
                            .map(|site| site.origin)
                    };
                return self.put(
                    dest,
                    crate::hir_eval::value::function_with_context(code, context_origin),
                    span,
                );
            }
            Capture::NativeTemplate { dest } => {
                let node = eval.p.node(source);
                let ExprKind::Reference(Target::Builtin(operation)) = node.kind else {
                    return Err(invariant(span, "invalid verified native callable template"));
                };
                return self.put(
                    dest,
                    native_template(
                        operation,
                        node.ty.clone(),
                        node.table_schema.clone(),
                        source,
                    ),
                    span,
                );
            }
            Capture::JoinKey { dest } => {
                let node = eval.p.node(source);
                let ExprKind::Reference(Target::Projection(field)) = &node.kind else {
                    return Err(invariant(span, "invalid verified eager join key"));
                };
                if !eval.vm_startup_active {
                    return Err(invariant(
                        span,
                        "join key outside the verified startup schedule",
                    ));
                }
                return self.put(
                    dest,
                    crate::hir_eval::function(Function::Projection(
                        field.clone(),
                        eval.p.record_slot(source),
                    )),
                    span,
                );
            }
            Capture::Pure {
                dest,
                operand,
                head,
            } => {
                let op = injection(eval, head, env).ok_or_else(|| {
                    invariant(span, "admitted contextual injection changed witness")
                })?;
                let value = self.take(operand, span)?;
                let node = eval.p.node(source);
                let ExprKind::Call(_, args) = &node.kind else {
                    return Err(invariant(span, "missing contextual injection operand"));
                };
                let [operand] = args.as_slice() else {
                    return Err(invariant(span, "invalid contextual injection arity"));
                };
                let input = eval.type_at(&eval.p.node(*operand).ty, env);
                let ty = eval.type_for_dispatch(&node.ty, env);
                let op = super::super::primitives::witnessed_op(op)
                    .ok_or_else(|| invariant(span, "missing contextual value kernel"))?;
                self.scopes
                    .last_mut()
                    .ok_or_else(|| invariant(span, "missing contextual capture scope"))?
                    .builtin = true;
                eval.record(Event::DirectValueBuffer);
                (
                    dest,
                    eval.witnessed_core(op, vec![value], &[input], &ty, None, span)?,
                    Event::VmContextualInjection,
                )
            }
        };
        self.put(dest, value, span)?;
        eval.record(event);
        Ok(())
    }

    pub(super) fn captured_alternative(
        &self,
        callable: &V,
        targets: &[crate::hir::executable::CapturedTarget; 2],
        span: Span,
    ) -> R<(FunctionId, u16)> {
        let invalid = || invariant(span, "verified callable choice has no matching owner");
        let V::Fun(fun) = callable else {
            return Err(invalid());
        };
        let Function::User { descriptor, .. } = &fun.code else {
            return Err(invalid());
        };
        let owner = self.image.body(descriptor.body).ok_or_else(invalid)?;
        let bound = fun.bound.as_ref().map_or(0, |prefix| prefix.values.len());
        targets
            .iter()
            .find(|t| t.function == owner && usize::from(t.bound) == bound)
            .map(|t| (t.function, t.bound))
            .ok_or_else(invalid)
    }

    // Post-operand application is the same checked application protocol used
    // by the reference evaluator. No physical failure or transfer retries.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn captured_call(
        &mut self,
        eval: &mut Eval<'_>,
        at: Pc,
        dest: Reg,
        (function, bound): (FunctionId, u16),
        (callable, arg): (V, V),
        mut mark: usize,
        span: Span,
    ) -> R<()> {
        let invalid = || invariant(span, "verified captured call left its operand ownership");
        let V::Fun(fun) = &callable else {
            return Err(invalid());
        };
        let Function::User { descriptor, .. } = &fun.code else {
            return Err(invalid());
        };
        let checked = eval
            .callable_descriptor(descriptor.body)
            .ok_or_else(invalid)?;
        if !Rc::ptr_eq(descriptor, &checked)
            || self.image.body(descriptor.body) != Some(function)
            || fun.bound.as_ref().map_or(0, |prefix| prefix.values.len()) != usize::from(bound)
            || descriptor.formals.len()
                != self.image.code.functions[function.0 as usize].arity as usize
        {
            return Err(invalid());
        }
        let partial = usize::from(bound) + 1 < descriptor.formals.len();
        self.preflight_inherited_callable(eval, function, &callable, span)?;
        let shaped = !partial && descriptor.shape_contract.is_some();
        let returns_shape = shaped
            && descriptor
                .shape_contract
                .as_ref()
                .is_some_and(|contract| contract.output.is_some());
        let source = self.image.code.code[at.0 as usize].source;
        let node = eval.p.node(source);
        let ExprKind::Call(Target::Builtin(crate::hir::CoreOp::Apply), args) = &node.kind else {
            return Err(invalid());
        };
        let [_, operand] = args.as_slice() else {
            return Err(invalid());
        };
        let input = eval.type_at(&eval.p.node(*operand).ty, self.active.env);
        let output = eval.type_at(&node.ty, self.active.env);
        let frame_free = !partial && self.call_result_frame_free(eval, dest);
        eval.record(Event::VmIndirectCall);
        #[cfg(test)]
        if shaped {
            mensura::input_attempt(span);
        }
        if !partial {
            self.prepare_return_instance(eval, at, function, span)?;
        }
        let transfer = eval.prepare_apply(
            callable,
            CallArgs::unary(arg),
            Some(CallArgs::unary(input)),
            Some(output),
            span,
            Some(&mut mark),
        )?;
        match transfer {
            Evaluation::Value(value @ V::Fun(_)) if partial => {
                self.put(dest, value, span)?;
                eval.record(Event::VmPartialCall);
                Ok(())
            }
            Evaluation::Next(body, env) | Evaluation::Guarded(body, env)
                if !partial && !returns_shape && self.image.body(body) == Some(function) =>
            {
                let guarded = matches!(transfer, Evaluation::Guarded(..));
                self.enter_checked_call(
                    eval,
                    function,
                    env,
                    at,
                    (mark, guarded, frame_free, None),
                    span,
                )?;
                if shaped {
                    eval.record(Event::VmShapeCall);
                }
                Ok(())
            }
            Evaluation::ShapeReturn(body, env, guard)
                if returns_shape && self.image.body(body) == Some(function) =>
            {
                self.enter_checked_call(
                    eval,
                    function,
                    env,
                    at,
                    (mark, false, frame_free, Some(guard)),
                    span,
                )?;
                eval.record(Event::VmShapeCall);
                Ok(())
            }
            _ => Err(invalid()),
        }
    }
}
