//! A native call's source-bound metadata, borrowed from admitted HIR.
//! This is not permission to execute earlier, skip operands, or force a value.
use super::{CoreOp, ExecutionIr, ExprId, ExprKind, ExprNode, LiftMode, Span, TableSchema, Target};
use crate::{core::operation::Operation, types::Type};
use std::rc::Rc;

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
    Query,
    Stream,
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
    pub(crate) fn admit(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        let family = match operation {
            // Axes constructs a view over existing backing; ravel traverses
            // it in logical order. Neither starts a pre-operand numeric plan.
            CoreOp::ArrayMatMul | CoreOp::ArrayDot | CoreOp::ArrayAxes | CoreOp::ArrayRavel => {
                KernelFamily::Dense
            }
            CoreOp::QueryFrom | CoreOp::QueryLimit | CoreOp::QueryMaterialize => {
                KernelFamily::Query
            }
            CoreOp::StreamRange
            | CoreOp::StreamRepeat
            | CoreOp::StreamTake
            | CoreOp::StreamCollect => KernelFamily::Stream,
            // A lone dense shape read does not amortize VM entry. Numerical
            // regions retain their independent pre-operand HIR schedule.
            _ => return None,
        };
        if call.lift().is_some()
            || crate::builtins::for_operation(operation)
                .is_none_or(|spec| spec.arity != call.operands().len())
        {
            return None;
        }
        // HIR verifies full signatures. The image requires every value to
        // additionally live in the closed, explicitly supported slot domain.
        if !native_register_type(call.result())
            || call
                .operands()
                .iter()
                .any(|id| !native_register_type(&ir.program().node(*id).ty))
        {
            return None;
        }
        Some(Self {
            origin,
            operation,
            family,
        })
    }
}

/// Bound descriptor complexity, not logical collection sizes. In particular,
/// no arbitrary opaque nominal, open row, callable, or action fits a slot.
pub(super) fn native_whole_type(ty: &Type) -> bool {
    let item = |ty: &Type| matches!(ty, Type::Prim(_));
    let row = |ty: &Type| match ty {
        Type::Record(r) if r.tail.is_none() && r.fields.len() <= 32 => r
            .fields
            .iter()
            .all(|(label, ty)| label.len() <= 128 && item(ty)),
        _ => false,
    };
    if let Some(element) = ty.array_element().or_else(|| ty.stream_element()) {
        return item(element);
    }
    if let Some(element) = ty.query_row() {
        return row(element);
    }
    match ty {
        Type::Seq(element) => item(element),
        Type::Table(element) => row(element),
        _ => false,
    }
}

fn native_register_type(ty: &Type) -> bool {
    matches!(ty, Type::Prim(_)) || native_whole_type(ty)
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
}
