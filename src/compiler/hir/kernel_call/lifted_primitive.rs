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
    let shape = match mode {
        LiftMode::LeftSequence | LiftMode::RightSequence | LiftMode::Pairwise => {
            MathShape::Sequence
        }
        LiftMode::LeftArray | LiftMode::RightArray | LiftMode::ArrayPair => MathShape::Dense,
        LiftMode::Scalar => return None,
    };
    let leaves: Vec<_> = inputs
        .iter()
        .map(|ty| MathShape::of(ty).inner(ty))
        .collect::<Option<_>>()?;
    primitive_signature(operation, spec, &leaves, shape.inner(output)?).then_some(mode)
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
}
