//! Source-bound transfer to a registered Foldable or Traversable method.
use super::*;
use crate::core::operation::ContextMethod;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NominalStructureSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) role: ContextMethod,
    pub(crate) method: SymbolId,
    pub(crate) target: FunctionId,
    pub(crate) collect: bool,
}

impl NominalStructureSite {
    fn checked_call(
        source: &HirProgram,
        origin: ExprId,
    ) -> Option<(CoreOp, ContextMethod, SymbolId, Option<&Type>)> {
        let call = ExecutionIr::from_prepared(source).kernel_call(origin)?;
        if call.lift().is_some() || source.node(origin).callee_type.is_some() {
            return None;
        }
        let mut inputs = [&source.node(origin).ty; 3];
        let operands = inputs.get_mut(..call.operands().len())?;
        for (input, operand) in operands.iter_mut().zip(call.operands()) {
            *input = &source.node(*operand).ty;
        }
        let (role, method, identity) = super::super::validate::authored_structure_method(
            source,
            call.operation(),
            operands,
            call.result(),
        )?;
        Some((call.operation(), role, method, identity))
    }

    pub(super) fn supports(source: &HirProgram, origin: ExprId) -> bool {
        Self::checked_call(source, origin).is_some()
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        owner: impl FnOnce(SymbolId) -> Option<(Origin, FunctionId)>,
    ) -> Option<Self> {
        let (operation, role, method, identity) = Self::checked_call(source, origin)?;
        let (declaration, target) = owner(method)?;
        let definition = declaration.definition(source)?;
        let node = source.node(origin);
        let ExprKind::Call(Target::Builtin(_), operands) = &node.kind else {
            return None;
        };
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
            role,
            method,
            target,
            collect: identity.is_some(),
        })
    }

    pub(crate) fn checked_inputs<'a>(
        self,
        source: &HirProgram,
        inputs: &'a [Type],
        output: &Type,
    ) -> Option<Option<&'a Type>> {
        let (role, method, identity) =
            Self::live_selection(source, self.operation, inputs, output)?;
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
        super::super::validate::authored_structure_method(source, operation, references, output)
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
            .find(|entry| entry.capability.is_none())
            .unwrap();
        representation.capability = Some(crate::types::Class::Functor);
        assert!(verify::module(ir, &changed).is_err());
    }
}
