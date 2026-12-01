//! Transport a sealed nominal carrier through the ordered traversal kernels.
use super::{evidence::type_heap_bytes, primitives::witnessed_op, Eval};
use crate::{
    core::operation::{
        ContextForm, ContextKind, ContextMethod, OrderedEffectCarrier, TraversalShape,
    },
    hir::{CoreOp, Span},
    hir_eval::{
        error, invariant, resources,
        value::{function, Function, OrderedCarrier},
        R, V,
    },
    types::{NominalId, Type},
};
use std::rc::Rc;

fn payload<'a>(ty: &'a Type, owner: &NominalId, at: Span) -> R<&'a Type> {
    if let Some((candidate, [item])) = ty.nominal_parts() {
        if candidate == owner {
            return Ok(item);
        }
    }
    Err(invariant(
        at,
        "ordered traversal changed its checked effect wrapper",
    ))
}

impl Eval<'_> {
    pub(super) fn ordered_effect_owner<'ty>(
        &self,
        op: CoreOp,
        output: &'ty Type,
    ) -> Option<&'ty NominalId> {
        if !matches!(op, CoreOp::ContextTraverse | CoreOp::ContextCollect) {
            return None;
        }
        let (owner, _) = output.nominal_parts()?;
        self.p.ordered_effects.contains_key(owner).then_some(owner)
    }

    pub(super) fn ordered_context(
        &mut self,
        op: CoreOp,
        owner: &NominalId,
        args: Vec<V>,
        inputs: &[Type],
        output: &Type,
        at: Span,
    ) -> R<V> {
        let form = match op {
            CoreOp::ContextTraverse => ContextForm::Traverse,
            CoreOp::ContextCollect => ContextForm::Collect,
            _ => {
                return Err(invariant(
                    at,
                    "unexpected checked ordered traversal operation",
                ))
            }
        };
        let kind = match self.p.ordered_effects.get(owner) {
            Some(OrderedEffectCarrier::Optional) => ContextKind::Optional,
            Some(OrderedEffectCarrier::Action) => ContextKind::Action,
            None => return Err(invariant(at, "missing checked ordered effect wrapper")),
        };
        let result = payload(output, owner, at)?;
        let source_ty = inputs
            .last()
            .ok_or_else(|| invariant(at, "missing ordered traversal source"))?;

        // A registered source method owns the shape. It receives the original
        // effect witness, not the carrier's type. Its recursive traversal of
        // native sources can then enter this adapter at the appropriate time.
        if source_ty.nominal_parts().is_some_and(|(owner, _)| {
            self.p
                .contextual_methods
                .contains_key(&(owner.clone(), ContextMethod::Traverse))
        }) {
            let native = form
                .builtin_kernel(kind)
                .and_then(witnessed_op)
                .ok_or_else(|| invariant(at, "missing checked native traversal operation"))?;
            return self.witnessed_core(native, args, inputs, output, None, at);
        }

        let mut values = args.into_iter();
        let (adapter, domain, effect) = match (form, inputs) {
            (ContextForm::Traverse, [Type::Fun(domain, effect), _]) => {
                let callback = values
                    .next()
                    .ok_or_else(|| invariant(at, "missing ordered traversal callback"))?;
                let item = payload(effect, owner, at)?;
                let bytes = (|| {
                    type_heap_bytes(domain)?
                        .checked_add(type_heap_bytes(effect)?)
                        .and_then(|bytes| bytes.checked_add(size_of::<OrderedCarrier>()))
                        .ok_or(resources::TRACKED_MEMORY_LIMIT)
                })()
                .map_err(|why| error(at, why))?;
                let memory = resources::reserve(bytes).map_err(|why| error(at, why))?;
                let adapter = function(Function::OrderedCarrier(Rc::new(OrderedCarrier {
                    callback,
                    input: domain.as_ref().clone(),
                    output: effect.as_ref().clone(),
                    _memory: memory,
                })));
                (adapter, domain.as_ref(), item)
            }
            (ContextForm::Collect, [_]) => {
                let Some((wrapped, _)) =
                    TraversalShape::of(source_ty).and_then(|shape| shape.parts(source_ty))
                else {
                    return Err(invariant(at, "invalid checked ordered collect source"));
                };
                (
                    function(Function::Projection("value".into())),
                    wrapped,
                    payload(wrapped, owner, at)?,
                )
            }
            _ => return Err(invariant(at, "invalid checked ordered traversal operands")),
        };
        let source = values
            .next()
            .ok_or_else(|| invariant(at, "missing ordered traversal value"))?;
        let native = ContextForm::Traverse
            .builtin_kernel(kind)
            .and_then(witnessed_op)
            .ok_or_else(|| invariant(at, "missing ordered carrier traversal kernel"))?;
        // Admit the result record before entering the kernel, as for
        // ordinary record construction, including its field-name allocation.
        Ok(V::Record(resources::SharedValues::try_named(
            1,
            std::iter::once("value".len()),
            at,
            std::iter::once_with(|| {
                let value = self.witnessed_core(
                    native,
                    vec![adapter, source],
                    &[
                        Type::Fun(
                            Box::new(domain.clone()),
                            Box::new(kind.wrap(effect.clone(), None)),
                        ),
                        source_ty.clone(),
                    ],
                    &kind.wrap(result.clone(), None),
                    None,
                    at,
                )?;
                Ok(("value".into(), value))
            }),
        )?))
    }
}
