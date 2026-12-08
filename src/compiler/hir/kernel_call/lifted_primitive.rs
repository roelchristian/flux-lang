//! Post-operand execution of a checked primitive over a sequence or array.
use super::*;
use crate::{
    builtins::{promote, Availability, BinaryDomain, Effect, MathShape, Numeric},
    core::semantics::CallbackBehavior,
    types::{Capabilities, Class},
};

impl NativeKernelSite {
    pub(in crate::compiler::hir) fn admit_lifted_primitive(
        ir: ExecutionIr<'_>,
        origin: ExprId,
    ) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let mode = call.lift().filter(|mode| *mode != LiftMode::Scalar)?;
        let operation = call.operation();
        let spec = crate::builtins::for_operation(operation)?;
        if spec.availability != Availability::Runtime
            || call.schema().is_some()
            || call.source.callee_type.is_some()
            || call.result() != &call.source.ty
        {
            return None;
        }
        let source_matches = call.source_operation_matches(ir)
            || matches!(&call.source.evidence, Some(Operation::Numeric { operator, .. })
                if crate::builtins::lookup(operator).and_then(|entry| entry.op) == Some(operation));
        if !source_matches {
            return None;
        }
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &ir.program().node(*id).ty)
            .collect();
        if lifted_primitive_mode(spec, operation, &inputs, call.result()) != Some(mode) {
            return None;
        }
        let contract = spec.execution_contract(&inputs, call.result(), Some(mode));
        (contract.effect == Effect::Pure && contract.callbacks == CallbackBehavior::NoCallbacks)
            .then_some(Self {
                origin,
                operation,
                family: KernelFamily::Leaf,
            })
    }

    /// The ordinary lifted dispatcher evaluates both operands before running
    /// the rational kernel. An abstract element needs its own Exact witness.
    pub(in crate::compiler::hir) fn admit_lifted_exact_division(
        ir: ExecutionIr<'_>,
        origin: ExprId,
        exact: impl Fn(u32) -> bool,
    ) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let [left, right] = call.operands() else {
            return None;
        };
        let mode = call.lift().filter(|mode| *mode != LiftMode::Scalar)?;
        let inputs = [&ir.program().node(*left).ty, &ir.program().node(*right).ty];
        (call.operation() == CoreOp::Div
            && call.schema().is_none()
            && call.source.callee_type.is_none()
            && call.result() == &call.source.ty
            && matches!(&call.source.evidence, Some(Operation::Numeric { operator, .. })
                if crate::builtins::lookup(operator).and_then(|spec| spec.op) == Some(CoreOp::Div))
            && inputs
                .iter()
                .any(|ty| ty.find_map(Type::variable_id).is_some())
            && exact_division_mode(&inputs, call.result(), exact) == Some(mode))
        .then_some(Self {
            origin,
            operation: CoreOp::Div,
            family: KernelFamily::CollectionTemplate,
        })
    }
}

/// Check the collection lift and its rational result independently of how
/// each of the two exact operand types was instantiated.
pub(super) fn exact_division_mode(
    inputs: &[&Type],
    output: &Type,
    exact: impl Fn(u32) -> bool,
) -> Option<LiftMode> {
    let [_, _] = inputs else {
        return None;
    };
    let mode = super::collection_lift_mode(inputs)?;
    (lift_shape(mode).inner(output) == Some(&Type::Prim(Prim::Q))
        && inputs
            .iter()
            .all(|input| match MathShape::of(input).inner(input) {
                Some(Type::Prim(Prim::N | Prim::Z | Prim::Q | Prim::D)) => true,
                Some(Type::Var(id)) => exact(*id),
                _ => false,
            }))
    .then_some(mode)
}

fn lift_shape(mode: LiftMode) -> MathShape {
    match mode {
        LiftMode::Scalar => MathShape::Scalar,
        LiftMode::LeftSequence | LiftMode::RightSequence | LiftMode::Pairwise => {
            MathShape::Sequence
        }
        LiftMode::LeftArray | LiftMode::RightArray | LiftMode::ArrayPair => MathShape::Dense,
    }
}

fn lifted_primitive_mode(
    spec: &crate::builtins::Builtin,
    operation: CoreOp,
    inputs: &[&Type],
    output: &Type,
) -> Option<LiftMode> {
    if spec.shape != crate::builtins::Shape::Elementwise || spec.arity != inputs.len() {
        return None;
    }
    let mode = super::collection_lift_mode(inputs)?;
    let leaves: Vec<_> = inputs
        .iter()
        .map(|ty| MathShape::of(ty).inner(ty))
        .collect::<Option<_>>()?;
    primitive_signature(operation, spec, &leaves, lift_shape(mode).inner(output)?).then_some(mode)
}

fn numeric(primitive: Prim) -> Option<Numeric> {
    Some(match primitive {
        Prim::N => Numeric::N,
        Prim::Z => Numeric::Z,
        Prim::Q => Numeric::Q,
        Prim::D => Numeric::D,
        Prim::R => Numeric::R,
        _ => return None,
    })
}

fn closed_scalar_class(class: Class, primitive: Prim) -> bool {
    let mut obligations = Vec::new();
    Capabilities::default()
        .obligations(class, &Type::Prim(primitive), &mut obligations)
        .is_ok()
        && obligations.is_empty()
}

fn primitive_signature(
    operation: CoreOp,
    spec: &crate::builtins::Builtin,
    inputs: &[&Type],
    output: &Type,
) -> bool {
    use CoreOp::*;
    let Type::Prim(result) = output else {
        return false;
    };
    match (operation, inputs) {
        (
            ToNatural | ToInteger | ToRational | ToDecimal | ToReal | ToComplex,
            [Type::Prim(input)],
        ) => {
            let required = match operation {
                ToNatural => Prim::N,
                ToInteger => Prim::Z,
                ToRational => Prim::Q,
                ToDecimal => Prim::D,
                ToReal => Prim::R,
                _ => Prim::Cx,
            };
            *result == required
                && (numeric(*input).is_some() || (*input, required) == (Prim::Cx, Prim::Cx))
        }
        (Negate | Abs, [Type::Prim(input)]) => {
            numeric(*input).is_some()
                && *result
                    == if operation == Negate && *input == Prim::N {
                        Prim::Z
                    } else {
                        *input
                    }
        }
        (Add | Sub | Mul | Div, [Type::Prim(Prim::Cx), Type::Prim(Prim::Cx)]) => {
            *result == Prim::Cx
        }
        (Add | Sub | Mul | Div | Quotient | Remainder, [Type::Prim(left), Type::Prim(right)]) => {
            numeric(*left)
                .zip(numeric(*right))
                .and_then(|(left, right)| promote(left, right))
                .and_then(|joined| {
                    BinaryDomain::from_rule(spec.rule)?
                        .result(spec.canonical, joined)
                        .ok()
                })
                .is_some_and(|expected| numeric(*result) == Some(expected))
        }
        (Pow, [Type::Prim(base), Type::Prim(Prim::N)]) => {
            (numeric(*base).is_some() || *base == Prim::Cx) && base == result
        }
        (Lt | Le | Gt | Ge | Equal | NotEqual, [Type::Prim(left), Type::Prim(right)]) => {
            let class = if matches!(operation, Equal | NotEqual) {
                Class::Eq
            } else {
                Class::Ord
            };
            *result == Prim::B
                && (left == right && closed_scalar_class(class, *left)
                    || numeric(*left)
                        .zip(numeric(*right))
                        .is_some_and(|(left, right)| promote(left, right).is_some()))
        }
        (Not, [Type::Prim(Prim::B)]) | (And | Or, [Type::Prim(Prim::B), Type::Prim(Prim::B)]) => {
            *result == Prim::B
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        parser,
        semantic::{prepare, Mode},
    };

    #[test]
    fn lifted_primitive_reconstructs_mode_result_and_numeric_evidence() {
        let syntax = parser::parse("sum := + [1z 2z] 3z\n").unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let mut program = prepared.hir().clone();
        let id = program.groups[0][0].body;
        let original = program.node(id).clone();
        let admits = |program: &HirProgram| {
            NativeKernelSite::admit_lifted_primitive(ExecutionIr::from_prepared(program), id)
                .is_some()
        };
        assert!(admits(&program));

        program.arena[id.0].lift_mode = Some(LiftMode::Pairwise);
        assert!(!admits(&program));
        program.arena[id.0] = original.clone();
        let wrong = Type::Seq(Box::new(Type::Prim(Prim::R)));
        program.arena[id.0].ty = wrong.clone();
        program.arena[id.0].evidence = Some(Operation::Numeric {
            operator: "+".into(),
            result: wrong,
        });
        assert!(!admits(&program));
        program.arena[id.0] = original;
        program.arena[id.0].evidence = Some(Operation::Builtin("-".into()));
        assert!(!admits(&program));
    }

    #[test]
    fn lifted_exact_division_requires_both_lexical_witnesses_and_the_rational_lift() {
        let syntax =
            parser::parse("divide(xs:array[~a],y:~b):array[q] | exact ~a, exact ~b := / xs y\n")
                .unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let source = prepared.hir();
        let definition = &source.groups[0][0];
        let id = definition.body;
        let admits = |program: &HirProgram, rejected: Option<u32>| {
            NativeKernelSite::admit_lifted_exact_division(
                ExecutionIr::from_prepared(program),
                id,
                |id| rejected != Some(id),
            )
            .is_some()
        };
        assert!(admits(source, None));
        for constraint in &definition.scheme.constraints {
            let Type::Var(id) = constraint.ty else {
                unreachable!();
            };
            assert!(!admits(source, Some(id)));
        }

        let mut forged = source.clone();
        forged.arena[id.0].lift_mode = Some(LiftMode::ArrayPair);
        assert!(!admits(&forged, None));

        let mut forged = source.clone();
        let wrong = Type::dense_array(Type::Prim(Prim::R));
        forged.arena[id.0].ty = wrong.clone();
        forged.arena[id.0].evidence = Some(Operation::Numeric {
            operator: "/".into(),
            result: wrong,
        });
        assert!(!admits(&forged, None));

        let mut forged = source.clone();
        forged.arena[id.0].evidence = Some(Operation::Numeric {
            operator: "*".into(),
            result: forged.arena[id.0].ty.clone(),
        });
        assert!(!admits(&forged, None));
    }
}
