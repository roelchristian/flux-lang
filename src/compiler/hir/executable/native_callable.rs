//! Reference-independent contracts for immediate native value invocation.
//! Constructing an action or a deferred plan only retains its operands.
//! Execution and demand have separate ownership proofs.
use super::*;

pub(super) struct UnaryCoreReference<'a> {
    pub(super) reference: ExprId,
    pub(super) operation: CoreOp,
    pub(super) operand: ExprId,
    pub(super) input: &'a Type,
    pub(super) output: &'a Type,
}

pub(super) struct UnaryApplication<'a> {
    pub(super) callee: ExprId,
    pub(super) operand: ExprId,
    pub(super) input: &'a Type,
    pub(super) output: &'a Type,
}

pub(super) fn checked_unary_application(
    source: &HirProgram,
    call: ExprId,
) -> Option<UnaryApplication<'_>> {
    let application = source.node(call);
    let ExprKind::Call(Target::Builtin(CoreOp::Apply), args) = &application.kind else {
        return None;
    };
    let &[callee, operand] = args.as_slice() else {
        return None;
    };
    if application.lift_mode.is_some()
        || application.callee_type.is_some()
        || !matches!(&application.evidence, Some(Operation::Builtin(name)) if name == "@")
        || application.table_schema != source.instance_schema(&application.ty)
    {
        return None;
    }
    let Type::Fun(input, output) = &source.node(callee).ty else {
        return None;
    };
    if !equivalent_type(input, &source.node(operand).ty)
        || !equivalent_type(output, &application.ty)
    {
        return None;
    }
    Some(UnaryApplication {
        callee,
        operand,
        input,
        output,
    })
}

pub(super) fn checked_core_reference(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut reference: ExprId,
) -> Option<(ExprId, CoreOp)> {
    let signature = &source.node(reference).ty;
    for _ in 0..32 {
        let node = source.node(reference);
        match node.kind {
            ExprKind::Reference(Target::Builtin(operation)) => {
                return (node.lift_mode.is_none()
                    && node.callee_type.is_none()
                    && signature_instance_in(Some(source), &node.ty, signature)
                    && node.table_schema == source.instance_schema(&node.ty))
                .then_some((reference, operation));
            }
            ExprKind::Load(symbol) => reference = bindings.immutable_value(symbol)?,
            _ => return None,
        }
    }
    None
}

/// Recover the authored unary reference through immutable aliases and
/// validate the precise application types before a caller checks its lane.
pub(super) fn checked_unary_core_reference<'a>(
    source: &'a HirProgram,
    bindings: &captura::CapturaBindings,
    call: ExprId,
) -> Option<UnaryCoreReference<'a>> {
    let checked = checked_unary_application(source, call)?;
    let (reference, operation) = checked_core_reference(source, bindings, checked.callee)?;
    Some(UnaryCoreReference {
        reference,
        operation,
        operand: checked.operand,
        input: checked.input,
        output: checked.output,
    })
}
use crate::{
    builtins::{Availability, Effect},
    core::semantics::CallbackBehavior,
};
mod host_constructor;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeCallableContract {
    Leaf,
    LiftedMath,
    InertHostAction,
    InertContext,
    DeferredConstructor,
    ValueTransport,
}

impl NativeCallableContract {
    /// Check the entire native callable, including arguments retained by a
    /// later partial application. Templates are admitted only at source;
    /// invocation must supply a closed checked instance.
    pub(crate) fn admit(operation: CoreOp, signature: &Type, template: bool) -> Option<Self> {
        Self::admit_in(None, operation, signature, template)
    }

    pub(crate) fn admit_in(
        program: Option<&HirProgram>,
        operation: CoreOp,
        signature: &Type,
        template: bool,
    ) -> Option<Self> {
        Self::admit_contract(program, operation, signature, template, Default::default())
    }

    fn admit_contract(
        program: Option<&HirProgram>,
        operation: CoreOp,
        signature: &Type,
        template: bool,
        rows: ResidualRowEvidence<'_>,
    ) -> Option<Self> {
        let spec = crate::builtins::for_operation(operation)?;
        // Formatting and static dense access require evidence at the direct source call.
        if spec.availability != Availability::Runtime
            || spec.arity == 0
            || matches!(
                operation,
                CoreOp::RenderFormat | CoreOp::ArrayGet | CoreOp::ArrayBindVector
            )
        {
            return None;
        }
        let mut output = signature;
        let mut inputs = Vec::with_capacity(spec.arity);
        for _ in 0..spec.arity {
            let Type::Fun(input, next) = output else {
                return None;
            };
            inputs.push(input.as_ref());
            output = next;
        }
        if operation.action_combinator() {
            return (matches!(spec.effect, Effect::ConstructAction | Effect::Pure)
                && (template || signature.find_map(Type::variable_id).is_none())
                && ContextSite::checked_signature(operation, &inputs, output))
            .then_some(Self::InertContext);
        }
        let contract = spec.execution_contract(&inputs, output, None);
        if contract.effect == Effect::ConstructAction {
            return Self::host_constructor(program, operation, &inputs, output, template)
                .then_some(Self::InertHostAction);
        }
        if contract.effect == Effect::Pure
            && contract.callbacks == CallbackBehavior::DeferredConstruction
        {
            let residual = template && operation.deferred_query() && rows.proves(&inputs, output);
            return ((residual
                || passive_input(output, template)
                    && inputs.iter().all(|input| passive_input(input, template)))
                && super::super::validate::deferred_signature(
                    program, operation, &inputs, output,
                ))
            .then_some(Self::DeferredConstructor);
        }
        if contract.callbacks != CallbackBehavior::NoCallbacks {
            return None;
        }
        let residual_table = template
            && Self::residual_table_operation(operation)
            && match operation {
                CoreOp::Count | CoreOp::Rows => matches!(inputs.as_slice(), [Type::Table(_)]),
                CoreOp::TableFrom => {
                    super::super::kernel_call::tabular_transport::residual_table_from_signature(
                        &inputs, output,
                    )
                }
                CoreOp::Extend => {
                    super::super::kernel_call::tabular_transport::table_extension_signature(
                        &inputs, output, true,
                    )
                }
                CoreOp::Concat | CoreOp::Reverse | CoreOp::Take | CoreOp::Drop | CoreOp::Slice => {
                    matches!(output, Type::Table(_))
                }
                _ => true,
            }
            && has_residual_row(signature)
            && rows.proves(&inputs, output);
        let passive_signature = match operation {
            CoreOp::Flatten => Some(
                super::super::kernel_call::tabular_transport::flatten_signature(inputs[0], output),
            ),
            CoreOp::Take | CoreOp::Drop | CoreOp::Slice => Some(
                super::super::kernel_call::tabular_transport::window_signature(
                    operation, &inputs, output,
                ),
            ),
            CoreOp::TableSchemaInfo | CoreOp::TableDescribeInfo => Some(
                super::super::kernel_call::table_inspector_signature(operation, &inputs, output),
            ),
            CoreOp::CrossJoin | CoreOp::Cartesian if matches!(output, Type::Table(_)) => Some(
                super::super::kernel_call::tabular_transport::cross_join_signature(&inputs, output),
            ),
            CoreOp::Count if residual_table => Some(
                matches!(inputs.as_slice(), [Type::Table(_)]) && *output == Type::Prim(Prim::N),
            ),
            CoreOp::Rows if residual_table || !template => Some(
                matches!((inputs.as_slice(), output), ([Type::Table(row)], Type::Seq(items))
                    if equivalent_type(row, items)),
            ),
            CoreOp::Extend if residual_table => Some(true),
            CoreOp::Concat | CoreOp::Extend | CoreOp::Reverse => Some(
                super::super::kernel_call::tabular_transport::collection_assembly_signature(
                    operation, &inputs, output,
                ),
            ),
            CoreOp::TableFrom => Some(
                super::super::kernel_call::tabular_transport::table_from_signature(
                    program, &inputs, output,
                ) || residual_table,
            ),
            CoreOp::Transpose | CoreOp::ArraySection | CoreOp::ArrayShape | CoreOp::ArrayRavel => {
                Some(super::super::kernel_call::geometry_signature(
                    operation, &inputs, output,
                ))
            }
            CoreOp::RecThen | CoreOp::RecGet | CoreOp::RecSet | CoreOp::RecPreview => Some(
                record_transport_signature(program, operation, &inputs, output, template),
            ),
            _ => None,
        };
        if let Some(valid) = passive_signature {
            return (contract.effect == Effect::Pure
                && valid
                && (residual_table
                    || inputs.iter().all(|input| passive_input(input, template))
                        && passive_input(output, template)))
            .then_some(Self::ValueTransport);
        }
        if Self::value_transport(operation, &inputs, output, template)
            || template && Self::residual_value_transport(operation, &inputs, output, rows)
        {
            return Some(Self::ValueTransport);
        }
        if contract.effect != Effect::Pure {
            return None;
        }
        if matches!(
            operation,
            CoreOp::Distinct | CoreOp::TableDistinct | CoreOp::TableUnion
        ) {
            let item = Self::set_reference_item(operation, signature)?;
            return (item.find_map(Type::variable_id).is_none()
                && passive_input(output, false)
                && program.map_or_else(
                    || scalar_evidence::structural_class(crate::types::Class::Eq, item, None),
                    |program| {
                        super::super::validate::closed_capability(
                            program,
                            crate::types::Class::Eq,
                            item,
                        )
                    },
                ))
            .then_some(Self::Leaf);
        }
        let leaf = if operation == CoreOp::StructuralRows {
            super::super::kernel_call::structural_rows_signature(program, &inputs, output)
        } else if matches!(
            operation,
            CoreOp::CsvDecode | CoreOp::CsvEncode | CoreOp::JsonDecode | CoreOp::JsonEncode
        ) {
            super::super::kernel_call::codec_signature(program, operation, &inputs, output)
        } else {
            crate::hir::NativeKernelSite::leaf_signature_domain(
                operation, &inputs, output, template,
            ) || operation == CoreOp::EqualWhole
                && program.is_some_and(|program| {
                    super::super::validate::closed_table_equality(program, &inputs, output)
                })
        };
        leaf.then_some(Self::Leaf).or_else(|| {
            crate::hir::NativeKernelSite::lifted_math_mode(operation, &inputs, output)
                .map(|_| Self::LiftedMath)
        })
    }

    /// Verify any attached physical layout against the same checked type.
    pub(crate) fn admit_reference(
        program: Option<&HirProgram>,
        operation: CoreOp,
        signature: &Type,
        schema: Option<&crate::hir::TableSchema>,
        template: bool,
    ) -> Option<Self> {
        Self::reference_contract(
            program,
            operation,
            signature,
            schema,
            template,
            Default::default(),
        )
    }

    fn residual_table_operation(operation: CoreOp) -> bool {
        matches!(
            operation,
            CoreOp::TableFrom
                | CoreOp::TableSchemaInfo
                | CoreOp::TableDescribeInfo
                | CoreOp::CrossJoin
                | CoreOp::Count
                | CoreOp::Rows
                | CoreOp::Concat
                | CoreOp::Extend
                | CoreOp::Reverse
                | CoreOp::Take
                | CoreOp::Drop
                | CoreOp::Slice
        )
    }

    pub(crate) fn residual_carrier_operation(operation: CoreOp) -> bool {
        matches!(
            operation,
            CoreOp::Absent
                | CoreOp::Present
                | CoreOp::Has
                | CoreOp::Unwrap
                | CoreOp::ResultSuccess
                | CoreOp::ResultFailure
                | CoreOp::ResOk
                | CoreOp::ResOptional
                | CoreOp::OptResult
                | CoreOp::OptJoin
                | CoreOp::OptZip
                | CoreOp::OptCollect
                | CoreOp::ResJoin
                | CoreOp::ResCollect
                | CoreOp::ResPartition
        )
    }

    pub(super) fn stored_open_reference(source: &HirProgram, def: &Definition) -> bool {
        def.formals.is_empty() && Self::open_reference(source, def)
    }

    /// A stored or directly returned reference's checked arrow supplies its
    /// future argument evidence. Its variables must be independent of any
    /// formals supplied before the reference is returned.
    pub(super) fn open_reference(source: &HirProgram, def: &Definition) -> bool {
        let node = source.node(def.body);
        let ExprKind::Reference(Target::Builtin(operation)) = node.kind else {
            return false;
        };
        let Some(spec) = crate::builtins::for_operation(operation) else {
            return false;
        };
        let residual = has_residual_row(&node.ty);
        let abstract_prefix = NativePrefixSite::arity(operation)
            .and_then(|arity| native_prefix::remaining_type(&node.ty, usize::from(arity - 1)))
            .is_some_and(native_prefix::abstract_future_row);
        let open_signature = if residual {
            !def.scheme.row_lacks.is_empty()
        } else {
            abstract_prefix && def.scheme.row_lacks.is_empty()
        };
        if (!def.formals.is_empty()
            && !matches!(operation, CoreOp::TableFrom | CoreOp::Extend)
            && !Self::residual_carrier_operation(operation))
            || !def.scheme.constraints.is_empty()
            || !open_signature
            || node.lift_mode.is_some()
            || node.callee_type.is_some()
        {
            return false;
        }
        let mut remaining = &def.scheme.ty;
        if !def.formals.is_empty() {
            let future = signature_variables(&node.ty);
            for _ in &def.formals {
                let Type::Fun(input, output) = remaining else {
                    return false;
                };
                if input
                    .find_map(|part| part.variable_id().filter(|id| future.contains(id)))
                    .is_some()
                {
                    return false;
                }
                remaining = output;
            }
        }
        if remaining != &node.ty {
            return false;
        }
        let arity = def.formals.len() + spec.arity;
        if !residual {
            let (formals, _) = formal_type_evidence(&def.scheme.ty, Some(&def.scheme), arity, None);
            return node
                .ty
                .find_map(|part| match part {
                    Type::Var(id) => (!formals.contains(id)).then_some(()),
                    _ => part.constructor_variable_id().map(|_| ()),
                })
                .is_none()
                && node.table_schema == source.instance_schema(&node.ty)
                && Self::admit_reference(
                    Some(source),
                    operation,
                    &node.ty,
                    node.table_schema.as_deref(),
                    true,
                )
                .is_some_and(Self::admits_template_layout);
        }
        let rows = ResidualRowEvidence {
            definition: Some((def, arity)),
            lexical: None,
        };
        match Self::reference_contract(
            Some(source),
            operation,
            &node.ty,
            node.table_schema.as_deref(),
            true,
            rows,
        ) {
            Some(Self::DeferredConstructor) => operation.deferred_query(),
            Some(Self::ValueTransport) => {
                Self::residual_table_operation(operation)
                    || Self::residual_carrier_operation(operation)
            }
            _ => false,
        }
    }

    pub(super) fn reference_contract(
        program: Option<&HirProgram>,
        operation: CoreOp,
        signature: &Type,
        schema: Option<&crate::hir::TableSchema>,
        template: bool,
        rows: ResidualRowEvidence<'_>,
    ) -> Option<Self> {
        let contract = Self::admit_contract(program, operation, signature, template, rows)?;
        let layout = || program.and_then(|program| program.instance_schema(signature));
        let residual = || {
            template
                && (rows.definition.is_some() || rows.lexical.is_some())
                && has_residual_row(signature)
        };
        let matches_layout = match contract {
            Self::DeferredConstructor if operation.deferred_query() => {
                let expected = layout();
                (expected.is_some() || template && signature.find_map(Type::variable_id).is_some())
                    && schema.is_none_or(|schema| expected.as_deref() == Some(schema))
            }
            Self::DeferredConstructor | Self::LiftedMath => schema.is_none(),
            Self::Leaf
                if matches!(
                    operation,
                    CoreOp::Distinct | CoreOp::Fill | CoreOp::PresentOnly
                ) =>
            {
                schema.is_none()
            }
            Self::Leaf if matches!(operation, CoreOp::TableDistinct | CoreOp::TableUnion) => {
                schema.is_some() && layout().as_deref() == schema
            }
            Self::ValueTransport
                if (matches!(operation, CoreOp::TableFrom | CoreOp::Extend)
                    || Self::residual_carrier_operation(operation))
                    && residual() =>
            {
                layout().as_deref() == schema
            }
            Self::ValueTransport
                if matches!(
                    operation,
                    CoreOp::TableDescribeInfo
                        | CoreOp::CrossJoin
                        | CoreOp::Cartesian
                        | CoreOp::Extend
                        | CoreOp::TableFrom
                ) =>
            {
                schema.is_some() && layout().as_deref() == schema
            }
            Self::ValueTransport
                if matches!(
                    operation,
                    CoreOp::TableSchemaInfo | CoreOp::Count | CoreOp::Rows
                ) =>
            {
                schema.is_none()
            }
            Self::ValueTransport if matches!(operation, CoreOp::Concat | CoreOp::Reverse) => {
                let table = matches!(signature, Type::Fun(input, _) if matches!(input.as_ref(), Type::Table(_)));
                let open_table = residual()
                    && matches!(signature, Type::Fun(input, _) if matches!(input.as_ref(),
                        Type::Table(row) if matches!(row.as_ref(), Type::Record(row) if row.tail.is_some())));
                (schema.is_some() == table || open_table) && layout().as_deref() == schema
            }
            Self::ValueTransport
                if matches!(operation, CoreOp::Take | CoreOp::Drop | CoreOp::Slice)
                    && residual() =>
            {
                layout().as_deref() == schema
            }
            Self::InertHostAction
                if matches!(
                    operation,
                    CoreOp::CsvRead | CoreOp::ArrowRead | CoreOp::ParquetRead
                ) =>
            {
                layout().as_deref() == schema
            }
            Self::ValueTransport if schema.is_some() => layout().as_deref() == schema,
            _ if operation == CoreOp::CsvDecode => {
                schema.is_some() && layout().as_deref() == schema
            }
            _ => true,
        };
        matches_layout.then_some(contract)
    }

    pub(crate) fn admits_template_layout(self) -> bool {
        matches!(self, Self::DeferredConstructor | Self::ValueTransport)
    }

    pub(super) fn set_reference_item(operation: CoreOp, signature: &Type) -> Option<&Type> {
        let Type::Fun(input, output) = signature else {
            return None;
        };
        match (operation, input.as_ref(), output.as_ref()) {
            (CoreOp::Distinct, Type::Seq(item), _) => {
                equivalent_type(input, output).then_some(item.as_ref())
            }
            (CoreOp::TableDistinct, Type::Table(row), _) => {
                equivalent_type(input, output).then_some(row.as_ref())
            }
            (CoreOp::TableUnion, Type::Table(row), Type::Fun(right, result)) => {
                (equivalent_type(input, right) && equivalent_type(input, result))
                    .then_some(row.as_ref())
            }
            _ => None,
        }
    }

    /// Recheck the signature of a scalar Mathesis template. At the source
    /// reference, `numeric` resolves each variable in its lexical scope.
    pub(crate) fn numeric_reduction_template(
        operation: CoreOp,
        signature: &Type,
        numeric: impl FnOnce(u32) -> bool,
    ) -> bool {
        let Type::Fun(input, output) = signature else {
            return false;
        };
        super::super::kernel_call::numeric_values::reduction_signature(
            operation,
            input,
            output,
            |ty| matches!(ty, Type::Var(id) if numeric(*id)),
        )
    }

    pub(crate) fn numeric_math_template(
        operation: CoreOp,
        signature: &Type,
        numeric: impl Fn(u32) -> bool,
    ) -> bool {
        let Some(spec) = crate::builtins::for_operation(operation) else {
            return false;
        };
        if !spec.callback_free_math() || signature.find_map(Type::variable_id).is_none() {
            return false;
        }
        let mut output = signature;
        let mut inputs = Vec::with_capacity(spec.arity);
        for _ in 0..spec.arity {
            let Type::Fun(input, next) = output else {
                return false;
            };
            inputs.push(input.as_ref());
            output = next;
        }
        super::super::NativeKernelSite::numeric_math_template_signature(
            operation, &inputs, output, numeric,
        )
    }

    /// Retrieve an existing checked value without changing its nominal,
    /// callable, action or deferred-plan identity. No arithmetic/contextual
    /// dispatch is performed on the transported payload.
    pub(crate) fn value_transport(
        operation: CoreOp,
        inputs: &[&Type],
        output: &Type,
        template: bool,
    ) -> bool {
        Self::passive_value_contract(operation, inputs, output)
            && passive_input(output, template)
            && inputs.iter().all(|input| passive_input(input, template))
            && Self::value_transport_signature(operation, inputs, output)
    }

    pub(in crate::compiler::hir) fn residual_value_transport(
        operation: CoreOp,
        inputs: &[&Type],
        output: &Type,
        rows: ResidualRowEvidence<'_>,
    ) -> bool {
        Self::residual_carrier_operation(operation)
            && Self::passive_value_contract(operation, inputs, output)
            && (Self::value_transport_signature(operation, inputs, output)
                || super::super::kernel_call::context_value_signature(operation, inputs, output))
            && rows.proves(inputs, output)
    }

    fn passive_value_contract(operation: CoreOp, inputs: &[&Type], output: &Type) -> bool {
        let Some(spec) = crate::builtins::for_operation(operation) else {
            return false;
        };
        let contract = spec.execution_contract(inputs, output, None);
        spec.availability == Availability::Runtime
            && spec.arity == inputs.len()
            && contract.effect == Effect::Pure
            && contract.callbacks == CallbackBehavior::NoCallbacks
    }

    fn value_transport_signature(operation: CoreOp, inputs: &[&Type], output: &Type) -> bool {
        match (operation, inputs, output) {
            (CoreOp::Absent, [], Type::Optional(_)) => true,
            (CoreOp::Present, [input], Type::Optional(output)) => equivalent_type(input, output),
            (CoreOp::Has, [Type::Optional(_)], Type::Prim(Prim::B)) => true,
            (CoreOp::Unwrap, [Type::Optional(input)], output) => equivalent_type(input, output),
            (CoreOp::ResOptional, [Type::Result(input, _)], Type::Optional(output)) => {
                equivalent_type(input, output)
            }
            (CoreOp::ResultSuccess, [input], Type::Result(output, _)) => {
                equivalent_type(input, output)
            }
            (CoreOp::ResultFailure, [input], Type::Result(_, error)) => {
                equivalent_type(input, error)
            }
            (CoreOp::ResOk, [Type::Result(..)], Type::Prim(Prim::B)) => true,
            (
                CoreOp::Lookup,
                [index, Type::Seq(input) | Type::Table(input)],
                Type::Optional(output),
            ) => **index == Type::Prim(Prim::N) && equivalent_type(input, output),
            (CoreOp::Lookup, [key, Type::Dict(expected_key, input)], Type::Optional(output)) => {
                equivalent_type(key, expected_key) && equivalent_type(input, output)
            }
            _ => false,
        }
    }
}

fn record_transport_signature(
    program: Option<&HirProgram>,
    operation: CoreOp,
    inputs: &[&Type],
    output: &Type,
    template: bool,
) -> bool {
    let lens = if operation == CoreOp::RecThen {
        output
    } else {
        inputs[0]
    };
    let Some((root, _)) = lens.lens_parts() else {
        return false;
    };
    program.is_some_and(|program| {
        (matches!(root, Type::Record(_))
            || template && matches!(root, Type::Var(_))
            || program.nominal_row(root).is_some())
            && super::super::validate::records::signature(
                program,
                operation,
                inputs,
                output,
                None,
                Span::default(),
            )
            .is_ok()
    })
}

fn passive_input(ty: &Type, template: bool) -> bool {
    // The constructor only retains this value. In particular, a nominal
    // input is never sent through numeric or contextual method dispatch.
    if !template && ty.find_map(Type::variable_id).is_some() {
        return false;
    }
    vm_whole_type(ty, true) || template && generic_value_template(ty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::NominalId;

    #[test]
    fn dense_contraction_references_require_the_promoted_result_domain() {
        let left = Type::dense_array(Type::Prim(Prim::N));
        let right = Type::dense_array(Type::Prim(Prim::Z));
        let signature = |output| {
            Type::Fun(
                Box::new(left.clone()),
                Box::new(Type::Fun(Box::new(right.clone()), Box::new(output))),
            )
        };
        for operation in [CoreOp::ArrayDot, CoreOp::ArrayMatMul] {
            let result = |primitive| {
                let ty = Type::Prim(primitive);
                if operation == CoreOp::ArrayDot {
                    ty
                } else {
                    Type::dense_array(ty)
                }
            };
            assert_eq!(
                NativeCallableContract::admit(operation, &signature(result(Prim::Z)), false),
                Some(NativeCallableContract::Leaf),
            );
            let wrong_result = signature(result(Prim::Q));
            assert!(NativeCallableContract::admit(operation, &wrong_result, false).is_none());
        }
    }

    #[test]
    fn stored_residual_table_constructor_requires_the_exact_declaration() {
        let syntax =
            crate::parser::parse("materialize:[.{id:z, | ~r}] -> #.{id:z, | ~r} := & #:\n")
                .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let definition = &program.groups[0][0];
        assert!(NativeCallableContract::stored_open_reference(
            program, definition
        ));

        let mut forged = definition.clone();
        forged
            .scheme
            .row_lacks
            .values_mut()
            .next()
            .unwrap()
            .insert("other".into());
        assert!(!NativeCallableContract::stored_open_reference(
            program, &forged
        ));

        let mut forged = program.clone();
        forged.arena[definition.body.0].table_schema = Some(std::rc::Rc::new(
            crate::hir::TableSchema::Positional(vec![]),
        ));
        assert!(!NativeCallableContract::stored_open_reference(
            &forged, definition
        ));
    }

    #[test]
    fn residual_extension_templates_require_the_appended_label_exclusion() {
        for header in ["attach", "attach(unit:())"] {
            let syntax = crate::parser::parse(&format!(
                "<< df\n{header}:.{{label:[s]}} -> #.{{id:z, | ~r}} -> #.{{id:z, label:s, | ~r}} := &df.extend\n"
            ))
            .unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let program = prepared.hir();
            let def = &program.groups[0][0];
            assert!(NativeCallableContract::open_reference(program, def));

            let mut forged = def.clone();
            let excludes = forged.scheme.row_lacks.values_mut().next().unwrap();
            assert!(excludes.remove("label"));
            assert!(!NativeCallableContract::open_reference(program, &forged));
        }
    }

    #[test]
    fn abstract_native_prefix_requires_a_quantified_incoming_row_type() {
        let syntax =
            crate::parser::parse("<< query\nlimit:n -> query[~a] -> query[~a] := &query.limit\n")
                .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let definition = &program.groups[0][0];
        assert!(NativeCallableContract::stored_open_reference(
            program, definition
        ));

        let mut forged = definition.clone();
        forged.scheme.vars.clear();
        assert!(!NativeCallableContract::stored_open_reference(
            program, &forged
        ));
    }

    #[test]
    fn stored_residual_native_capture_cannot_be_substituted_with_an_ordinary_reference() {
        let syntax = crate::parser::parse(
            "materialize:[.{id:z, | ~r}] -> #.{id:z, | ~r} := & #:\n\
             !^ =>\n    ! print (@ materialize [.{id := 1z, note := \"a\"}])\n",
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::complete_startup(ir).expect("stored open constructor startup");
        verify::module(ir, &image).unwrap();
        let capture = image
            .code
            .iter_mut()
            .find(|located| {
                matches!(
                    located.op,
                    Instruction::Capture(Capture::NativeTemplate { .. })
                )
            })
            .unwrap();
        let Instruction::Capture(Capture::NativeTemplate { dest }) = capture.op else {
            unreachable!()
        };
        capture.op = Instruction::Capture(Capture::Native { dest });
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn stored_residual_result_failure_requires_its_error_payload_and_template() {
        let syntax = crate::parser::parse(
            r#"<< df
reject:#.{id:z, | ~r} -> (s ^ #.{id:z, | ~r}) := &^0
saved := @ reject #[.{id := 1z, label := "extra"}]
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let program = ir.program();
        let def = &program.groups[0][0];
        assert!(NativeCallableContract::stored_open_reference(program, def));

        let mut forged = program.clone();
        forged.arena[def.body.0].kind = ExprKind::Reference(Target::Builtin(CoreOp::ResultSuccess));
        assert!(!NativeCallableContract::stored_open_reference(&forged, def));

        let mut image = lower::complete_startup(ir).expect("stored Result carrier");
        verify::module(ir, &image).unwrap();
        let capture = image
            .code
            .iter_mut()
            .find(|located| {
                located.source == def.body
                    && matches!(
                        located.op,
                        Instruction::Capture(Capture::NativeTemplate { .. })
                    )
            })
            .unwrap();
        let Instruction::Capture(Capture::NativeTemplate { dest }) = capture.op else {
            unreachable!()
        };
        capture.op = Instruction::Capture(Capture::Native { dest });
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn witnessed_nullary_absence_lowers_through_value_transport() {
        let syntax = crate::parser::parse(
            r#"<< df
missing(witness:#.{id:z, | ~r}):?#.{id:z, | ~r} := ?0
saved := missing #[.{id := 1z, label := "extra"}]
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("witnessed residual absence");
        verify::module(ir, &image).unwrap();
        assert!(image.sites.iter().any(|call| {
            matches!(call.callee, Callee::Native(site)
                if site.operation == CoreOp::Absent
                    && site.family == crate::hir::KernelFamily::ValueTransport)
                && call.operands.len() == 0
        }));
    }

    #[test]
    fn returned_native_template_requires_independent_future_formals() {
        for (signature, future) in [
            ("[.{tag:s, | ~s}] -> #.{tag:s, | ~s}", true),
            ("[.{id:z, | ~r}] -> #.{id:z, | ~r}", false),
        ] {
            let syntax = crate::parser::parse(&format!(
                "builder(rows:#.{{id:z, | ~r}}):{signature} := & #:\n"
            ))
            .unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let program = prepared.hir();
            let definition = &program.groups[0][0];
            assert_eq!(
                NativeCallableContract::open_reference(program, definition),
                future
            );
        }
    }

    #[test]
    fn stored_lifted_math_requires_the_exact_output_carrier_and_leaf() {
        let real = Type::Prim(Prim::R);
        let values = Type::dense_array(real.clone());
        let signature = |output| Type::Fun(Box::new(values.clone()), Box::new(output));
        assert_eq!(
            NativeCallableContract::admit(CoreOp::MathSin, &signature(values.clone()), false),
            Some(NativeCallableContract::LiftedMath)
        );
        for forged in [
            real.clone(),
            Type::Seq(Box::new(real)),
            Type::dense_array(Type::Prim(Prim::Z)),
        ] {
            assert!(
                NativeCallableContract::admit(CoreOp::MathSin, &signature(forged), false).is_none()
            );
        }
    }

    #[test]
    fn stored_window_requires_natural_bounds_and_the_same_collection_type() {
        let arrow = |a, b| Type::Fun(Box::new(a), Box::new(b));
        let values = Type::Seq(Box::new(Type::Prim(Prim::S)));
        let natural = Type::Prim(Prim::N);
        for (bound, output, expected) in [
            (
                natural.clone(),
                values.clone(),
                Some(NativeCallableContract::ValueTransport),
            ),
            (Type::Prim(Prim::Z), values.clone(), None),
            (natural, Type::Seq(Box::new(Type::Prim(Prim::B))), None),
        ] {
            let signature = arrow(bound, arrow(values.clone(), output));
            assert_eq!(
                NativeCallableContract::admit(CoreOp::Take, &signature, false),
                expected
            );
        }
    }

    #[test]
    fn deferred_references_require_exact_callback_and_query_layout_witnesses() {
        let arrow = |a, b| Type::Fun(Box::new(a), Box::new(b));
        let n = Type::Prim(Prim::N);
        let stream = Type::stream(n.clone());
        let filter = |output| {
            arrow(
                arrow(n.clone(), output),
                arrow(stream.clone(), stream.clone()),
            )
        };
        assert_eq!(
            NativeCallableContract::admit(
                CoreOp::StreamFilter,
                &filter(Type::Prim(Prim::B)),
                false
            ),
            Some(NativeCallableContract::DeferredConstructor)
        );
        assert_eq!(
            NativeCallableContract::admit(CoreOp::StreamFilter, &filter(n.clone()), false),
            None
        );
        assert_eq!(
            NativeCallableContract::admit(
                CoreOp::StreamCollect,
                &arrow(stream, Type::Seq(Box::new(n.clone()))),
                false,
            ),
            None
        );

        let parsed = crate::parser::parse("value := 1n").unwrap();
        let prepared = crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
        let program = prepared.hir();
        let row = Type::Record(crate::types::Row {
            fields: vec![("key".into(), n.clone())],
            tail: None,
        });
        let signature = arrow(Type::Table(Box::new(row.clone())), Type::query(row));
        let schema = program.instance_schema(&signature).unwrap();
        let wrong_layout = crate::hir::TableSchema::Positional(vec![n]);
        for (layout, expected) in [
            (
                Some(schema.as_ref()),
                Some(NativeCallableContract::DeferredConstructor),
            ),
            (Some(&wrong_layout), None),
        ] {
            assert_eq!(
                NativeCallableContract::admit_reference(
                    Some(program),
                    CoreOp::QueryFrom,
                    &signature,
                    layout,
                    false,
                ),
                expected
            );
        }
    }

    fn print_signature() -> Type {
        Type::Fun(
            Box::new(Type::Prim(Prim::Z)),
            Box::new(Type::Action(Box::new(Type::Result(
                Box::new(Type::Prim(Prim::Unit)),
                Box::new(Type::Nominal(NominalId {
                    id: crate::standard_errors::owner_id("ioerr").unwrap(),
                    name: "ioerr".into(),
                })),
            )))),
        )
    }

    #[test]
    fn inert_host_constructor_keeps_exact_nominal_identity_and_result_carrier() {
        let signature = print_signature();
        assert_eq!(
            NativeCallableContract::admit(CoreOp::IoPrint, &signature, false),
            Some(NativeCallableContract::InertHostAction)
        );
        for mutation in 0..4 {
            let mut forged = signature.clone();
            let Type::Fun(_, output) = &mut forged else {
                unreachable!()
            };
            let Type::Action(result) = output.as_mut() else {
                unreachable!()
            };
            let Type::Result(ok, error) = result.as_mut() else {
                unreachable!()
            };
            match mutation {
                0 => {
                    let Type::Nominal(owner) = error.as_mut() else {
                        unreachable!()
                    };
                    owner.id = 0;
                }
                1 => {
                    let Type::Nominal(owner) = error.as_mut() else {
                        unreachable!()
                    };
                    owner.name = "lookalike".into();
                }
                2 => **ok = Type::Prim(Prim::Z),
                3 => *output = Box::new(Type::Prim(Prim::Unit)),
                _ => unreachable!(),
            }
            assert_eq!(
                NativeCallableContract::admit(CoreOp::IoPrint, &forged, false),
                None,
                "forged constructor relation {mutation}"
            );
        }
        // An ordinary numeric leaf never gains nominal method dispatch.
        assert!(!crate::hir::NativeKernelSite::leaf_type_domain(
            &signature, false
        ));
        assert_eq!(
            NativeCallableContract::admit(CoreOp::IoExists, &signature, false),
            None
        );
        assert_eq!(
            NativeCallableContract::admit(CoreOp::Execute, &signature, false),
            None
        );
        assert_eq!(
            NativeCallableContract::admit(CoreOp::Map, &signature, false),
            None
        );
    }

    #[test]
    fn value_transport_preserves_payload_carrier_key_and_nominal_identity() {
        let nominal = |id| {
            Type::Nominal(NominalId {
                id,
                name: "item".into(),
            })
        };
        let payload = nominal(7);
        let index = Type::Prim(Prim::N);
        let source = Type::Seq(Box::new(payload.clone()));
        let output = Type::Optional(Box::new(payload.clone()));
        assert!(NativeCallableContract::value_transport(
            CoreOp::Lookup,
            &[&index, &source],
            &output,
            false
        ));
        for different in [nominal(8), Type::Prim(Prim::Z)] {
            assert!(!NativeCallableContract::value_transport(
                CoreOp::Lookup,
                &[&index, &source],
                &Type::Optional(Box::new(different)),
                false
            ));
        }
        assert!(!NativeCallableContract::value_transport(
            CoreOp::Lookup,
            &[&index, &output],
            &output,
            false
        ));
        let key = Type::Prim(Prim::S);
        let dictionary = Type::Dict(Box::new(key.clone()), Box::new(payload.clone()));
        assert!(NativeCallableContract::value_transport(
            CoreOp::Lookup,
            &[&key, &dictionary],
            &output,
            false
        ));
        assert!(!NativeCallableContract::value_transport(
            CoreOp::Lookup,
            &[&index, &dictionary],
            &output,
            false
        ));
        assert!(NativeCallableContract::value_transport(
            CoreOp::Unwrap,
            &[&output],
            &payload,
            false
        ));
        assert!(!NativeCallableContract::value_transport(
            CoreOp::Unwrap,
            &[&output],
            &nominal(8),
            false
        ));
        let result = Type::Result(Box::new(payload.clone()), Box::new(Type::Prim(Prim::S)));
        assert!(NativeCallableContract::value_transport(
            CoreOp::ResOptional,
            &[&result],
            &output,
            false
        ));
        for wrong in [
            Type::Optional(Box::new(nominal(8))),
            result.clone(),
            Type::Prim(Prim::B),
        ] {
            assert!(!NativeCallableContract::value_transport(
                CoreOp::ResOptional,
                &[&result],
                &wrong,
                false
            ));
        }
        assert!(!NativeCallableContract::value_transport(
            CoreOp::ResOptional,
            &[&output],
            &output,
            false
        ));
        assert!(!NativeCallableContract::value_transport(
            CoreOp::ResOk,
            &[&result],
            &output,
            false
        ));
        assert!(NativeCallableContract::value_transport(
            CoreOp::ResOk,
            &[&result],
            &Type::Prim(Prim::B),
            false,
        ));
        assert!(NativeCallableContract::value_transport(
            CoreOp::ResultSuccess,
            &[&payload],
            &result,
            false,
        ));
        assert!(!NativeCallableContract::value_transport(
            CoreOp::ResultSuccess,
            &[&nominal(8)],
            &result,
            false,
        ));
        let variable = Type::Var(7);
        let optional = Type::Optional(Box::new(variable.clone()));
        assert!(NativeCallableContract::value_transport(
            CoreOp::Unwrap,
            &[&optional],
            &variable,
            true
        ));
        assert!(!NativeCallableContract::value_transport(
            CoreOp::Unwrap,
            &[&optional],
            &Type::Var(8),
            true
        ));
        assert!(!NativeCallableContract::value_transport(
            CoreOp::Unwrap,
            &[&optional],
            &variable,
            false
        ));
    }
}
