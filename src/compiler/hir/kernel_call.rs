//! A native call's source-bound metadata, borrowed from admitted HIR.
//! This is not permission to execute earlier, skip operands, or force a value.
use super::{CoreOp, ExecutionIr, ExprId, ExprKind, ExprNode, LiftMode, Span, TableSchema, Target};
use crate::{
    core::operation::Operation,
    types::{Prim, Type},
};
use std::rc::Rc;

mod seeded;
pub(crate) use seeded::{SeededMode, SeededSite};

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
    /// Eager constructors whose checked operands have already returned.
    /// Deliberately excludes the HIR form-range and rows/table rewrites.
    pub(crate) fn admit_initializer(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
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
            (CoreOp::ArrayForm, [dims, items]) => closed_sequence_form(ir, &call, *dims, *items),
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

    /// One ordinary ArrayForm inside a verified action owner. The caller
    /// independently verifies that both operands finish in authored order
    /// before invoking the same checked kernel as HIR. This site is not an
    /// eager initializer and cannot select the HIR form-range shortcut.
    pub(crate) fn admit_action_form(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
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
            && closed_sequence_form(ir, &call, dims, items)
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

    /// Exact unary operations on a checked dense value, not the sequence
    /// overload or a claim about the operand producer. The action verifier
    /// checks the authored operand register before the existing native call.
    pub(crate) fn admit_action_dense_read(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        use crate::builtins::{Availability, Effect};

        let call = ir.kernel_call(origin)?;
        let [operand] = call.operands() else {
            return None;
        };
        let operation = call.operation();
        let input = &ir.program().node(*operand).ty;
        let element @ Type::Prim(_) = input.array_element()? else {
            return None;
        };
        let result_matches = match (operation, call.result()) {
            (CoreOp::ArrayShape, Type::Seq(item)) => **item == Type::Prim(Prim::N),
            (CoreOp::Flatten, Type::Seq(item)) => item.as_ref() == element,
            // The existing ordered kernel owns the last-axis/rank guard,
            // exact shape of the result, work and numerical failures.
            (CoreOp::Sum, output) => {
                *element == Type::Prim(Prim::R) && output.array_element() == Some(element)
            }
            _ => false,
        };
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
            && result_matches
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

    /// Table -> Seq of the exact same closed row. This does not extend
    /// generic native register compatibility to arbitrary sequences of records.
    pub(crate) fn admit_composed_rows(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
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
            && native_whole_type(input)
            && call.result() == &call.source.ty
            && call.lift().is_none()
            && call.schema().is_none()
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
            && !closed_dense_view(ir, &call, spec)
        {
            return None;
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

/// Shape and strict input are separately evaluated before this ordinary
/// kernel checks their volume agreement. A directly authored Range instead
/// has its own pre-operand optimization, not a compatible constructor site.
fn closed_sequence_form(
    ir: ExecutionIr<'_>,
    call: &KernelCallDescriptor<'_>,
    dims: ExprId,
    items: ExprId,
) -> bool {
    let p = ir.program();
    matches!(&p.node(dims).ty, Type::Seq(item) if **item == Type::Prim(Prim::N))
        && matches!(&p.node(items).ty, Type::Seq(item)
            if matches!(**item, Type::Prim(_)) && call.source.ty.array_element() == Some(item))
        && !matches!(
            p.node(items).kind,
            ExprKind::Call(Target::Builtin(CoreOp::Range), _)
        )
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
fn closed_dense_view(
    ir: ExecutionIr<'_>,
    call: &KernelCallDescriptor<'_>,
    spec: &crate::builtins::Builtin,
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
    let dimensions = |id| matches!(ty(id), Type::Seq(n) if **n == Type::Prim(Prim::N));
    let input = match (call.operation(), call.operands()) {
        (CoreOp::Transpose, [input]) => *input,
        (CoreOp::ArraySection, [starts, counts, input])
            if dimensions(*starts) && dimensions(*counts) =>
        {
            *input
        }
        _ => return false,
    };
    ty(input)
        .array_element()
        .zip(source.ty.array_element())
        .is_some_and(|(before, after)| matches!(before, Type::Prim(_)) && before == after)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::{prepare, Mode};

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
}
