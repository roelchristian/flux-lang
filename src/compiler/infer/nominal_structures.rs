//! Concrete source structures for Fold, Traverse and derived Collect.
use super::{b, Engine, R};
use crate::{
    core::operation::{ContextCapability, ContextForm, ContextKind, ContextMethod, TraversalShape},
    types::{Class, NominalId, Type},
};

impl Engine<'_> {
    pub(super) fn ordered_effect_payload<'a>(
        &self,
        ty: &'a Type,
    ) -> Option<(&'a NominalId, &'a Type)> {
        let (owner, args) = ty.nominal_parts()?;
        let [item] = args else { return None };
        self.result
            .ordered_effects
            .contains_key(owner)
            .then_some((owner, item))
    }

    pub(super) fn ordered_traversal_type(
        &mut self,
        form: ContextForm,
        inputs: &[Type],
        wanted: Option<&Type>,
    ) -> R<Option<Type>> {
        let source = self.resolve(inputs.last().expect("traversal source"))?;
        let shape = TraversalShape::of(&source);
        let source_item = shape.and_then(|shape| shape.parts(&source));
        let callback = if form == ContextForm::Traverse {
            Some(self.resolve(&inputs[0])?)
        } else {
            None
        };
        let effect = match (&callback, source_item) {
            (Some(Type::Fun(_, result)), _) => Some(self.resolve(result)?),
            (None, Some((item, _))) => Some(self.resolve(item)?),
            _ => None,
        };
        let selected = effect
            .as_ref()
            .and_then(|ty| self.ordered_effect_payload(ty));
        let hinted = wanted.and_then(|ty| self.ordered_effect_payload(ty));
        let Some(owner) = selected.or(hinted).map(|(owner, _)| owner.clone()) else {
            return Ok(None);
        };
        let Some((item, fixed)) = source_item else {
            return Err(self.err("ordered traversal requires an admitted source structure"));
        };
        let shape = shape.expect("source shape with payload");
        if shape == TraversalShape::Dense {
            return Err(self.err("nominal ordered effects do not yet support dense traversal"));
        }
        if let TraversalShape::Abstract(head) = shape {
            self.req(Class::Traversable, &Class::constructor_obligation(head))?;
        }
        let payload = selected
            .map(|(_, item)| item.clone())
            .or_else(|| {
                hinted
                    .and_then(|(_, structure)| shape.parts(structure).map(|(item, _)| item.clone()))
            })
            .unwrap_or_else(|| self.cx.fresh());
        let wrapped = Type::Applied(owner.clone(), vec![payload.clone()]);
        let output = Type::Applied(owner, vec![shape.wrap(payload, fixed)]);
        match (form, &callback) {
            (ContextForm::Traverse, Some(callback)) => {
                self.unify(callback, &super::f(item.clone(), wrapped))?;
            }
            (ContextForm::Collect, _) => self.unify(item, &wrapped)?,
            _ => unreachable!("ordered traversal form"),
        };
        if let Some(wanted) = wanted {
            self.unify(&output, wanted)?;
        }
        Ok(Some(output))
    }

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
            ty if self.ordered_effect_payload(ty).is_some() => {
                let (owner, item) = self.ordered_effect_payload(ty).expect("checked carrier");
                Type::Applied(owner.clone(), vec![shape(item.clone())])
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
