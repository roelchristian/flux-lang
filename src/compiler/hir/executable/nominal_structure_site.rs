//! Source-bound transfer to a registered Foldable or Traversable method.
use super::*;
use crate::core::operation::ContextMethod;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NominalStructureSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) effect_head: Option<u32>,
    pub(crate) role: ContextMethod,
    pub(crate) method: SymbolId,
    pub(crate) target: FunctionId,
    pub(crate) collect: bool,
}

struct CheckedStructure<'a> {
    operation: CoreOp,
    effect_head: Option<u32>,
    operands: &'a [ExprId],
    role: ContextMethod,
    method: SymbolId,
    identity: Option<&'a Type>,
}

impl NominalStructureSite {
    fn checked_call(source: &HirProgram, origin: ExprId) -> Option<CheckedStructure<'_>> {
        let node = source.node(origin);
        let ExprKind::Call(target, operands) = &node.kind else {
            return None;
        };
        if node.lift_mode.is_some() || node.callee_type.is_some() {
            return None;
        }
        let (operation, effect_head) = match target {
            Target::Builtin(operation) => (*operation, None),
            Target::Contextual(operation, head) => (*operation, Some(*head)),
            Target::OrderedContext(operation, owner)
                if node
                    .ty
                    .nominal_parts()
                    .is_some_and(|(actual, _)| actual == owner) =>
            {
                (*operation, None)
            }
            _ => return None,
        };
        let mut inputs = [&node.ty; 3];
        let inputs = inputs.get_mut(..operands.len())?;
        for (input, operand) in inputs.iter_mut().zip(operands) {
            *input = &source.node(*operand).ty;
        }
        let (role, method, identity) = super::super::validate::authored_structure_method(
            source,
            (operation, effect_head),
            inputs,
            &node.ty,
        )?;
        Some(CheckedStructure {
            operation,
            effect_head,
            operands,
            role,
            method,
            identity,
        })
    }

    pub(super) fn supports(source: &HirProgram, origin: ExprId) -> bool {
        Self::checked_call(source, origin).is_some()
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        owns_effect: impl FnOnce(u32) -> bool,
        owner: impl FnOnce(SymbolId) -> Option<(Origin, FunctionId)>,
    ) -> Option<Self> {
        let CheckedStructure {
            operation,
            effect_head,
            operands,
            role,
            method,
            identity,
        } = Self::checked_call(source, origin)?;
        if effect_head.is_some_and(|head| !owns_effect(head)) {
            return None;
        }
        let (declaration, target) = owner(method)?;
        let definition = declaration.definition(source)?;
        let node = source.node(origin);
        let identity = identity.map(|ty| Type::Fun(Box::new(ty.clone()), Box::new(ty.clone())));
        let signature = method_signature(
            identity
                .iter()
                .chain(operands.iter().map(|operand| &source.node(*operand).ty)),
            &node.ty,
        );
        (matches!(declaration, Origin::Named { .. })
            && definition.symbol == method
            && definition.formals.len() == role.arity()
            && signature_instance_in(Some(source), &definition.scheme.ty, &signature))
        .then_some(Self {
            origin,
            operation,
            effect_head,
            role,
            method,
            target,
            collect: identity.is_some(),
        })
    }

    pub(crate) fn checked_inputs<'a>(
        self,
        source: &HirProgram,
        operation: CoreOp,
        inputs: &'a [Type],
        output: &Type,
    ) -> Option<Option<&'a Type>> {
        let (role, method, identity) = Self::live_selection(source, operation, inputs, output)?;
        (role == self.role && method == self.method && identity.is_some() == self.collect)
            .then_some(identity)
    }

    pub(crate) fn live_selection<'a>(
        source: &HirProgram,
        operation: CoreOp,
        inputs: &'a [Type],
        output: &Type,
    ) -> Option<(ContextMethod, SymbolId, Option<&'a Type>)> {
        let mut references = [inputs.first()?; 3];
        let references = references.get_mut(..inputs.len())?;
        for (reference, input) in references.iter_mut().zip(inputs) {
            *reference = input;
        }
        super::super::validate::authored_structure_method(
            source,
            (operation, None),
            references,
            output,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nominal_structure_and_constructor_evidence_are_rederived() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../tests/fixtures/consummatio/nominal-structure-references.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("complete nominal structural image");
        verify::module(ir, &image).unwrap();
        let (index, original) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, site)| match site.callee {
                Callee::NominalStructure(site) => Some((index, site)),
                _ => None,
            })
            .unwrap();
        for replacement in [
            NominalStructureSite {
                origin: ExprId(0),
                ..original
            },
            NominalStructureSite {
                operation: CoreOp::Fold,
                ..original
            },
            NominalStructureSite {
                role: ContextMethod::Fold,
                ..original
            },
            NominalStructureSite {
                method: SymbolId(usize::MAX),
                ..original
            },
            NominalStructureSite {
                target: FunctionId(0),
                ..original
            },
            NominalStructureSite {
                collect: !original.collect,
                ..original
            },
        ] {
            assert_ne!(replacement, original);
            let mut changed = lower::complete_startup(ir).unwrap();
            changed.sites[index].callee = Callee::NominalStructure(replacement);
            assert!(verify::module(ir, &changed).is_err());
        }

        let mut changed = lower::complete_startup(ir).unwrap();
        let representation = changed
            .functions
            .iter_mut()
            .flat_map(|function| function.constructors.iter_mut())
            .find(|entry| entry.capabilities.iter().next().is_none())
            .unwrap();
        representation
            .capabilities
            .insert(crate::core::operation::ContextCapability::Functor);
        assert!(verify::module(ir, &changed).is_err());
    }
}
