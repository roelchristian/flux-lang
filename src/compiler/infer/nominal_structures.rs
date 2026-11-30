//! Concrete source structures for Fold, Traverse and derived Collect.
use super::{b, Engine, R};
use crate::{
    core::operation::{ContextCapability, ContextForm, ContextKind, ContextMethod},
    types::{Class, Type},
};

impl Engine<'_> {
    pub(super) fn nominal_structure_item<'a>(
        &self,
        role: ContextMethod,
        source: &'a Type,
    ) -> Option<&'a Type> {
        let (owner, arguments) = source.nominal_parts()?;
        let position = *self.result.nominal_payload_positions.get(owner)?;
        let item = arguments.get(position)?;
        self.result
            .contextual_methods
            .contains_key(&(owner.clone(), role))
            .then_some(item)
    }

    pub(super) fn nominal_traversal_type(
        &mut self,
        form: ContextForm,
        inputs: &[Type],
        want: Option<&Type>,
    ) -> R<Option<Type>> {
        let source = self.resolve(inputs.last().expect("traversal source"))?;
        let Some(item) = self.nominal_structure_item(ContextMethod::Traverse, &source) else {
            return Ok(None);
        };
        self.require_nominal_role(ContextMethod::Traverse, &source)?;
        let (owner, arguments) = source.nominal_parts().expect("nominal traversal source");
        let position = self.result.nominal_payload_positions[owner];
        let effect = if form == ContextForm::Traverse {
            let callback = self.resolve(&inputs[0])?;
            let Type::Fun(domain, result) = callback else {
                return Err(self.err("traversable method needs a unary callback"));
            };
            self.unify(&domain, item)?;
            self.resolve(&result)?
        } else {
            self.resolve(item)?
        };
        let shape = |item| {
            let mut arguments = arguments.to_vec();
            arguments[position] = item;
            Type::Applied(owner.clone(), arguments)
        };
        let output = match &effect {
            Type::ApplyCtor(head, item) => {
                self.req(
                    Class::TraversalEffect,
                    &Class::constructor_obligation(*head),
                )?;
                Type::ApplyCtor(*head, b(shape(item.as_ref().clone())))
            }
            ty => {
                let kind = ContextKind::outer(ty)
                    .filter(|kind| kind.supports(ContextCapability::TraversalEffect))
                    .ok_or_else(|| {
                        self.err("traversable method needs an ordered traversal effect")
                    })?;
                let (item, fixed) = kind.parts(ty).expect("checked effect shape");
                kind.wrap(shape(item.clone()), fixed)
            }
        };
        if let Some(want) = want {
            self.unify(&output, want)?;
        }
        Ok(Some(output))
    }
}
