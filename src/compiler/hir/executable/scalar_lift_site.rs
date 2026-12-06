//! Ownership of an authored scalar application over a strict collection.
use super::*;
use crate::builtins::{Availability, Effect, MathShape};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ScalarLiftSite {
    pub(crate) origin: ExprId,
    pub(crate) target: Option<FunctionId>,
    pub(crate) width: u16,
}

impl ScalarLiftSite {
    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        callable: impl FnOnce(SymbolId) -> Option<(Origin, FunctionId)>,
    ) -> Option<Self> {
        let node = source.node(origin);
        let ExprKind::Call(target, operands) = &node.kind else {
            return None;
        };
        if node.evidence != Some(Operation::ScalarLift)
            || node.lift_mode.is_some()
            || node.table_schema.is_some()
        {
            return None;
        }
        let declared = node.callee_type.as_ref()?;
        let mut output = declared;
        let mut inputs = Vec::with_capacity(operands.len());
        let mut carrier = MathShape::Scalar;
        let mut unreachable = false;
        for id in operands {
            let Type::Fun(input, rest) = output else {
                return None;
            };
            if !matches!(input.as_ref(), Type::Prim(_) | Type::Var(_)) {
                return None;
            }
            let actual = &source.node(*id).ty;
            if *actual == Type::Never {
                unreachable = true;
            } else {
                let shape = MathShape::of(actual);
                if shape.inner(actual)? != input.as_ref() {
                    return None;
                }
                if shape != MathShape::Scalar {
                    if carrier != MathShape::Scalar && carrier != shape {
                        return None;
                    }
                    carrier = shape;
                }
            }
            inputs.push(input.as_ref());
            output = rest;
        }
        let output_matches = if unreachable {
            node.ty == Type::Never
        } else {
            MathShape::of(&node.ty) == carrier && carrier.inner(&node.ty) == Some(output)
        };
        if carrier == MathShape::Scalar
            || !matches!(output, Type::Prim(_) | Type::Var(_))
            || !output_matches
        {
            return None;
        }
        let target = match target {
            Target::Symbol(symbol) => {
                let (owner, function) = callable(*symbol)?;
                let definition = owner.definition(source)?;
                let descriptor = source.callable_descriptor(definition.body)?;
                if definition.symbol != *symbol
                    || definition.formals.len() != operands.len()
                    || descriptor.shape_contract.is_some()
                    || !signature_instance_in(Some(source), &definition.scheme.ty, declared)
                {
                    return None;
                }
                Some(function)
            }
            Target::Builtin(operation) => {
                let spec = crate::builtins::for_operation(*operation)?;
                if spec.availability != Availability::Runtime
                    || spec.effect != Effect::Pure
                    || !spec
                        .algebra_signature()
                        .is_some_and(|signature| signature.complex())
                    || super::super::validate::algebra_signature(spec, &inputs, output, node.span)
                        .is_err()
                {
                    return None;
                }
                None
            }
            _ => return None,
        };
        Some(Self {
            origin,
            target,
            width: u16::try_from(operands.len()).ok()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifted_call_retains_the_exact_declaration_and_operand_width() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/scalar-lifts.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        let (index, original) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, site)| match site.callee {
                Callee::ScalarLift(lift) if lift.target.is_some() => Some((index, lift)),
                _ => None,
            })
            .unwrap();
        for forged in [
            ScalarLiftSite {
                target: None,
                ..original
            },
            ScalarLiftSite {
                width: original.width + 1,
                ..original
            },
        ] {
            image.sites[index].callee = Callee::ScalarLift(forged);
            assert!(verify::module(ir, &image).is_err());
        }
        image.sites[index].callee = Callee::ScalarLift(original);
        verify::module(ir, &image).unwrap();
    }
}
