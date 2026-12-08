//! A native call's source-bound metadata, borrowed from admitted HIR.
//! This is not permission to execute earlier, skip operands, or force a value.
use super::{
    CoreOp, ExecutionIr, ExprId, ExprKind, ExprNode, HirProgram, LiftMode, Span, TableSchema,
    Target,
};
use crate::{
    core::operation::{ContextKind, Operation},
    types::{Prim, Type},
};
use std::rc::Rc;

fn household_signature(operation: CoreOp, inputs: &[&Type], output: &Type) -> bool {
    use CoreOp::*;
    let s = Type::Prim(Prim::S);
    let seq = Type::Seq(Box::new(s.clone()));
    let optional = Type::Optional(Box::new(s.clone()));
    let checked = |value: &Type, owner: &str| {
        matches!(output, Type::Result(out, err)
            if out.as_ref() == value
                && matches!(err.as_ref(), Type::Nominal(id)
                    if id.name == owner && crate::standard_errors::owner_id(owner) == Some(id.id)))
    };
    match (operation, inputs) {
        (StrUpper | StrLower | StrTrim | StrNfc | StrNfd | StrNfkc | StrNfkd, [value]) => {
            **value == s && *output == s
        }
        (StrSplit | FsJoin, [left, right]) if **left == s && **right == s => {
            *output == if operation == StrSplit { seq } else { s }
        }
        (StrJoin, [separator, items]) => **separator == s && **items == seq && *output == s,
        (StrGraphemes, [value]) => **value == s && *output == seq,
        (StrGraphemeCount, [value]) => **value == s && *output == Type::Prim(Prim::N),
        (FsBase, [value]) => **value == s && *output == optional,
        (RxFind, [pattern, value]) => **pattern == s && **value == s && checked(&optional, "rxerr"),
        (DtDays, [value]) => **value == s && checked(&Type::Prim(Prim::Z), "dterr"),
        (DtDate, [value]) => **value == Type::Prim(Prim::Z) && checked(&s, "dterr"),
        (RenderScalar, [value]) => crate::core::textus::scalar(value) && *output == s,
        (RenderFormat, [value, settings]) => {
            crate::core::textus::scalar(value) && **settings == s && *output == s
        }
        _ => false,
    }
}

mod codecs;
pub(super) use codecs::codec_signature;
mod host_constructor;
mod lifted_primitive;
pub(super) mod numeric_values;
mod seeded;
pub(super) mod tabular_transport;
pub(crate) use seeded::{SeededMode, SeededSite};
pub(super) use tabular_transport::structural_rows_signature;

fn collection_lift_mode(inputs: &[&Type]) -> Option<LiftMode> {
    let (left, right) = match inputs {
        [left] => (*left, None),
        [left, right] => (*left, Some(*right)),
        _ => return None,
    };
    LiftMode::for_operands(left, right)
        .ok()
        .filter(|mode| *mode != LiftMode::Scalar)
}

/// The call metadata shared by a source evaluator and a verified executable
/// call site. The operation, signature, schema, evidence and source origin
/// all come from the same immutable HIR admission.
pub(crate) struct KernelCallDescriptor<'hir> {
    operation: CoreOp,
    operands: &'hir [ExprId],
    source: &'hir ExprNode,
}

impl<'hir> ExecutionIr<'hir> {
    /// Return metadata for the ordinary post-operand native dispatcher.
    /// The caller must already have selected the source evaluation schedule.
    pub(crate) fn kernel_call(self, origin: ExprId) -> Option<KernelCallDescriptor<'hir>> {
        let source = self.program().arena.get(origin.0)?;
        let ExprKind::Call(Target::Builtin(operation), operands) = &source.kind else {
            return None;
        };
        // These are application/control protocols, not calls into the
        // dispatcher with one already-evaluated value per HIR operand.
        if matches!(
            operation,
            CoreOp::Apply | CoreOp::ApplyTuple | CoreOp::Default
        ) || matches!(source.evidence, Some(Operation::ScalarLift))
        {
            return None;
        }
        Some(KernelCallDescriptor {
            operation: *operation,
            operands,
            source,
        })
    }
}

impl<'hir> KernelCallDescriptor<'hir> {
    pub(crate) fn operation(&self) -> CoreOp {
        self.operation
    }

    pub(crate) fn operands(&self) -> &'hir [ExprId] {
        self.operands
    }

    pub(crate) fn result(&self) -> &'hir Type {
        match &self.source.evidence {
            Some(Operation::Numeric { result, .. }) => result,
            _ => &self.source.ty,
        }
    }

    pub(crate) fn schema(&self) -> Option<&'hir Rc<TableSchema>> {
        self.source.table_schema.as_ref()
    }

    pub(crate) fn lift(&self) -> Option<LiftMode> {
        self.source.lift_mode
    }

    pub(crate) fn span(&self) -> Span {
        self.source.span
    }

    /// Lowering preserves the authored spelling when checked operands
    /// select a contextual, stream or query kernel. Reconstruct that selection
    /// rather than comparing the surface operation with its lowered target.
    pub(super) fn source_operation_matches(&self, ir: ExecutionIr<'_>) -> bool {
        let Some(Operation::Builtin(name)) = &self.source.evidence else {
            return false;
        };
        if crate::builtins::for_operation(self.operation).is_some_and(|spec| name == spec.canonical)
        {
            // Internal collection targets need not expose a source alias.
            return true;
        }
        let Some(surface) = crate::builtins::lookup(name).and_then(|spec| spec.op) else {
            return false;
        };
        if let (CoreOp::Map, [_, input]) = (surface, self.operands) {
            if let Some(selected) = ContextKind::outer(&ir.program().node(*input).ty)
                .and_then(|kind| surface.contextual_kernel_for(kind))
            {
                return selected == self.operation;
            }
        }
        if matches!(
            (surface, self.operation),
            (
                CoreOp::ComposedWrap,
                CoreOp::ActResWrap | CoreOp::ActOptWrap
            ) | (
                CoreOp::ComposedUnwrap,
                CoreOp::ActResUnwrap | CoreOp::ActOptUnwrap
            )
        ) {
            return true;
        }
        if surface.context_alias() {
            let (first, second) = match (surface.contextual_unary_alias(), self.operands) {
                (true, [first]) => (first, None),
                (false, [first, second]) => (first, Some(&ir.program().node(*second).ty)),
                _ => return false,
            };
            return surface
                .context_selector(&ir.program().node(*first).ty, second)
                .and_then(|argument| surface.context_identity(argument, Some(self.result())))
                == Some(self.operation);
        }
        let selected = surface
            .collection_operands()
            .iter()
            .filter_map(|&index| self.operands.get(index))
            .find_map(|&operand| surface.collection_kernel(&ir.program().node(operand).ty))
            .unwrap_or(surface);
        selected == self.operation
    }
}

/// These whole-value calls have no pre-operand HIR rewriting or speculative
/// numerical schedule of their own. Terminals may request callbacks via the
/// existing guarded native bridge; constructors do not request them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KernelFamily {
    Dense,
    OrdinaryDenseUnary,
    ExactRootRead,
    StartupData,
    StartupNumericData,
    Spectrum,
    Query,
    Stream,
    ClosedOptional,
    /// A source-bound pure operation which cannot invoke authored code.
    Leaf,
    /// A passive collection operation with payload types supplied by a callable.
    CollectionTemplate,
    /// A named table extension whose columns have verified empty producers.
    EmptyExtension,
    /// Materialize a checked layout from a verified empty row or column value.
    EmptyTable,
    /// Materialize a checked layout with absent values in unresolved columns.
    AbsentTable,
    /// Retrieve an existing value with an exact checked payload relation.
    ValueTransport,
    /// Inert, source-checked construction; grants belong to a later force.
    HostConstructor,
    /// Constructs an inert stream/query plan; this does not own later demand.
    DeferredConstructor,
}

/// Small executable site. Its authored origin is independently checked
/// against both the actual instruction and the operand register window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NativeKernelSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) family: KernelFamily,
}

impl NativeKernelSite {
    /// A checked merge uses one post-operand kernel for both layouts.
    pub(crate) fn admit_record_merge(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        strict: bool,
    ) -> Option<Self> {
        Self::record_merge(ir, origin, strict, false)
    }

    /// The complete callable signature binds the same residual on input and
    /// output. Its returned fixed fields witness the additional exclusions.
    pub(crate) fn admit_record_prefix(
        ir: ExecutionIr<'_>,
        definition: &super::Definition,
    ) -> Option<Self> {
        let [formal] = definition.formals.as_slice() else {
            return None;
        };
        let Type::Fun(input, output) = &definition.scheme.ty else {
            return None;
        };
        let (Type::Record(input_row), Type::Record(output_row)) = (input.as_ref(), output.as_ref())
        else {
            return None;
        };
        let tail = input_row.tail?;
        let excludes = definition.scheme.row_lacks.get(&tail)?;
        let origin = definition.body;
        let call = ir.kernel_call(origin)?;
        let [left, right] = call.operands() else {
            return None;
        };
        let source = ir.program();
        let right = source.node(*right);
        let Type::Record(prefix) = &source.node(*left).ty else {
            return None;
        };
        use super::executable::equivalent_type;
        if prefix.fields.is_empty()
            || prefix.tail.is_some()
            || !matches!(right.kind, ExprKind::Load(symbol) if symbol == *formal)
            || !equivalent_type(input, &right.ty)
            || !equivalent_type(output, call.result())
            || output_row.tail != Some(tail)
            || !definition.scheme.vars.contains(&tail)
            || definition.scheme.row_lacks.len() != 1
            || excludes.len() != output_row.fields.len()
            || !output_row
                .fields
                .iter()
                .all(|(label, _)| excludes.contains(label))
        {
            return None;
        }
        Self::record_merge(ir, origin, true, true)
    }

    fn record_merge(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        strict: bool,
        witnessed_prefix: bool,
    ) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let [left, right] = call.operands() else {
            return None;
        };
        let program = ir.program();
        let inputs = [&program.node(*left).ty, &program.node(*right).ty];
        let [Type::Record(left), Type::Record(right)] = inputs else {
            return None;
        };
        // A nonempty left prefix needs independent evidence that the
        // unknown right fields cannot contain any of its labels.
        if call.operation() != CoreOp::RecMerge
            || call.lift().is_some()
            || call.source.callee_type.is_some()
            || call.result() != &call.source.ty
            || !call.source_operation_matches(ir)
            || !strict && (left.tail.is_some() || right.tail.is_some())
            || right.tail.is_some() && !left.fields.is_empty() && !witnessed_prefix
            || !left
                .fields
                .iter()
                .chain(&right.fields)
                .all(|(_, field)| Self::leaf_type_domain(field, strict))
        {
            return None;
        }
        super::validate::records::signature(
            program,
            CoreOp::RecMerge,
            &inputs,
            call.result(),
            Some(call.operands()),
            call.span(),
        )
        .ok()?;
        Some(Self {
            origin,
            operation: CoreOp::RecMerge,
            family: KernelFamily::Leaf,
        })
    }

    /// Verified named lens operations and checked field removal.
    pub(crate) fn admit_record_lens(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        strict: bool,
    ) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let program = ir.program();
        let operation = call.operation();
        let (root, focus) = match (operation, call.operands()) {
            (CoreOp::RecPath, [_]) => call.result().lens_parts()?,
            (CoreOp::RecThen, [_, _]) if strict => call.result().lens_parts()?,
            (CoreOp::RecSet, [lens, _, _]) => program.node(*lens).ty.lens_parts()?,
            (CoreOp::RecGet | CoreOp::RecPreview, [lens, _]) if strict => {
                program.node(*lens).ty.lens_parts()?
            }
            (CoreOp::RecDrop, [selector, _]) if strict => {
                let Type::Fun(root, focus) = &program.node(*selector).ty else {
                    return None;
                };
                (root.as_ref(), focus.as_ref())
            }
            _ => return None,
        };
        let row = match root {
            Type::Record(row) => std::borrow::Cow::Borrowed(row),
            _ if strict => std::borrow::Cow::Owned(program.nominal_row(root)?),
            _ => return None,
        };
        let field_type = |ty| {
            Self::leaf_type_domain(ty, strict)
                || strict
                    && (super::executable::value_transport_type(ty)
                        || super::executable::structural_value_type_in(ty, true, true))
        };
        let open = row.tail.is_some();
        if call.lift().is_some()
            || call.source.callee_type.is_some()
            || call.result() != &call.source.ty
            || !call.source_operation_matches(ir)
            || open && !strict
            || !row.fields.iter().all(|(_, field)| field_type(field))
            || !field_type(focus)
        {
            return None;
        }
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &program.node(*id).ty)
            .collect();
        super::validate::records::signature(
            program,
            operation,
            &inputs,
            call.result(),
            Some(call.operands()),
            call.span(),
        )
        .ok()?;
        Some(Self {
            origin,
            operation,
            family: KernelFamily::Leaf,
        })
    }

    /// A passive retrieval is separate from numeric leaf dispatch. In
    /// particular, transporting a nominal/action/callable value does not
    /// authorize executing any operation belonging to that payload.
    pub(crate) fn admit_value_transport(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        Self::value_transport(ir, origin, false, Default::default())
    }

    pub(crate) fn admit_generic_value_transport(
        ir: ExecutionIr<'_>,
        origin: ExprId,
    ) -> Option<Self> {
        Self::value_transport(ir, origin, true, Default::default())
    }

    pub(in crate::compiler::hir) fn admit_residual_value_transport(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        rows: super::executable::ResidualRowEvidence<'_>,
    ) -> Option<Self> {
        Self::value_transport(ir, origin, true, rows)
    }

    fn value_transport(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        template: bool,
        rows: super::executable::ResidualRowEvidence<'_>,
    ) -> Option<Self> {
        use super::executable::NativeCallableContract;
        let call = ir.kernel_call(origin)?;
        if call.lift().is_some()
            || call.source.callee_type.is_some()
            || call.result() != &call.source.ty
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &ir.program().node(*id).ty)
            .collect();
        let output = call.result();
        (NativeCallableContract::value_transport(call.operation(), &inputs, output, template)
            || template
                && NativeCallableContract::residual_value_transport(
                    call.operation(),
                    &inputs,
                    output,
                    rows,
                )
                && call.schema() == ir.program().instance_schema(output).as_ref())
        .then_some(Self {
            origin,
            operation: call.operation(),
            family: KernelFamily::ValueTransport,
        })
    }

    /// A general post-operand deferred constructor. Capturing a callable is
    /// not invoking it: consumers must independently own every reached demand
    /// callback, regardless of where this plan was constructed or stored.
    pub(crate) fn admit_deferred_constructor(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        Self::deferred_constructor(ir, origin, false, Default::default())
    }

    pub(super) fn admit_typed_deferred(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        rows: super::executable::ResidualRowEvidence<'_>,
    ) -> Option<Self> {
        Self::deferred_constructor(ir, origin, true, rows)
    }

    fn deferred_constructor(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        structural: bool,
        rows: super::executable::ResidualRowEvidence<'_>,
    ) -> Option<Self> {
        use crate::{
            builtins::{Availability, Effect},
            core::semantics::CallbackBehavior,
        };
        let call = ir.kernel_call(origin)?;
        let spec = crate::builtins::for_operation(call.operation())?;
        let closed = |ty: &Type| {
            ty.find_map(|part| {
                (matches!(
                    part,
                    Type::Var(_) | Type::ApplyCtor(..) | Type::Constructor(_) | Type::Nominal(_)
                ) || matches!(part, Type::Record(row) if row.tail.is_some())
                    || matches!(part, Type::Applied(..))
                        && part.array_element().is_none()
                        && part.stream_element().is_none()
                        && part.query_row().is_none())
                .then_some(())
            })
            .is_none()
        };
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &ir.program().node(*id).ty)
            .collect();
        let query = call.operation().deferred_query();
        let representation = if structural {
            let residual = query && rows.proves(&inputs, call.result());
            let layout = if query {
                match ir.program().instance_schema(call.result()) {
                    Some(expected) => call.schema() == Some(&expected),
                    None => {
                        call.schema().is_none()
                            && (matches!(call.result().query_row(), Some(Type::Var(_)))
                                || residual
                                    && matches!(call.result().query_row(),
                                        Some(Type::Record(row)) if row.tail.is_some()))
                    }
                }
            } else {
                call.schema().is_none()
            };
            (call.operation().lazy_stream() || query)
                && (residual
                    || std::iter::once(call.result())
                        .chain(inputs.iter().copied())
                        .all(super::executable::value_transport_type))
                && layout
                && super::validate::deferred_signature(
                    Some(ir.program()),
                    call.operation(),
                    &inputs,
                    call.result(),
                )
        } else {
            closed(call.result()) && inputs.iter().all(|ty| closed(ty))
        };
        let contract = spec.execution_contract(&inputs, call.result(), call.lift());
        (spec.availability == Availability::Runtime
            && spec.arity == inputs.len()
            && call.lift().is_none()
            && call.source.callee_type.is_none()
            && call.result() == &call.source.ty
            && representation
            && contract.effect == Effect::Pure
            && contract.callbacks == CallbackBehavior::DeferredConstruction
            && call.source_operation_matches(ir))
        .then_some(Self {
            origin,
            operation: call.operation(),
            family: KernelFamily::DeferredConstructor,
        })
    }

    /// Ordinary post-operand execution, independent of the owner's source
    /// construct. Purity alone does not authorize native execution: the
    /// operation must also prove it cannot invoke authored computations.
    pub(crate) fn admit_leaf(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        Self::admit_lifted_math(ir, origin)
            .or_else(|| Self::admit_leaf_with_equality(ir, origin, closed_structural_equality))
    }

    /// Admit only the exact sequence or dense lift selected from checked
    /// operands. The shared kernel checks lengths, layout and arithmetic.
    pub(super) fn admit_lifted_math(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let mode = call.lift().filter(|mode| *mode != LiftMode::Scalar)?;
        let operation = call.operation();
        if call.schema().is_some()
            || call.source.callee_type.is_some()
            || call.result() != &call.source.ty
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &ir.program().node(*id).ty)
            .collect();
        (Self::lifted_math_mode(operation, &inputs, call.result()) == Some(mode)).then_some(Self {
            origin,
            operation,
            family: KernelFamily::Leaf,
        })
    }

    pub(super) fn lifted_math_mode(
        operation: CoreOp,
        inputs: &[&Type],
        output: &Type,
    ) -> Option<LiftMode> {
        use crate::builtins::{Availability, Effect, Shape};

        let spec = crate::builtins::for_operation(operation)?;
        if !spec.callback_free_math()
            || spec.shape != Shape::Elementwise
            || spec.availability != Availability::Runtime
            || spec.effect != Effect::Pure
            || operation.lift_arity() != Some(inputs.len())
            || !Self::leaf_type_domain(output, false)
            || !inputs.iter().all(|ty| Self::leaf_type_domain(ty, false))
        {
            return None;
        }
        let mode = collection_lift_mode(inputs)?;
        super::validate::mathesis_signature(spec, inputs, output, Span::default())
            .is_ok()
            .then_some(mode)
    }

    pub(super) fn admit_leaf_with_equality(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        checked_equality: impl FnOnce(&Type) -> bool,
    ) -> Option<Self> {
        Self::admit_leaf_in_domain(ir, origin, false, checked_equality)
    }

    pub(super) fn admit_collection_template(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        variables: &[u32],
        rows: super::executable::ResidualRowEvidence<'_>,
    ) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        if operation == CoreOp::Count {
            let [input] = call.operands() else {
                return None;
            };
            let input = &ir.program().node(*input).ty;
            let output = call.result();
            if matches!(input, Type::Table(_))
                && *output == Type::Prim(Prim::N)
                && call.lift().is_none()
                && call.source.callee_type.is_none()
                && call.schema().is_none()
                && call.source_operation_matches(ir)
                && rows.proves(&[input], output)
            {
                return Some(Self {
                    origin,
                    operation,
                    family: KernelFamily::CollectionTemplate,
                });
            }
        }
        let dense_read = matches!(
            operation,
            CoreOp::ArrayShape | CoreOp::ArrayRavel | CoreOp::Flatten
        );
        let dense_view = matches!(operation, CoreOp::Transpose | CoreOp::ArraySection);
        let dense_lookup = operation == CoreOp::Lookup
            && call.lift().is_none()
            && call.schema().is_none()
            && call.source_operation_matches(ir)
            && matches!(call.operands(), [coords, input] if dense_lookup_signature(
                &ir.program().node(*coords).ty, &ir.program().node(*input).ty, call.result(),
            ));
        if variables.is_empty()
            || !(dense_read
                || dense_view
                || dense_lookup
                || operation == CoreOp::Count
                || matches!(
                    operation,
                    CoreOp::ArrayForm | CoreOp::ArrayStack | CoreOp::ArrayAxes
                )
                || operation.callback_free_sequence_product()
                || operation.callback_free_indexed_sequence()
                || operation.callback_free_context_value())
            || std::iter::once(call.result())
                .chain(call.operands().iter().map(|id| &ir.program().node(*id).ty))
                .any(|ty| {
                    ty.find_map(|part| part.variable_id().filter(|id| !variables.contains(id)))
                        .is_some()
                })
        {
            return None;
        }
        let mut site = if dense_read {
            Self::dense_read(ir, origin, true, true)
        } else if dense_view {
            let spec = crate::builtins::for_operation(operation)?;
            (call.lift().is_none()
                && call.source.callee_type.is_none()
                && call.schema().is_none()
                && call.result() == &call.source.ty
                && dense_view_signature(ir, &call, spec, true))
            .then_some(Self {
                origin,
                operation,
                family: KernelFamily::Dense,
            })
        } else if operation == CoreOp::ArrayForm {
            Self::dense_form(ir, origin, true, true)
        } else {
            Self::admit_leaf_in_domain(ir, origin, true, closed_structural_equality)
        }?;
        site.family = KernelFamily::CollectionTemplate;
        Some(site)
    }

    pub(super) fn admit_numeric_reduction_template(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        numeric: impl FnOnce(u32) -> bool,
    ) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        let element = match call.operation() {
            CoreOp::ArraySumAxis | CoreOp::ArraySumAxes => call.result().array_element()?,
            CoreOp::Sum | CoreOp::Product | CoreOp::Min | CoreOp::Max | CoreOp::StdDev => {
                let [input] = call.operands() else {
                    return None;
                };
                let input = &ir.program().node(*input).ty;
                return (call.lift().is_none()
                    && call.schema().is_none()
                    && call.source.callee_type.is_none()
                    && call.result() == &call.source.ty
                    && call.source_operation_matches(ir)
                    && numeric_values::reduction_signature(
                        operation,
                        input,
                        call.result(),
                        |ty| matches!(ty, Type::Var(id) if numeric(*id)),
                    ))
                .then_some(Self {
                    origin,
                    operation,
                    family: KernelFamily::CollectionTemplate,
                });
            }
            _ => return None,
        };
        let Type::Var(element) = element else {
            return None;
        };
        if !numeric(*element) {
            return None;
        }
        let mut site = Self::admit_leaf_in_domain(ir, origin, true, closed_structural_equality)?;
        site.family = KernelFamily::CollectionTemplate;
        Some(site)
    }

    pub(super) fn admit_numeric_math_template(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        numeric: impl Fn(u32) -> bool,
    ) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        if !crate::builtins::for_operation(operation).is_some_and(|spec| spec.callback_free_math())
            || !matches!(call.lift(), None | Some(LiftMode::Scalar))
            || call.source.callee_type.is_some()
            || call.schema().is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let source = ir.program();
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &source.node(*id).ty)
            .collect();
        Self::numeric_math_template_signature(operation, &inputs, call.result(), numeric).then_some(
            Self {
                origin,
                operation,
                family: KernelFamily::CollectionTemplate,
            },
        )
    }

    pub(super) fn numeric_math_template_signature(
        operation: CoreOp,
        inputs: &[&Type],
        output: &Type,
        numeric: impl Fn(u32) -> bool,
    ) -> bool {
        use crate::builtins::{Availability, Effect, Shape};

        crate::builtins::for_operation(operation).is_some_and(|spec| {
            spec.callback_free_math()
                && matches!(spec.shape, Shape::Scalar | Shape::Elementwise)
                && spec.availability == Availability::Runtime
                && spec.effect == Effect::Pure
                && spec.arity == inputs.len()
                && inputs.iter().any(|ty| matches!(ty, Type::Var(_)))
                && inputs.iter().all(|ty| match ty {
                    Type::Var(id) => numeric(*id),
                    Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R) => true,
                    _ => false,
                })
                && super::validate::mathesis_signature(spec, inputs, output, Span::default())
                    .is_ok()
        })
    }

    fn admit_leaf_in_domain(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        template: bool,
        checked_equality: impl FnOnce(&Type) -> bool,
    ) -> Option<Self> {
        use crate::{
            builtins::{Availability, Effect},
            core::semantics::CallbackBehavior,
        };

        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        if operation == CoreOp::RecMerge {
            return Self::admit_record_merge(ir, origin, false);
        }
        if matches!(
            operation,
            CoreOp::TableSchemaInfo
                | CoreOp::TableDescribeInfo
                | CoreOp::Fill
                | CoreOp::PresentOnly
                | CoreOp::CrossJoin
        ) || operation == CoreOp::Cartesian && matches!(call.result(), Type::Table(_))
        {
            return Self::admit_relational_leaf(ir, origin, call);
        }
        if matches!(
            operation,
            CoreOp::TableUnion | CoreOp::TableDistinct | CoreOp::Distinct
        ) {
            return Self::admit_set_leaf(ir, origin, call, checked_equality);
        }
        if matches!(
            operation,
            CoreOp::Concat
                | CoreOp::TableFrom
                | CoreOp::Extend
                | CoreOp::Reverse
                | CoreOp::Flatten
                | CoreOp::Transpose
        ) || matches!(operation, CoreOp::Take | CoreOp::Drop | CoreOp::Slice)
            && matches!(call.result(), Type::Table(_) | Type::Seq(_))
        {
            return Self::admit_collection_transport(ir, origin, call);
        }
        if matches!(operation, CoreOp::ArrayGet | CoreOp::ArrayBindVector) {
            return Self::admit_dense_access(ir, origin, call, template);
        }
        let spec = crate::builtins::for_operation(operation)?;
        // Dense reads, section and binary contractions retain their own
        // direct admission and schedule.
        if matches!(
            operation,
            CoreOp::ArrayShape
                | CoreOp::ArrayRavel
                | CoreOp::ArraySection
                | CoreOp::ArrayDot
                | CoreOp::ArrayMatMul
        ) {
            return None;
        }
        // These constructors need their own source/schema certificates.
        // Callback freedom alone does not establish that boundary.
        if matches!(
            operation,
            CoreOp::ArrayForm | CoreOp::TableFrom | CoreOp::TableRows
        ) || spec.availability != Availability::Runtime
            || spec.arity != call.operands().len()
            || !matches!(call.lift(), None | Some(LiftMode::Scalar))
            || call.source.callee_type.is_some()
            || call.result() != &call.source.ty
        {
            return None;
        }
        if (operation.callback_free_tensor()
            || operation.callback_free_indexed_sequence()
            || operation.callback_free_sequence_product()
            || operation.callback_free_context_value())
            && (call.lift().is_some()
                || call.schema().is_some()
                || !call.source_operation_matches(ir))
        {
            return None;
        }
        if (spec.callback_free_math() || spec.callback_free_algebra())
            && (call.schema().is_some() || !call.source_operation_matches(ir))
        {
            return None;
        }
        if (operation.callback_free_household() || operation.callback_free_numeric_values())
            && (call.lift().is_some()
                || call.schema().is_some()
                || !call.source_operation_matches(ir))
        {
            return None;
        }
        if operation == CoreOp::RenderFormat {
            let &[value, settings] = call.operands() else {
                return None;
            };
            let ExprKind::Literal(super::Literal::String(options)) =
                &ir.program().node(settings).kind
            else {
                return None;
            };
            let options = crate::core::textus::parse_options(options).ok()?;
            if options.precision.is_some()
                && !crate::core::textus::supports_precision(&ir.program().node(value).ty)
            {
                return None;
            }
        }
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &ir.program().node(*id).ty)
            .collect();
        let verified = if matches!(
            operation,
            CoreOp::CsvDecode | CoreOp::CsvEncode | CoreOp::JsonDecode | CoreOp::JsonEncode
        ) {
            let program = ir.program();
            let schema_verified = if operation == CoreOp::CsvDecode {
                call.schema().is_some()
                    && program.instance_schema(call.result()).as_ref() == call.schema()
            } else {
                call.schema().is_none()
            };
            call.lift().is_none()
                && call.source_operation_matches(ir)
                && schema_verified
                && codec_signature(Some(program), operation, &inputs, call.result())
        } else if operation == CoreOp::EqualWhole
            && matches!(inputs.as_slice(), [Type::Table(_), Type::Table(_)])
        {
            matches!(call.lift(), None | Some(LiftMode::Scalar))
                && call.schema().is_none()
                && call.source_operation_matches(ir)
                && super::validate::closed_table_equality(ir.program(), &inputs, call.result())
        } else {
            Self::leaf_signature_domain(operation, &inputs, call.result(), template)
        };
        if !verified {
            return None;
        }
        let contract = spec.execution_contract(&inputs, call.result(), call.lift());
        (contract.effect == Effect::Pure && contract.callbacks == CallbackBehavior::NoCallbacks)
            .then_some(Self {
                origin,
                operation,
                family: KernelFamily::Leaf,
            })
    }

    pub(super) fn admit_dictionary_equality(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        use super::executable::{equivalent_type, value_transport_type};
        use crate::types::Class;

        let call = ir.kernel_call(origin)?;
        let [left, right] = call.operands() else {
            return None;
        };
        if call.operation() != CoreOp::EqualWhole
            || call.result() != &Type::Prim(Prim::B)
            || !matches!(call.lift(), None | Some(LiftMode::Scalar))
            || call.schema().is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let source = ir.program();
        let left = &source.node(*left).ty;
        let right = &source.node(*right).ty;
        (matches!(left, Type::Dict(..))
            && equivalent_type(left, right)
            && value_transport_type(left)
            && super::validate::closed_capability(source, Class::Eq, left))
        .then_some(Self {
            origin,
            operation: CoreOp::EqualWhole,
            family: KernelFamily::Leaf,
        })
    }

    fn admit_dense_access(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        call: KernelCallDescriptor<'_>,
        template: bool,
    ) -> Option<Self> {
        use super::executable::value_transport_type;
        let [first, source] = call.operands() else {
            return None;
        };
        let first = ir.program().node(*first);
        let input = &ir.program().node(*source).ty;
        let output = call.result();
        if call.lift().is_some()
            || call.schema() != ir.program().instance_schema(output).as_ref()
            || call.source.callee_type.is_some()
            || output != &call.source.ty
            || !call.source_operation_matches(ir)
            || ![input, output].into_iter().all(|ty| {
                *ty == Type::Never
                    || value_transport_type(ty)
                        && (template || ty.find_map(Type::variable_id).is_none())
            })
        {
            return None;
        }
        let operation = call.operation();
        let valid = if operation == CoreOp::ArrayBindVector {
            super::validate::checked_dense_binding(first, input, output)
        } else {
            super::validate::dense_signature(operation, &[&first.ty, input], output, call.span())
                .is_ok()
        };
        valid.then_some(Self {
            origin,
            operation,
            family: KernelFamily::Leaf,
        })
    }

    fn admit_relational_leaf(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        call: KernelCallDescriptor<'_>,
    ) -> Option<Self> {
        if call.lift().is_some()
            || call.source.callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let ty = |id| &ir.program().node(id).ty;
        let operation = call.operation();
        let valid = match (operation, call.operands(), call.result(), call.schema()) {
            (CoreOp::TableSchemaInfo, [table], result, None) => {
                table_inspector_signature(operation, &[ty(*table)], result)
            }
            (CoreOp::TableDescribeInfo, [table], result, Some(layout)) => {
                table_inspector_signature(operation, &[ty(*table)], result)
                    && ir.program().instance_schema(result).as_ref() == Some(layout)
            }
            (CoreOp::CrossJoin | CoreOp::Cartesian, [left, right], result, Some(layout)) => {
                tabular_transport::cross_join_signature(&[ty(*left), ty(*right)], result)
                    && ir.program().instance_schema(result).as_ref() == Some(layout)
            }
            (CoreOp::Fill, [replacement, source], result, None) => {
                optional_sequence_signature(operation, &[ty(*replacement), ty(*source)], result)
            }
            (CoreOp::PresentOnly, [source], result, None) => {
                optional_sequence_signature(operation, &[ty(*source)], result)
            }
            _ => false,
        };
        valid.then_some(Self {
            origin,
            operation,
            family: KernelFamily::Leaf,
        })
    }

    pub(super) fn admit_nominal_set(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        Self::admit_set_leaf(ir, origin, call, |item| {
            item.find_map(|part| part.nominal_parts().map(|_| ()))
                .is_some()
                && super::validate::closed_capability(ir.program(), crate::types::Class::Eq, item)
        })
    }

    fn admit_set_leaf(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        call: KernelCallDescriptor<'_>,
        checked_equality: impl FnOnce(&Type) -> bool,
    ) -> Option<Self> {
        use super::executable::equivalent_type;
        let program = ir.program();
        let operation = call.operation();
        let result = call.result();
        let ty = |id| &program.node(id).ty;
        if call.lift().is_some()
            || call.source.callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let item = match (operation, call.operands(), result) {
            (CoreOp::Distinct, [input], Type::Seq(item))
                if call.schema().is_none() && equivalent_type(ty(*input), result) =>
            {
                item
            }
            (CoreOp::TableDistinct, [input], Type::Table(row))
                if equivalent_type(ty(*input), result) =>
            {
                row
            }
            (CoreOp::TableUnion, [left, right], Type::Table(row))
                if equivalent_type(ty(*left), result) && equivalent_type(ty(*right), result) =>
            {
                row
            }
            _ => return None,
        };
        if let Type::Table(row) = result {
            let layout_matches = if matches!(row.as_ref(), Type::Var(_)) {
                call.schema().is_none()
            } else {
                program.instance_schema(result).as_ref() == Some(call.schema()?)
            };
            if !layout_matches {
                return None;
            }
        }
        checked_equality(item).then_some(Self {
            origin,
            operation,
            family: KernelFamily::Leaf,
        })
    }

    pub(crate) fn leaf_signature_domain(
        operation: CoreOp,
        inputs: &[&Type],
        output: &Type,
        template: bool,
    ) -> bool {
        if matches!(operation, CoreOp::Fill | CoreOp::PresentOnly) {
            return optional_sequence_signature(operation, inputs, output)
                && std::iter::once(output)
                    .chain(inputs.iter().copied())
                    .all(|ty| {
                        super::executable::value_transport_type(ty)
                            && (template || ty.find_map(Type::variable_id).is_none())
                    });
        }
        if matches!(
            operation,
            CoreOp::CsvDecode | CoreOp::CsvEncode | CoreOp::JsonDecode | CoreOp::JsonEncode
        ) {
            return codec_signature(None, operation, inputs, output);
        }
        if operation == CoreOp::Count {
            if *output == Type::Never {
                return inputs == [&Type::Never];
            }
            return *output == Type::Prim(Prim::N)
                && matches!(inputs, [input] if
                    (matches!(input, Type::Seq(_) | Type::Table(_) | Type::Dict(..) | Type::Prim(Prim::S))
                        || input.array_element().is_some())
                    && super::executable::value_transport_type(input)
                    && (template || input.find_map(Type::variable_id).is_none()));
        }
        if operation == CoreOp::CrossJoin {
            return !std::iter::once(output)
                .chain(inputs.iter().copied())
                .any(|ty| ty.find_map(Type::variable_id).is_some())
                && tabular_transport::cross_join_signature(inputs, output);
        }
        if matches!(
            operation,
            CoreOp::OptCollect
                | CoreOp::ResCollect
                | CoreOp::SeqCollect
                | CoreOp::ResPartition
                | CoreOp::ResJoin
        ) {
            return context_value_signature(operation, inputs, output)
                && std::iter::once(output)
                    .chain(inputs.iter().copied())
                    .all(|ty| {
                        super::executable::value_transport_type(ty)
                            && (template || ty.find_map(Type::variable_id).is_none())
                    });
        }
        if operation.callback_free_household() {
            return household_signature(operation, inputs, output);
        }
        if operation.callback_free_numeric_values() {
            return numeric_values::numeric_value_signature(operation, inputs, output);
        }
        if let Some(spec) =
            crate::builtins::for_operation(operation).filter(|spec| spec.callback_free_math())
        {
            if matches!(
                spec.statistica_family(),
                Some(
                    crate::builtins::MathFamily::Probability
                        | crate::builtins::MathFamily::Random
                        | crate::builtins::MathFamily::Regression
                )
            ) {
                // Validate closed inputs and the exact registry result, including
                // nominal identities and regression record fields.
                return std::iter::once(output)
                    .chain(inputs.iter().copied())
                    .all(|ty| ty.find_map(Type::variable_id).is_none())
                    && super::validate::mathesis_signature(spec, inputs, output, Span::default())
                        .is_ok();
            }
            // Scalar Mathesis has an exact catalogued signature, including the
            // nominal error of the checked variants. Polynomial and statistical
            // operations also verify their coefficient or series carriers.
            let scalar_inputs = inputs.iter().all(|ty| {
                matches!(
                    ty,
                    Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R)
                )
            });
            let series = spec.statistica_family() == Some(crate::builtins::MathFamily::Statistical);
            if matches!(operation, CoreOp::StatFreq | CoreOp::StatMode)
                && !matches!(inputs, [ty] if {
                    let item = match ty {
                        Type::Seq(item) => Some(item.as_ref()),
                        ty => ty.array_element(),
                    };
                    item.is_some_and(closed_structural_equality)
                })
            {
                return false;
            }
            return (scalar_inputs
                || (spec.polynomial() || series)
                    && inputs.iter().all(|ty| Self::leaf_type_domain(ty, false)))
                && super::validate::mathesis_signature(spec, inputs, output, Span::default())
                    .is_ok();
        }
        if let Some(spec) =
            crate::builtins::for_operation(operation).filter(|spec| spec.callback_free_algebra())
        {
            // The registry verifies concrete carriers and the exact nominal
            // error, including factor records and retained solver results.
            return inputs.iter().all(|ty| Self::leaf_type_domain(ty, false))
                && super::validate::algebra_signature(spec, inputs, output, Span::default())
                    .is_ok();
        }
        // Explain reads only the verified plan metadata. It never demands
        // the row, even when the plan carries a nominal or generic row.
        if operation == CoreOp::QueryExplain {
            return matches!(inputs, [input] if input.query_row().is_some())
                && *output == Type::Prim(Prim::S);
        }
        if (operation.callback_free_tensor()
            || matches!(operation, CoreOp::ArrayDot | CoreOp::ArrayMatMul))
            && !super::validate::checked_tensor_signature(operation, inputs, output)
        {
            return false;
        }
        if (operation.callback_free_indexed_sequence()
            || operation.callback_free_sequence_product()
            || operation.callback_free_context_value())
            && !Self::passive_collection_signature(operation, inputs, output)
        {
            return false;
        }
        Self::leaf_type_domain(output, template)
            && inputs
                .iter()
                .all(|input| Self::leaf_type_domain(input, template))
    }

    /// Check the concrete carriers of an instantiated collection kernel.
    /// Numeric reductions also require the exact resolved scalar domain.
    pub(crate) fn passive_collection_signature(
        operation: CoreOp,
        inputs: &[&Type],
        output: &Type,
    ) -> bool {
        if operation == CoreOp::Count {
            Self::leaf_signature_domain(operation, inputs, output, false)
        } else if operation == CoreOp::Div {
            lifted_primitive::exact_division_mode(inputs, output, |_| false).is_some()
        } else if operation == CoreOp::Extend {
            // The checked layout relates each column to its result field.
            // Extension compares lengths and names and transports cell values.
            tabular_transport::table_extension_signature(inputs, output, false)
                && std::iter::once(output)
                    .chain(inputs.iter().copied())
                    .all(|ty| {
                        ty.find_map(Type::variable_id).is_none()
                            || super::executable::generic_value_template(ty)
                    })
        } else if matches!(
            operation,
            CoreOp::Sum | CoreOp::Product | CoreOp::Min | CoreOp::Max | CoreOp::StdDev
        ) {
            matches!(inputs, [input] if numeric_values::reduction_signature(operation, input, output,
                |ty| matches!(ty, Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R))))
        } else if crate::builtins::for_operation(operation)
            .is_some_and(|spec| spec.callback_free_math())
        {
            Self::leaf_signature_domain(operation, inputs, output, false)
        } else if operation == CoreOp::Lookup {
            output.find_map(Type::variable_id).is_none()
                && matches!(inputs, [coords, input] if dense_lookup_signature(coords, input, output))
        } else if matches!(
            operation,
            CoreOp::ArrayShape | CoreOp::ArrayRavel | CoreOp::Flatten
        ) {
            matches!(inputs, [input] if input.array_element().is_some_and(|element| {
                element.find_map(Type::variable_id).is_none()
                    && dense_read_signature(operation, element, output)
            }))
        } else if matches!(operation, CoreOp::Transpose | CoreOp::ArraySection) {
            matches!(output.array_element(), Some(Type::Prim(_)))
                && geometry_signature(operation, inputs, output)
        } else if operation == CoreOp::ArrayForm {
            matches!(inputs, [dims, items] if form_signature(dims, items, output, true, false))
        } else if matches!(
            operation,
            CoreOp::ArrayStack | CoreOp::ArrayAxes | CoreOp::ArraySumAxis | CoreOp::ArraySumAxes
        ) {
            std::iter::once(output)
                .chain(inputs.iter().copied())
                .all(|ty| ty.find_map(Type::variable_id).is_none())
                && super::validate::checked_tensor_signature(operation, inputs, output)
        } else if operation.callback_free_indexed_sequence() {
            indexed_sequence_signature(operation, inputs, output)
        } else if operation.callback_free_sequence_product() {
            super::validate::checked_sequence_product_signature(operation, inputs, output)
        } else {
            context_value_signature(operation, inputs, output)
        }
    }

    /// Shared representation boundary for a synchronous callback-free leaf.
    /// Ordinary type variables may describe a verified template at compile
    /// time; actual native invocation must use closed instantiated types.
    pub(crate) fn leaf_type_domain(ty: &Type, template: bool) -> bool {
        ty.find_map(|part| {
            ((!template && matches!(part, Type::Var(_)))
                || matches!(
                    part,
                    Type::ApplyCtor(..) | Type::Constructor(_) | Type::Nominal(_)
                )
                || matches!(part, Type::Record(row) if row.tail.is_some())
                || matches!(part, Type::Applied(..))
                    && part.array_element().is_none()
                    && part.stream_element().is_none()
                    && part.query_row().is_none())
            .then_some(())
        })
        .is_none()
    }

    /// Eager constructors whose checked operands have already returned.
    /// Deliberately excludes the HIR form-range and rows/table rewrites.
    pub(crate) fn admit_initializer(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        Self::admit_initializer_constructor(ir, origin)
            .or_else(|| Self::admit_leaf(ir, origin))
            .or_else(|| Self::admit_tabular_transport(ir, origin))
            .or_else(|| Self::admit_value_transport(ir, origin))
            .or_else(|| Self::admit_host_constructor(ir, origin))
            .or_else(|| Self::admit_deferred_constructor(ir, origin))
    }

    fn admit_initializer_constructor(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        let spec = crate::builtins::for_operation(operation)?;
        let node = call.source;
        if call.lift().is_some()
            || call.result() != &node.ty
            || !matches!(&node.evidence, Some(Operation::Builtin(name))
                if crate::builtins::lookup(name).and_then(|entry| entry.op) == Some(operation))
        {
            return None;
        }
        let ty = |id| &ir.program().node(id).ty;
        let primitive = |ty: &Type| matches!(ty, Type::Prim(_));
        let valid = match (operation, call.operands()) {
            (CoreOp::ArrayForm, [dims, items]) => {
                closed_form(ir, &call, *dims, *items, false, false)
            }
            (CoreOp::TableFrom, [cols]) => match (ty(*cols), &node.ty) {
                (Type::Record(input), Type::Table(output)) => match output.as_ref() {
                    Type::Record(output)
                        if input.tail.is_none()
                            && output.tail.is_none()
                            && input.fields.len() == output.fields.len() =>
                    {
                        input.fields.iter().all(|(label, column)| {
                            matches!(column, Type::Seq(item) if primitive(item)
                                && output.fields.iter().any(|(key, cell)|
                                    key == label && cell == item.as_ref()))
                        })
                    }
                    _ => false,
                },
                _ => false,
            },
            _ => false,
        };
        let contract = spec.execution_contract(&[], &node.ty, None);
        (valid
            && spec.arity == call.operands().len()
            && contract.effect == crate::builtins::Effect::Pure
            && contract.callbacks == crate::core::semantics::CallbackBehavior::NoCallbacks)
            .then_some(Self {
                origin,
                operation,
                family: KernelFamily::StartupData,
            })
    }

    /// Ordinary ArrayForm after both checked operands finish. The executable
    /// verifier proves the owner and operand order. The packed range handoff
    /// also verifies that the range result has just this one consumer.
    pub(crate) fn admit_dense_form(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        complete: bool,
    ) -> Option<Self> {
        Self::dense_form(ir, origin, complete, false)
    }

    fn dense_form(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        complete: bool,
        template: bool,
    ) -> Option<Self> {
        use crate::builtins::{Availability, Effect};
        use crate::core::semantics::CallbackBehavior;

        let call = ir.kernel_call(origin)?;
        let &[dims, items] = call.operands() else {
            return None;
        };
        let spec = crate::builtins::for_operation(CoreOp::ArrayForm)?;
        let p = ir.program();
        let inputs = [&p.node(dims).ty, &p.node(items).ty];
        let contract = spec.execution_contract(&inputs, call.result(), None);
        (call.operation() == CoreOp::ArrayForm
            && spec.arity == inputs.len()
            && spec.availability == Availability::Runtime
            && call.lift().is_none()
            && call.schema().is_none()
            && call.source.callee_type.is_none()
            && call.result() == &call.source.ty
            && closed_form(ir, &call, dims, items, complete, template)
            && matches!(&call.source.evidence, Some(Operation::Builtin(name))
                if crate::builtins::lookup(name).and_then(|entry| entry.op)
                    == Some(CoreOp::ArrayForm))
            && contract.effect == Effect::Pure
            && contract.callbacks == CallbackBehavior::NoCallbacks)
            .then_some(Self {
                origin,
                operation: CoreOp::ArrayForm,
                family: KernelFamily::Dense,
            })
    }

    /// Exact unary operations on a checked dense value. The verifier checks
    /// the authored operand register before the existing native call.
    pub(crate) fn admit_dense_read(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        complete: bool,
    ) -> Option<Self> {
        Self::dense_read(ir, origin, complete, false)
    }

    fn dense_read(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        complete: bool,
        template: bool,
    ) -> Option<Self> {
        use crate::builtins::{Availability, Effect};

        let call = ir.kernel_call(origin)?;
        let [operand] = call.operands() else {
            return None;
        };
        let operation = call.operation();
        let input = &ir.program().node(*operand).ty;
        let element = input.array_element()?;
        // Reading extents does not depend on an inherited element instance.
        if !(matches!(element, Type::Prim(_))
            || complete
                && super::executable::value_transport_type(element)
                && (template
                    || operation == CoreOp::ArrayShape
                    || element.find_map(Type::variable_id).is_none()))
        {
            return None;
        }
        let spec = crate::builtins::for_operation(operation)?;
        // These exact dense branches never call Flux code. In particular
        // Flatten and Sum dispatch by admitted type, not a runtime tag.
        (spec.effect == Effect::Pure
            && spec.availability == Availability::Runtime
            && spec.arity == 1
            && call.lift().is_none()
            && call.schema().is_none()
            && call.source.callee_type.is_none()
            && call.result() == &call.source.ty
            && (operation != CoreOp::ArrayRavel || complete)
            && dense_read_signature(operation, element, call.result())
            && matches!(&call.source.evidence, Some(Operation::Builtin(name))
                if name == spec.canonical))
        .then_some(Self {
            origin,
            operation,
            family: KernelFamily::OrdinaryDenseUnary,
        })
    }

    /// Closed action-only observations on already evaluated operands.
    /// These two exact overloads cannot invoke a callback, regardless of
    /// what the general Lookup or structural equality rules admit.
    pub(crate) fn admit_exact_root_read(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        use crate::builtins::{Availability, Effect};

        let call = ir.kernel_call(origin)?;
        let &[left, right] = call.operands() else {
            return None;
        };
        let operation = call.operation();
        let spec = crate::builtins::for_operation(operation)?;
        let ty = |id| &ir.program().node(id).ty;
        let naturals =
            |input: &Type| matches!(input, Type::Seq(item) if **item == Type::Prim(Prim::N));
        let signature = match (operation, call.result()) {
            (CoreOp::Lookup, Type::Optional(item)) => {
                matches!(item.as_ref(), Type::Prim(Prim::R | Prim::B))
                    && ty(right).array_element() == Some(item.as_ref())
            }
            (CoreOp::EqualWhole, Type::Prim(Prim::B)) => naturals(ty(right)),
            _ => false,
        };
        (signature
            && naturals(ty(left))
            && spec.effect == Effect::Pure
            && spec.availability == Availability::Runtime
            && spec.arity == 2
            && call.lift().is_none()
            && call.schema().is_none()
            && call.source.callee_type.is_none()
            && call.result() == &call.source.ty
            && matches!(&call.source.evidence, Some(Operation::Builtin(name))
                if name == spec.canonical))
        .then_some(Self {
            origin,
            operation,
            family: KernelFamily::ExactRootRead,
        })
    }

    /// Ordinary post-operand negation, without a producer or replay claim.
    /// Each authored operator still enters, invokes its checked kernel and
    /// finishes separately. This proof intentionally covers only real arrays.
    pub(crate) fn admit_dense_negate(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        use crate::builtins::{Availability, Effect};
        use crate::core::semantics::CallbackBehavior;

        let call = ir.kernel_call(origin)?;
        let &[operand] = call.operands() else {
            return None;
        };
        let spec = crate::builtins::for_operation(CoreOp::Negate)?;
        let input = &ir.program().node(operand).ty;
        let contract = spec.execution_contract(&[input], call.result(), call.lift());
        (call.operation() == CoreOp::Negate
            && spec.arity == 1
            && spec.availability == Availability::Runtime
            && call.lift() == Some(LiftMode::LeftArray)
            && call.schema().is_none()
            && call.source.callee_type.is_none()
            && input.array_element() == Some(&Type::Prim(Prim::R))
            && input == &call.source.ty
            && matches!(&call.source.evidence, Some(Operation::Numeric { operator, result })
                if result == input && crate::builtins::lookup(operator)
                    .and_then(|entry| entry.op) == Some(CoreOp::Negate))
            && contract.effect == Effect::Pure
            && contract.callbacks == CallbackBehavior::NoCallbacks)
            .then_some(Self {
                origin,
                operation: CoreOp::Negate,
                family: KernelFamily::OrdinaryDenseUnary,
            })
    }

    /// Ordinary real arithmetic on checked dense operands, including scalar
    /// broadcasts. The shared kernel owns layout checks and numeric work.
    pub(crate) fn admit_dense_binary(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        use crate::builtins::{Availability, Effect};
        use crate::core::semantics::CallbackBehavior;

        let call = ir.kernel_call(origin)?;
        let &[left, right] = call.operands() else {
            return None;
        };
        let operation = call.operation();
        let spec = crate::builtins::for_operation(operation)?;
        let real = Type::Prim(Prim::R);
        let inputs = [left, right].map(|id| &ir.program().node(id).ty);
        let lift = call.lift();
        let contract = spec.execution_contract(&inputs, call.result(), lift);
        (matches!(
            operation,
            CoreOp::Add | CoreOp::Sub | CoreOp::Mul | CoreOp::Div
        ) && spec.arity == inputs.len()
            && spec.availability == Availability::Runtime
            && matches!(
                lift,
                Some(LiftMode::LeftArray | LiftMode::RightArray | LiftMode::ArrayPair)
            )
            && super::lift_for_call(
                operation,
                call.operands(),
                &ir.program().arena,
                call.result(),
            ) == Ok(lift)
            && call.schema().is_none()
            && call.source.callee_type.is_none()
            && call.result().array_element() == Some(&real)
            && inputs
                .into_iter()
                .all(|ty| ty.array_element().unwrap_or(ty) == &real)
            && matches!(&call.source.evidence, Some(Operation::Numeric { operator, result })
                if result == call.result() && crate::builtins::lookup(operator)
                    .and_then(|entry| entry.op) == Some(operation))
            && contract.effect == Effect::Pure
            && contract.callbacks == CallbackBehavior::NoCallbacks)
            .then_some(Self {
                origin,
                operation,
                family: KernelFamily::Dense,
            })
    }

    /// Materialize the checked table into a sequence of its existing row
    /// type. Complete images can hold the row through lexical type evidence.
    pub(crate) fn admit_composed_rows(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        complete: bool,
    ) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let [operand] = call.operands() else {
            return None;
        };
        let spec = crate::builtins::for_operation(CoreOp::Rows)?;
        let input = &ir.program().node(*operand).ty;
        let (Type::Table(before), Type::Seq(after)) = (input, call.result()) else {
            return None;
        };
        let contract = spec.execution_contract(&[input], call.result(), None);
        (call.operation() == CoreOp::Rows
            && before == after
            && (native_whole_type(input) || complete && crate::types::admissible_owned_type(input))
            && call.result() == &call.source.ty
            && call.lift().is_none()
            && call.schema().is_none()
            && call.source.callee_type.is_none()
            && spec.arity == 1
            && contract.effect == crate::builtins::Effect::Pure
            && contract.callbacks == crate::core::semantics::CallbackBehavior::NoCallbacks
            && matches!(&call.source.evidence, Some(Operation::Builtin(name)) if name == spec.canonical))
            .then_some(Self { origin, operation: CoreOp::Rows, family: KernelFamily::Query })
    }

    pub(crate) fn admit(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        let family = match operation {
            // Axes constructs a view over existing backing; ravel traverses
            // it in logical order. Neither starts a pre-operand numeric plan.
            CoreOp::ArrayMatMul | CoreOp::ArrayDot | CoreOp::ArrayAxes | CoreOp::ArrayRavel => {
                KernelFamily::Dense
            }
            // These geometry views never evaluate another Flux expression
            // after their exact closed dense signature has been verified.
            CoreOp::Transpose | CoreOp::ArraySection => KernelFamily::Dense,
            CoreOp::LinEigvalsh
            | CoreOp::LinEigh
            | CoreOp::LinEigvalshRange
            | CoreOp::LinEighRange => KernelFamily::Spectrum,
            CoreOp::QueryFrom | CoreOp::QueryLimit | CoreOp::QueryMaterialize => {
                KernelFamily::Query
            }
            CoreOp::StreamRange
            | CoreOp::StreamRepeat
            | CoreOp::StreamTake
            | CoreOp::StreamCollect => KernelFamily::Stream,
            CoreOp::Present | CoreOp::Absent | CoreOp::Has | CoreOp::Unwrap => {
                KernelFamily::ClosedOptional
            }
            // A lone dense shape read does not amortize VM entry. Numerical
            // regions retain their independent pre-operand HIR schedule.
            _ => return None,
        };
        let spec = crate::builtins::for_operation(operation)?;
        if call.lift().is_some() || spec.arity != call.operands().len() {
            return None;
        }
        if matches!(operation, CoreOp::Transpose | CoreOp::ArraySection)
            && !dense_view_signature(ir, &call, spec, false)
        {
            return None;
        }
        if matches!(operation, CoreOp::ArrayDot | CoreOp::ArrayMatMul) {
            let [left, right] = call.operands() else {
                return None;
            };
            let inputs = [&ir.program().node(*left).ty, &ir.program().node(*right).ty];
            if call.schema().is_some()
                || call.source.callee_type.is_some()
                || !call.source_operation_matches(ir)
                || !super::validate::checked_tensor_signature(operation, &inputs, call.result())
            {
                return None;
            }
        }
        if family == KernelFamily::Spectrum {
            if !closed_dense_spectrum(ir, &call, spec) {
                return None;
            }
        } else if family == KernelFamily::ClosedOptional {
            let output = &call.source.ty;
            let signature_valid = match (operation, call.operands()) {
                (CoreOp::Absent, []) => optional_scalar(output).is_some(),
                (_, [input]) => {
                    closed_optional_signature(operation, &ir.program().node(*input).ty, output)
                }
                _ => false,
            };
            if call.result() != output || !signature_valid {
                return None;
            }
        } else if !native_register_type(call.result())
            || call
                .operands()
                .iter()
                .any(|id| !native_register_type(&ir.program().node(*id).ty))
        {
            // Do not widen the pre-existing native cohorts merely because
            // Optional now fits a register for a separately verified family.
            return None;
        }
        Some(Self {
            origin,
            operation,
            family,
        })
    }
}

fn dense_read_signature(operation: CoreOp, element: &Type, output: &Type) -> bool {
    match (operation, output) {
        (CoreOp::ArrayShape, Type::Seq(item)) => **item == Type::Prim(Prim::N),
        (CoreOp::Flatten | CoreOp::ArrayRavel, Type::Seq(item)) => item.as_ref() == element,
        // The ordered kernel checks rank, extent and numerical failures.
        (CoreOp::Sum, output) => {
            *element == Type::Prim(Prim::R) && output.array_element() == Some(element)
        }
        _ => false,
    }
}

fn dense_lookup_signature(coords: &Type, input: &Type, output: &Type) -> bool {
    matches!(coords, Type::Seq(index) if **index == Type::Prim(Prim::N))
        && matches!(output, Type::Optional(item) if input.array_element() == Some(item.as_ref()))
}

fn indexed_sequence_signature(operation: CoreOp, inputs: &[&Type], output: &Type) -> bool {
    use super::executable::equivalent_type;

    match (operation, inputs, output) {
        (CoreOp::ArrayWindows, [Type::Prim(Prim::N), input @ Type::Seq(_)], Type::Seq(window)) => {
            equivalent_type(input, window)
        }
        (CoreOp::ArraySelect, [Type::Seq(indices), input @ Type::Seq(_)], Type::Optional(out)) => {
            **indices == Type::Prim(Prim::N) && equivalent_type(input, out)
        }
        (CoreOp::ArrayPermute, [Type::Seq(indices), input @ Type::Seq(_)], Type::Seq(_)) => {
            **indices == Type::Prim(Prim::N) && equivalent_type(input, output)
        }
        _ => false,
    }
}

pub(super) fn table_inspector_signature(
    operation: CoreOp,
    inputs: &[&Type],
    output: &Type,
) -> bool {
    if !matches!(inputs, [Type::Table(_)]) {
        return false;
    }
    match (operation, output) {
        (CoreOp::TableSchemaInfo, Type::Seq(item)) => {
            matches!(item.as_ref(), Type::Tuple(fields)
                if fields == &[Type::Prim(Prim::S), Type::Prim(Prim::S)])
        }
        (CoreOp::TableDescribeInfo, _) => {
            super::executable::equivalent_type(output, &Type::table_description())
        }
        _ => false,
    }
}

fn optional_sequence_signature(operation: CoreOp, inputs: &[&Type], output: &Type) -> bool {
    use super::executable::equivalent_type;

    let Type::Seq(item) = output else {
        return false;
    };
    let source = match (operation, inputs) {
        (CoreOp::Fill, [replacement, source]) if equivalent_type(replacement, item) => source,
        (CoreOp::PresentOnly, [source]) => source,
        _ => return false,
    };
    matches!(source, Type::Seq(entry) if matches!(entry.as_ref(),
        Type::Optional(payload) if equivalent_type(payload, item)))
}

pub(super) fn context_value_signature(operation: CoreOp, inputs: &[&Type], output: &Type) -> bool {
    use super::executable::equivalent_type as same;
    use crate::core::operation::TraversalShape;
    use CoreOp::*;

    match (operation, inputs, output) {
        (SequencePure, [item], Type::Seq(out)) => same(item, out),
        (SeqJoin, [Type::Seq(inner)], Type::Seq(_)) => same(inner, output),
        (OptCollect | ResCollect | SeqCollect, [source], _) => {
            operation.context_signature().is_some_and(|signature| {
                signature
                    .traversal_shape(source)
                    .is_some_and(|shape| !matches!(shape, TraversalShape::Abstract(_)))
            }) && super::validate::contextual_signature(operation, inputs, output, Span::default())
                .is_ok()
        }
        (OptJoin, [Type::Optional(inner)], Type::Optional(_)) => same(inner, output),
        (OptGuard, [Type::Prim(Prim::B)], Type::Optional(out)) => **out == Type::Prim(Prim::Unit),
        (OptZip, [Type::Optional(left), Type::Optional(right)], Type::Optional(out)) => {
            matches!(out.as_ref(), Type::Tuple(fields) if matches!(fields.as_slice(), [a,b]
                if same(left, a) && same(right, b)))
        }
        (OptResult, [error, Type::Optional(item)], Type::Result(out, err)) => {
            same(item, out) && same(error, err)
        }
        (ResJoin, [Type::Result(inner, outer_error)], Type::Result(_, error)) => {
            same(inner, output) && same(outer_error, error)
        }
        (ResPartition, [Type::Seq(items)], Type::Tuple(fields)) => {
            matches!((items.as_ref(), fields.as_slice()),
                (Type::Result(item, err), [Type::Seq(values), Type::Seq(errors)])
                    if same(item, values) && same(err, errors))
        }
        _ => false,
    }
}

/// Shape and input are evaluated separately before their volume check.
/// Complete images can lower a direct range through the ordinary kernel or
/// use the independently verified packed handoff.
fn closed_form(
    ir: ExecutionIr<'_>,
    call: &KernelCallDescriptor<'_>,
    dims: ExprId,
    items: ExprId,
    complete: bool,
    template: bool,
) -> bool {
    let p = ir.program();
    form_signature(
        &p.node(dims).ty,
        &p.node(items).ty,
        &call.source.ty,
        complete,
        template,
    ) && (complete
        || !matches!(
            p.node(items).kind,
            ExprKind::Call(Target::Builtin(CoreOp::Range), _)
        ))
}

fn form_signature(
    dims: &Type,
    items: &Type,
    output: &Type,
    complete: bool,
    template: bool,
) -> bool {
    let item = match items {
        Type::Seq(item) => Some(item.as_ref()),
        dense if complete => dense.array_element(),
        _ => None,
    };
    matches!(dims, Type::Seq(item) if **item == Type::Prim(Prim::N))
        && item.is_some_and(|item| {
            super::executable::value_transport_type(item)
                && (template || item.find_map(Type::variable_id).is_none())
                && output.array_element() == Some(item)
        })
}

/// The fixed linear-algebra witness also checks the typed result and nominal
/// linerr identity, rather than widening all NativeKernelSite result types.
fn closed_dense_spectrum(
    ir: ExecutionIr<'_>,
    call: &KernelCallDescriptor<'_>,
    spec: &crate::builtins::Builtin,
) -> bool {
    use crate::builtins::{Availability, Effect};
    use crate::core::semantics::CallbackBehavior;

    let source = call.source;
    let Some(signature) = spec.algebra_signature() else {
        return false;
    };
    if !call.operation().dense_spectrum()
        || spec.availability != Availability::Runtime
        || call.result() != &source.ty
        || source.table_schema.is_some()
        || !matches!(&source.evidence, Some(Operation::Builtin(name))
            if crate::builtins::lookup(name).and_then(|entry| entry.op) == Some(call.operation()))
        || signature.inputs.len() != call.operands().len()
    {
        return false;
    }
    let unit = Type::Prim(Prim::Unit);
    let input_matches = signature
        .inputs
        .iter()
        .zip(call.operands())
        .all(|(param, id)| param.admits(&unit, &ir.program().node(*id).ty));
    let contract = spec.execution_contract(&[], &source.ty, None);
    input_matches
        && signature.admits_output(&unit, &source.ty)
        && contract.effect == Effect::Pure
        && contract.callbacks == CallbackBehavior::NoCallbacks
}

/// A dense section or axis reversal must preserve the checked element
/// type. List transpose is a different overload; neither callable values,
/// open/nominal payloads nor a fabricated numeric witness select this lane.
/// The shared kernel still checks concrete rank, extents and offsets after
/// all authored operands have been evaluated, in source order.
fn dense_view_signature(
    ir: ExecutionIr<'_>,
    call: &KernelCallDescriptor<'_>,
    spec: &crate::builtins::Builtin,
    template: bool,
) -> bool {
    use crate::builtins::{Availability, Effect};
    let source = call.source;
    if spec.availability != Availability::Runtime
        || spec.effect != Effect::Pure
        || source.table_schema.is_some()
        || !matches!(&source.evidence, Some(Operation::Builtin(name))
            if crate::builtins::lookup(name).and_then(|entry| entry.op) == Some(call.operation()))
    {
        return false;
    }
    let ty = |id| &ir.program().node(id).ty;
    let Some(element) = source.ty.array_element() else {
        return false;
    };
    if !(matches!(element, Type::Prim(_)) || template && matches!(element, Type::Var(_))) {
        return false;
    }
    match (call.operation(), call.operands()) {
        (CoreOp::Transpose, [input]) => {
            geometry_signature(call.operation(), &[ty(*input)], &source.ty)
        }
        (CoreOp::ArraySection, [starts, counts, input]) => geometry_signature(
            call.operation(),
            &[ty(*starts), ty(*counts), ty(*input)],
            &source.ty,
        ),
        _ => false,
    }
}

pub(super) fn geometry_signature(operation: CoreOp, inputs: &[&Type], output: &Type) -> bool {
    let same_dense = |input: &Type| {
        input
            .array_element()
            .zip(output.array_element())
            .is_some_and(|(before, after)| {
                matches!(before, Type::Var(_) | Type::Prim(_)) && before == after
            })
    };
    let dimensions = |ty: &Type| matches!(ty, Type::Seq(n) if **n == Type::Prim(Prim::N));
    match (operation, inputs) {
        (CoreOp::Transpose, [input]) => {
            tabular_transport::sequence_transpose_signature(input, output) || same_dense(input)
        }
        (CoreOp::ArraySection, [starts, counts, input]) => {
            dimensions(starts) && dimensions(counts) && same_dense(input)
        }
        (CoreOp::ArrayShape | CoreOp::ArrayRavel, [input]) => {
            input.array_element().is_some_and(|item| {
                matches!(item, Type::Var(_) | Type::Prim(_))
                    && dense_read_signature(operation, item, output)
            })
        }
        _ => false,
    }
}

/// Register compatibility is not enough: prove the exact carrier and
/// payload equation for this instruction and its actual authored result.
fn closed_optional_signature(op: CoreOp, input: &Type, output: &Type) -> bool {
    match op {
        CoreOp::Present => optional_scalar(output).is_some_and(|ty| ty == input),
        CoreOp::Has => optional_scalar(input).is_some() && *output == Type::Prim(Prim::B),
        CoreOp::Unwrap => optional_scalar(input).is_some_and(|ty| ty == output),
        _ => false,
    }
}

fn optional_scalar(ty: &Type) -> Option<&Type> {
    let Type::Optional(payload) = ty else {
        return None;
    };
    let Type::Prim(primitive) = **payload else {
        return None;
    };
    super::executable::ExecutableModule::supports_primitive(primitive).then_some(payload)
}

pub(super) fn native_closed_record_row(ty: &Type) -> bool {
    match ty {
        Type::Record(row) if row.tail.is_none() && row.fields.len() <= 32 => row
            .fields
            .iter()
            .all(|(label, ty)| label.len() <= 128 && matches!(ty, Type::Prim(_))),
        _ => false,
    }
}

/// Bound descriptor complexity, not logical collection sizes. In particular,
/// no arbitrary opaque nominal, open row, callable, or action fits a slot.
pub(super) fn native_whole_type(ty: &Type) -> bool {
    let item = |ty: &Type| matches!(ty, Type::Prim(_));
    if let Some(element) = ty.array_element().or_else(|| ty.stream_element()) {
        return item(element);
    }
    if let Some(element) = ty.query_row() {
        return native_closed_record_row(element);
    }
    match ty {
        Type::Seq(element) => item(element),
        Type::Optional(_) => optional_scalar(ty).is_some(),
        Type::Table(element) => native_closed_record_row(element),
        _ => false,
    }
}

fn native_register_type(ty: &Type) -> bool {
    !matches!(ty, Type::Optional(_)) && (matches!(ty, Type::Prim(_)) || native_whole_type(ty))
}

/// Native structural set operations have no generic or nominal equality
/// dictionary. Their checked element/key type must discharge Eq directly.
fn closed_structural_equality(ty: &Type) -> bool {
    if !crate::types::admissible_owned_type(ty) {
        return false;
    }
    let mut requirements = Vec::new();
    crate::types::Capabilities::default()
        .obligations(crate::types::Class::Eq, ty, &mut requirements)
        .is_ok()
        && requirements.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir::executable::ResidualRowEvidence,
        semantic::{prepare, Mode},
    };

    const INERT_DEFERRED: &str = r#"<< stream
<< query
never(x:n):n := // x 0n
window_fail(xs:[n]):n := // 1n 0n
scan_fail(acc:n, item:n):n := // acc 0n
reject(row:.{id:z}):b := = (// (.id row) 0z) 0z
sort_fail(row:.{id:z}):z := // (.id row) 0z
root := stream.range 1n 10n
mapped := stream.map &never root
empty := stream.take 0n mapped
windows := @[] 3n &window_fail root
blocks := @][ 3n &window_fail root
prefix := [: 0n windows
skipped := :] 1n prefix
scanned := \: &scan_fail 0n skipped
other := stream.repeat 9n
merged := stream.concat empty other
rows := #: .{id := [1z]}
plan := query.filter &reject (query.from rows)
ordered := <: &sort_fail plan
reversed := >: &sort_fail ordered
limited := query.limit 0n plan
stored := .{stream := merged, query := limited}
again := .stream stored
! =>
    0n
"#;

    #[test]
    fn deferred_constructors_preserve_exact_source_metadata_and_exclude_demand() {
        with_program(INERT_DEFERRED, |ir| {
            let mut constructors = Vec::new();
            for (index, node) in ir.program().arena.iter().enumerate() {
                if let ExprKind::Call(Target::Builtin(operation), _) = node.kind {
                    if let Some(site) =
                        NativeKernelSite::admit_deferred_constructor(ir, ExprId(index))
                    {
                        assert_eq!(site.origin, ExprId(index));
                        assert_eq!(site.operation, operation);
                        assert_eq!(site.family, KernelFamily::DeferredConstructor);
                        assert!(NativeKernelSite::admit_leaf(ir, ExprId(index)).is_none());
                        constructors.push(operation);
                    }
                }
            }
            for operation in [
                CoreOp::StreamRange,
                CoreOp::StreamMap,
                CoreOp::StreamTake,
                CoreOp::StreamDrop,
                CoreOp::StreamWindowMap,
                CoreOp::StreamBatchMap,
                CoreOp::StreamScan,
                CoreOp::StreamRepeat,
                CoreOp::StreamConcat,
                CoreOp::QueryFrom,
                CoreOp::QueryFilter,
                CoreOp::QuerySortAsc,
                CoreOp::QuerySortDesc,
                CoreOp::QueryLimit,
            ] {
                assert!(
                    constructors.contains(&operation),
                    "missing constructor {operation:?}"
                );
            }
        });
        with_program("<< stream\n<< query\ns := stream.collect (stream.range 1n 2n)\nrows := #: .{id := [1z]}\nq := query.run (query.from rows)\n", |ir| {
            let mut demands = 0;
            for (index, node) in ir.program().arena.iter().enumerate() {
                if matches!(node.kind, ExprKind::Call(Target::Builtin(CoreOp::StreamCollect | CoreOp::QueryMaterialize), _)) {
                    assert!(NativeKernelSite::admit_deferred_constructor(ir, ExprId(index)).is_none());
                    demands += 1;
                }
            }
            assert_eq!(demands, 2);
        });
    }

    #[test]
    fn deferred_constructor_surface_specialization_requires_the_exact_checked_target() {
        with_program(INERT_DEFERRED, |ir| {
            let expected = [
                (CoreOp::StreamWindowMap, "@[]"),
                (CoreOp::StreamBatchMap, "@]["),
                (CoreOp::StreamTake, "[:"),
                (CoreOp::StreamDrop, ":]"),
                (CoreOp::StreamScan, "\\:"),
                (CoreOp::QuerySortAsc, ">:"),
                (CoreOp::QuerySortDesc, "<:"),
            ];
            for (operation, spelling) in expected {
                let origin = (0..ir.program().arena.len())
                    .map(ExprId)
                    .find(|&origin| {
                        ir.kernel_call(origin).is_some_and(|call| {
                            call.operation() == operation
                                && call.source.evidence
                                    == Some(Operation::Builtin(spelling.to_owned()))
                        })
                    })
                    .unwrap_or_else(|| panic!("missing {operation:?} with {spelling:?}"));
                let original = NativeKernelSite::admit_deferred_constructor(ir, origin).unwrap();
                assert_eq!(original.operation, operation);
                assert_eq!(original.family, KernelFamily::DeferredConstructor);
                assert!(NativeKernelSite::admit_leaf(ir, origin).is_none());
                assert_ne!(
                    crate::builtins::lookup(spelling).unwrap().op,
                    Some(operation)
                );

                // Internal canonical names are exact operation evidence even
                // when that typed kernel has no public registry spelling.
                let mut canonical = ir.program().clone();
                canonical.arena[origin.0].evidence = Some(Operation::Builtin(
                    crate::builtins::for_operation(operation)
                        .unwrap()
                        .canonical
                        .to_owned(),
                ));
                assert_eq!(
                    NativeKernelSite::admit_deferred_constructor(
                        ExecutionIr::from_prepared(&canonical),
                        origin
                    ),
                    Some(original)
                );
            }

            let origin = (0..ir.program().arena.len())
                .map(ExprId)
                .find(|&origin| {
                    ir.kernel_call(origin)
                        .is_some_and(|call| call.operation() == CoreOp::StreamWindowMap)
                })
                .unwrap();
            let rejects = |source: &super::super::HirProgram| {
                assert!(NativeKernelSite::admit_deferred_constructor(
                    ExecutionIr::from_prepared(source),
                    origin
                )
                .is_none());
            };
            // Batch-map has the same arity and signature as window-map; its
            // different callback schedule cannot inherit the window proof.
            let mut forged = ir.program().clone();
            if let ExprKind::Call(Target::Builtin(operation), _) = &mut forged.arena[origin.0].kind
            {
                *operation = CoreOp::StreamBatchMap;
            }
            rejects(&forged);
            for evidence in [
                None,
                Some(Operation::Builtin("@][".into())),
                Some(Operation::Builtin("stream.range".into())),
                Some(Operation::Builtin("not-a-kernel".into())),
            ] {
                let mut forged = ir.program().clone();
                forged.arena[origin.0].evidence = evidence;
                rejects(&forged);
            }
            let mut forged = ir.program().clone();
            forged.arena[origin.0].lift_mode = Some(LiftMode::Scalar);
            rejects(&forged);
            let mut forged = ir.program().clone();
            if let ExprKind::Call(_, operands) = &mut forged.arena[origin.0].kind {
                operands.pop();
            }
            rejects(&forged);
            let mut forged = ir.program().clone();
            forged.arena[origin.0].ty = Type::Prim(Prim::N);
            rejects(&forged);
            // A strict sequence would select SequenceWindowMap itself, not
            // the deferred stream target. Carrier selection is checked anew.
            let mut forged = ir.program().clone();
            let source = match &forged.arena[origin.0].kind {
                ExprKind::Call(_, operands) => operands[2],
                _ => unreachable!(),
            };
            forged.arena[source.0].ty = Type::Seq(Box::new(Type::Prim(Prim::N)));
            rejects(&forged);
        });
    }

    #[test]
    fn typed_stream_constructors_check_payloads_and_reject_table_layout() {
        let source = r#"<< stream
from_values(xs:[~a]):stream[~a] := stream.from xs
paired(left:stream[~a], right:stream[~b]):stream[(~a,~b)] := stream.zip left right
"#;
        with_program(source, |ir| {
            for operation in [CoreOp::StreamFrom, CoreOp::StreamZip] {
                let origin = (0..ir.program().arena.len())
                    .map(ExprId)
                    .find(|id| {
                        ir.kernel_call(*id)
                            .is_some_and(|call| call.operation() == operation)
                    })
                    .unwrap();
                assert!(NativeKernelSite::admit_deferred_constructor(ir, origin).is_none());
                assert!(
                    NativeKernelSite::admit_typed_deferred(ir, origin, Default::default())
                        .is_some()
                );

                let rejects = |program| {
                    assert!(NativeKernelSite::admit_typed_deferred(
                        ExecutionIr::from_prepared(program),
                        origin,
                        Default::default(),
                    )
                    .is_none());
                };
                let mut forged = ir.program().clone();
                forged.arena[origin.0].ty = Type::stream(Type::Prim(Prim::S));
                rejects(&forged);
                let mut forged = ir.program().clone();
                forged.arena[origin.0].table_schema = Some(Rc::new(TableSchema::Named(vec![])));
                rejects(&forged);
            }
        });
    }

    #[test]
    fn abstract_query_constructor_requires_the_same_payload_and_no_attached_layout() {
        with_program(
            "<< query\nsource(rows:#~a):query[~a] := query.from rows\n",
            |ir| {
                let origin = ir.program().groups[0][0].body;
                assert!(NativeKernelSite::admit_deferred_constructor(ir, origin).is_none());
                assert!(
                    NativeKernelSite::admit_typed_deferred(ir, origin, Default::default())
                        .is_some()
                );

                let rejects = |program| {
                    assert!(NativeKernelSite::admit_typed_deferred(
                        ExecutionIr::from_prepared(program),
                        origin,
                        Default::default(),
                    )
                    .is_none());
                };
                let mut forged = ir.program().clone();
                forged.arena[origin.0].table_schema = Some(Rc::new(TableSchema::Named(vec![])));
                rejects(&forged);

                let mut forged = ir.program().clone();
                let operand = ir.kernel_call(origin).unwrap().operands()[0];
                forged.arena[operand.0].ty = Type::Table(Box::new(Type::Tuple(vec![])));
                rejects(&forged);
            },
        );
    }

    #[test]
    fn residual_query_constructor_requires_a_row_witness_from_a_formal() {
        with_program(
            "<< query\nsource(rows:#.{x:z, | ~r}):query[.{x:z, | ~r}] := query.from rows\n",
            |ir| {
                let owner = &ir.program().groups[0][0];
                let origin = owner.body;
                assert!(
                    NativeKernelSite::admit_typed_deferred(ir, origin, Default::default())
                        .is_none()
                );
                assert!(NativeKernelSite::admit_typed_deferred(
                    ir,
                    origin,
                    ResidualRowEvidence::from_definition(owner)
                )
                .is_some());

                let mut unwitnessed = owner.clone();
                let Type::Fun(input, _) = &mut unwitnessed.scheme.ty else {
                    panic!("expected a callable's declared signature");
                };
                **input = Type::Prim(Prim::Z);
                assert!(NativeKernelSite::admit_typed_deferred(
                    ir,
                    origin,
                    ResidualRowEvidence::from_definition(&unwitnessed)
                )
                .is_none());

                let mut wrong_exclusions = owner.clone();
                wrong_exclusions.scheme.row_lacks.clear();
                assert!(NativeKernelSite::admit_typed_deferred(
                    ir,
                    origin,
                    ResidualRowEvidence::from_definition(&wrong_exclusions)
                )
                .is_none());

                let mut wrong_layout = ir.program().clone();
                wrong_layout.arena[origin.0].table_schema = Some(Rc::new(TableSchema::Named(
                    vec![("x".into(), Type::Prim(Prim::Z))],
                )));
                assert!(NativeKernelSite::admit_typed_deferred(
                    ExecutionIr::from_prepared(&wrong_layout),
                    origin,
                    ResidualRowEvidence::from_definition(owner),
                )
                .is_none());

                let mut unwitnessed_type = ir.program().clone();
                let operand = ir.kernel_call(origin).unwrap().operands()[0];
                let Type::Table(row) = &unwitnessed_type.arena[operand.0].ty else {
                    panic!("expected a table operand");
                };
                let Type::Record(mut row) = row.as_ref().clone() else {
                    panic!("expected a record row");
                };
                row.fields[0].1 = Type::Var(u32::MAX);
                unwitnessed_type.arena[operand.0].ty =
                    Type::Table(Box::new(Type::Record(row.clone())));
                unwitnessed_type.arena[origin.0].ty = Type::query(Type::Record(row));
                assert!(NativeKernelSite::admit_typed_deferred(
                    ExecutionIr::from_prepared(&unwitnessed_type),
                    origin,
                    ResidualRowEvidence::from_definition(owner),
                )
                .is_none());
            },
        );
    }

    #[test]
    fn residual_optional_unwrap_requires_the_exact_payload_and_layout() {
        with_program(
            "read(value:?#(.{id:z, | ~r}, n)):#(.{id:z, | ~r}, n) := ?! value\n",
            |ir| {
                let program = ir.program();
                let def = &program.groups[0][0];
                let origin = def.body;
                let evidence = ResidualRowEvidence::from_definition(def);
                let admit = |ir, evidence| {
                    NativeKernelSite::admit_residual_value_transport(ir, origin, evidence)
                };
                let site = admit(ir, evidence).unwrap();
                assert_eq!(site.operation, CoreOp::Unwrap);
                assert_eq!(site.family, KernelFamily::ValueTransport);
                assert!(admit(ir, Default::default()).is_none());

                let mut forged = def.clone();
                forged.scheme.row_lacks.values_mut().next().unwrap().clear();
                assert!(admit(ir, ResidualRowEvidence::from_definition(&forged)).is_none());

                let mut forged = program.clone();
                assert!(forged.arena[origin.0].table_schema.take().is_some());
                assert!(admit(ExecutionIr::from_prepared(&forged), evidence).is_none());

                let mut forged = program.clone();
                let call = ir.kernel_call(origin).unwrap();
                let &[operand] = call.operands() else {
                    unreachable!()
                };
                let Type::Optional(payload) = &mut forged.arena[operand.0].ty else {
                    unreachable!()
                };
                let Type::Table(row) = payload.as_mut() else {
                    unreachable!()
                };
                let Type::Tuple(items) = row.as_mut() else {
                    unreachable!()
                };
                items[1] = Type::Prim(Prim::S);
                assert!(admit(ExecutionIr::from_prepared(&forged), evidence).is_none());

                let mut forged = program.clone();
                forged.arena[origin.0].evidence = Some(Operation::Builtin("?+".into()));
                assert!(admit(ExecutionIr::from_prepared(&forged), evidence).is_none());
            },
        );
    }

    #[test]
    fn mixed_carrier_transport_checks_the_abstract_table_formal() {
        with_program(
            r#"pack(left:#.{id:z, | ~r}, right:#~a):?(#.{id:z, | ~r}, #~a) :=
    ?1 (left, right)
"#,
            |ir| {
                let def = &ir.program().groups[0][0];
                let admit = |def: &crate::hir::Definition| {
                    NativeKernelSite::admit_residual_value_transport(
                        ir,
                        def.body,
                        ResidualRowEvidence::from_definition(def),
                    )
                };
                assert_eq!(admit(def).unwrap().operation, CoreOp::Present);

                let mut forged = def.clone();
                forged.formals.pop().unwrap();
                assert!(admit(&forged).is_none());
            },
        );
    }

    #[test]
    fn residual_table_count_requires_witnessed_rows_and_a_natural_result() {
        for ty in ["#.{x:z, | ~r}", "#(.{x:z, | ~r}, (z, z))"] {
            with_program(&format!("size(rows:{ty}):n := # rows\n"), |ir| {
                let owner = &ir.program().groups[0][0];
                let origin = owner.body;
                let variables = &owner.scheme.vars;
                assert!(NativeKernelSite::admit_collection_template(
                    ir,
                    origin,
                    variables,
                    Default::default()
                )
                .is_none());
                assert!(NativeKernelSite::admit_collection_template(
                    ir,
                    origin,
                    variables,
                    ResidualRowEvidence::from_definition(owner),
                )
                .is_some());

                let mut forged = ir.program().clone();
                forged.arena[origin.0].ty = Type::Prim(Prim::Z);
                assert!(NativeKernelSite::admit_collection_template(
                    ExecutionIr::from_prepared(&forged),
                    origin,
                    variables,
                    ResidualRowEvidence::from_definition(owner),
                )
                .is_none());
            });
        }
    }

    #[test]
    fn nominal_deferred_queries_require_the_exact_attached_layout() {
        with_program(
            include_str!("../../../examples/tables/deferred-observations.flx"),
            |ir| {
                for operation in [CoreOp::QueryFrom, CoreOp::QueryFilter] {
                    let origin = (0..ir.program().arena.len())
                        .map(ExprId)
                        .find(|id| {
                            ir.kernel_call(*id)
                                .is_some_and(|call| call.operation() == operation)
                        })
                        .unwrap();
                    assert!(NativeKernelSite::admit_deferred_constructor(ir, origin).is_none());
                    assert!(
                        NativeKernelSite::admit_typed_deferred(ir, origin, Default::default())
                            .is_some()
                    );
                    for layout in [None, Some(Rc::new(TableSchema::Named(vec![])))] {
                        let mut forged = ir.program().clone();
                        forged.arena[origin.0].table_schema = layout;
                        assert!(NativeKernelSite::admit_typed_deferred(
                            ExecutionIr::from_prepared(&forged),
                            origin,
                            Default::default(),
                        )
                        .is_none());
                    }
                }
            },
        );
    }

    #[test]
    fn nominal_table_set_operations_require_the_exact_attached_layout() {
        with_program(
            include_str!("../../../examples/tables/duplicates.flx"),
            |ir| {
                for operation in [CoreOp::TableDistinct, CoreOp::TableUnion] {
                    let origin = (0..ir.program().arena.len())
                        .map(ExprId)
                        .find(|id| {
                            ir.kernel_call(*id)
                                .is_some_and(|call| call.operation() == operation)
                        })
                        .unwrap();
                    assert!(NativeKernelSite::admit_leaf(ir, origin).is_none());
                    assert!(NativeKernelSite::admit_nominal_set(ir, origin).is_some());
                    for layout in [None, Some(Rc::new(TableSchema::Named(vec![])))] {
                        let mut forged = ir.program().clone();
                        forged.arena[origin.0].table_schema = layout;
                        assert!(NativeKernelSite::admit_nominal_set(
                            ExecutionIr::from_prepared(&forged),
                            origin
                        )
                        .is_none());
                    }
                }
            },
        );
    }

    #[cfg(not(feature = "vm-only-qualification"))]
    #[test]
    fn closed_deferred_startup_transports_plans_without_invoking_retained_callbacks() {
        let syntax = crate::parser::parse(INERT_DEFERRED).unwrap();
        let ready = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: crate::ExecutionBackend, max_work| {
                let mut output = Vec::new();
                let result = backend.during(|| {
                    ready.run_with_host_execution_metrics(
                        &mut crate::FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        crate::RuntimeOptions {
                            optimize,
                            resources: crate::ResourcePolicy {
                                max_work,
                                ..crate::ResourcePolicy::default()
                            },
                        },
                        true,
                    )
                });
                (result, output)
            };
            let (hir, output) = run(
                crate::ExecutionBackend::Hir,
                crate::ResourcePolicy::default().max_work,
            );
            assert!(output.is_empty());
            let (hir, _, hir_work) = hir.unwrap();
            let (vm, output) = run(
                crate::ExecutionBackend::Vm,
                crate::ResourcePolicy::default().max_work,
            );
            assert!(output.is_empty());
            let (vm, execution, vm_work) = vm.unwrap();
            assert_eq!(vm.status, hir.status);
            assert_eq!(vm.status, 0);
            assert_eq!(vm_work.unwrap().work_units, hir_work.unwrap().work_units);
            assert!(execution.vm_deferred_plan_constructions >= 8);
            assert_eq!(execution.hir_dispatches, 0);
            assert_eq!(execution.hir_fallback_dispatches, 0);
            assert_eq!(execution.hir_root_action_entries, 0);
            assert_eq!(execution.vm_stream_callback_entries, 0);
            assert_eq!(execution.vm_query_callback_entries, 0);
            let total = hir_work.unwrap().work_units;
            for cutoff in 1..=total + 1 {
                let (hir, hir_output) = run(crate::ExecutionBackend::Hir, cutoff);
                let (vm, vm_output) = run(crate::ExecutionBackend::Vm, cutoff);
                assert_eq!(vm_output, hir_output, "cutoff={cutoff}");
                assert_eq!(
                    vm.map(|(out, _, _)| out.status),
                    hir.map(|(out, _, _)| out.status),
                    "cutoff={cutoff}"
                );
            }
        }
    }

    #[cfg(feature = "vm-only-qualification")]
    #[test]
    fn vm_only_deferred_plan_construction_never_invokes_retained_callbacks() {
        for optimize in [false, true] {
            let output = crate::ExecutionBackend::Vm
                .during(|| {
                    crate::run_source_with_options(
                        INERT_DEFERRED,
                        crate::RuntimeOptions {
                            optimize,
                            ..crate::RuntimeOptions::default()
                        },
                    )
                })
                .unwrap();
            assert_eq!(output.status, 0);
            assert!(output.stdout.is_empty());
        }
    }

    fn with_program(source: &str, run: impl FnOnce(ExecutionIr<'_>)) {
        let parsed = crate::parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        run(prepared.execution_ir());
    }

    #[test]
    fn native_descriptors_preserve_checked_kernel_metadata() {
        with_program(
            r#"
<< arr
<< query
<< stream
a := form [2n 2n] [1r 2r 3r 4r]
c := arr.mul a a
fused := <= (-: a) a
t := #[.{x := 1z}]
q := query.limit 1n (query.from t)
r := query.run q
s := stream.collect (stream.take 1n (stream.repeat 1z))
"#,
            |ir| {
                use CoreOp::*;
                let mut seen = Vec::new();
                for (index, source) in ir.program().arena.iter().enumerate() {
                    let ExprKind::Call(Target::Builtin(operation), operands) = &source.kind else {
                        continue;
                    };
                    if !matches!(
                        operation,
                        ArrayMatMul
                            | Le
                            | QueryLimit
                            | QueryMaterialize
                            | StreamTake
                            | StreamCollect
                    ) {
                        continue;
                    }
                    let call = ir.kernel_call(ExprId(index)).unwrap();
                    assert_eq!(call.operation(), *operation);
                    assert!(std::ptr::eq(call.operands(), operands.as_slice()));
                    assert_eq!(call.span(), source.span);
                    assert_eq!(call.lift(), source.lift_mode);
                    assert_eq!(call.schema(), source.table_schema.as_ref());
                    match &source.evidence {
                        Some(Operation::Numeric { result, .. }) => {
                            assert!(std::ptr::eq(call.result(), result))
                        }
                        _ => assert!(std::ptr::eq(call.result(), &source.ty)),
                    }
                    seen.push(*operation);
                }
                for expected in [
                    ArrayMatMul,
                    Le,
                    QueryLimit,
                    QueryMaterialize,
                    StreamTake,
                    StreamCollect,
                ] {
                    assert!(
                        seen.contains(&expected),
                        "missing fixture operation {expected:?}"
                    );
                }
                assert!(ir.kernel_call(ExprId(usize::MAX)).is_none());
            },
        );
    }

    #[test]
    fn forged_kernel_metadata_is_rejected_before_a_descriptor_exists() {
        with_program("a := form [2n] [1r 2r]\nnext := + a 1r\n", |ir| {
            let (index, source) = ir
                .program()
                .arena
                .iter()
                .enumerate()
                .find(|(_, n)| matches!(n.kind, ExprKind::Call(Target::Builtin(CoreOp::Add), _)))
                .expect("checked pointwise addition");
            assert_eq!(
                ir.kernel_call(ExprId(index)).unwrap().lift(),
                Some(LiftMode::LeftArray)
            );
            let mut forged = ir.program().clone();

            forged.arena[index].lift_mode = Some(LiftMode::Scalar);
            assert!(ExecutionIr::admit(&forged).is_err(), "forged lift");
            forged.arena[index] = source.clone();

            forged.arena[index].table_schema = Some(Rc::new(TableSchema::Named(vec![])));
            assert!(ExecutionIr::admit(&forged).is_err(), "forged schema");
            forged.arena[index] = source.clone();

            let ExprKind::Call(_, operands) = &mut forged.arena[index].kind else {
                unreachable!()
            };
            operands.pop();
            assert!(ExecutionIr::admit(&forged).is_err(), "forged arity");
        });
    }

    #[test]
    fn native_descriptors_do_not_enroll_application_or_short_circuit_control() {
        with_program(
            r#"
id(x:z):z := x
f := &id
a := @ f 1z
b := ?? 0z (?1 1z)
c := id 1z
"#,
            |ir| {
                let mut excluded = 0;
                for (i, source) in ir.program().arena.iter().enumerate() {
                    if matches!(
                        source.kind,
                        ExprKind::Call(
                            Target::Builtin(CoreOp::Apply | CoreOp::Default) | Target::Symbol(_),
                            _
                        )
                    ) {
                        assert!(ir.kernel_call(ExprId(i)).is_none());
                        excluded += 1;
                    }
                }
                assert_eq!(excluded, 3);
            },
        );
    }
    #[test]
    fn closed_optional_native_eligibility_excludes_actions_and_opaque_carriers() {
        with_program(
            r#"
inject(x:z):?z := @1 x
check(x:?z):b := ?+ x
get(x:?z):z := ?! x
suspend(x:z):!z := @1 x
nest(x:?z):?(?z) := ?1 x
present_text(x:?s):b := ?+ x
"#,
            |ir| {
                let mut admitted = Vec::new();
                let mut declined = Vec::new();
                for def in ir.program().groups.iter().flatten() {
                    let at = def.body;
                    let call = ir.kernel_call(at).unwrap();
                    match NativeKernelSite::admit(ir, at) {
                        Some(site) => {
                            assert_eq!(site.family, KernelFamily::ClosedOptional);
                            admitted.push(call.operation());
                        }
                        None => declined.push(call.operation()),
                    }
                }
                for op in [CoreOp::Present, CoreOp::Has, CoreOp::Unwrap] {
                    assert_eq!(admitted.iter().filter(|&&actual| actual == op).count(), 1);
                }
                for op in [CoreOp::Present, CoreOp::Has, CoreOp::ActionPure] {
                    assert_eq!(declined.iter().filter(|&&actual| actual == op).count(), 1);
                }
            },
        );
    }
    #[test]
    fn spectrum_native_owns_only_closed_callback_free_dense_calls() {
        with_program(
            r#"<< lin
full(a:array[r]):array[r]^linerr := lin.eigvalsh a
pairs(a:array[r]):.{vectors:array[r],values:array[r]}^linerr := lin.eigh a
selected(a:array[r]):array[r]^linerr := lin.eigvalsh_range 1n 1n a
selected_pairs(a:array[r]):.{values:array[r],vectors:array[r]}^linerr := lin.eigh_range 1n 1n a
identity(x:array[r]):array[r] := x
approximate(k:n) := lin.eigsh_apply 2n k identity .{basis:=2n,max_restarts:=0n,tolerance:=1e-9r}
"#,
            |ir| {
                let program = ir.program();
                let mut native = Vec::new();
                let mut opaque = 0;
                for i in 0..program.arena.len() {
                    let at = ExprId(i);
                    let Some(call) = ir.kernel_call(at) else {
                        continue;
                    };
                    if call.operation().dense_spectrum() {
                        assert_eq!(
                            NativeKernelSite::admit(ir, at).unwrap().family,
                            KernelFamily::Spectrum
                        );
                        native.push(i);
                    } else if call.operation() == CoreOp::LinEigshApply {
                        assert!(NativeKernelSite::admit(ir, at).is_none());
                        opaque += 1;
                    }
                }
                assert_eq!(native.len(), 4);
                assert_eq!(opaque, 1);
                let mut forged = program.clone();
                let at = native[0];
                let Type::Result(_, error) = &forged.arena[at].ty else {
                    unreachable!()
                };
                forged.arena[at].ty = Type::Result(Box::new(Type::Prim(Prim::B)), error.clone());
                assert!(
                    ExecutionIr::admit(&forged).is_err(),
                    "forged spectrum payload"
                );
            },
        );
    }

    #[test]
    fn closed_optional_signature_rejects_wrong_carrier_and_payload_types() {
        let z = Type::Prim(Prim::Z);
        let b = Type::Prim(Prim::B);
        let optional = Type::Optional(Box::new(z.clone()));
        let action = Type::Action(Box::new(z.clone()));
        assert!(native_whole_type(&optional));
        assert!(!native_register_type(&optional));
        for (op, input, output) in [
            (CoreOp::Present, &b, &optional),
            (CoreOp::Present, &z, &action),
            (CoreOp::Has, &optional, &z),
            (CoreOp::Has, &action, &b),
            (CoreOp::Unwrap, &optional, &b),
            (CoreOp::Unwrap, &action, &z),
            (CoreOp::ActionPure, &z, &action),
        ] {
            assert!(!closed_optional_signature(op, input, output), "{op:?}");
        }
    }

    #[test]
    fn ordinary_native_leaf_certificate_distinguishes_purity_from_callbacks() {
        with_program(
            r#"plus(a:z):z -> z := \b -> + a b
increment(x:z):z := + x 1z
mapped(xs:[z]):[z] := @: increment xs
folded(xs:[z]):z := /: plus 0z xs
applied(f:z -> z, x:z):z := @ f x
absent:?z := ?0
present:?(?z) := ?1 absent
!^ =>
    ! print (mapped [1z],folded [1z])
"#,
            |ir| {
                let mut accepted = Vec::new();
                let mut declined = Vec::new();
                for (index, node) in ir.program().arena.iter().enumerate() {
                    if let ExprKind::Call(Target::Builtin(op), _) = node.kind {
                        if let Some(site) = NativeKernelSite::admit_leaf(ir, ExprId(index)) {
                            assert_eq!(site.origin, ExprId(index));
                            assert_eq!(site.operation, op);
                            assert_eq!(site.family, KernelFamily::Leaf);
                            accepted.push(op);
                        } else {
                            declined.push(op);
                        }
                    }
                }
                for op in [CoreOp::Absent, CoreOp::Present, CoreOp::Add] {
                    assert!(accepted.contains(&op), "missing safe leaf {op:?}");
                }
                for op in [
                    CoreOp::Map,
                    CoreOp::Fold,
                    CoreOp::Apply,
                    CoreOp::Execute,
                    CoreOp::IoPrint,
                ] {
                    assert!(declined.contains(&op), "missing non-leaf {op:?}");
                }
            },
        );
    }
}
