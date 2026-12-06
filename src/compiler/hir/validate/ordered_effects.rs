//! Independently re-admit the carrier declaration and each typed use.
use super::{
    capabilities::CheckedCapabilities, contextual::contextual_equations, invalid,
    nominal_structures, Error, HirProgram, Span, Type,
};
use crate::{
    core::operation::{ContextForm, ContextMethod, CoreOp, OrderedEffectCarrier, TraversalShape},
    hir::program::NominalLayout,
    types::NominalId,
};

pub(super) fn catalogue(p: &HirProgram) -> Result<(), Error> {
    if p.ordered_effects.is_empty() {
        return Ok(());
    }
    let sum_owners: std::collections::HashSet<_> =
        p.constructors.values().map(|ctor| &ctor.owner).collect();
    for (owner, carrier) in &p.ordered_effects {
        let shape = match p.nominal_schemas.get(owner) {
            Some(NominalLayout::Parametric { params, template }) => {
                OrderedEffectCarrier::of_record(params, template)
            }
            _ => None,
        };
        if shape != Some(*carrier)
            || p.nominal_payload_positions.get(owner) != Some(&0)
            || p.nominal_constructor_positions
                .get(owner)
                .is_some_and(|slots| !slots.is_empty())
            || sum_owners.contains(owner)
            || ![
                ContextMethod::Map,
                ContextMethod::Pure,
                ContextMethod::Apply,
            ]
            .iter()
            .all(|role| p.contextual_methods.contains_key(&(owner.clone(), *role)))
        {
            return Err(invalid(
                Span::default(),
                "invalid ordered traversal carrier evidence",
            ));
        }
    }
    Ok(())
}

fn carrier_payload<'a>(ty: &'a Type, owner: &NominalId) -> Option<&'a Type> {
    let (actual, args) = ty.nominal_parts()?;
    let [item] = args else { return None };
    (actual == owner).then_some(item)
}

pub(in crate::compiler::hir) fn native_shape(
    op: CoreOp,
    owner: &NominalId,
    inputs: &[&Type],
    output: &Type,
) -> Option<TraversalShape> {
    let shape =
        TraversalShape::of(inputs.last()?).filter(|shape| *shape != TraversalShape::Dense)?;
    let form = ContextForm::alias(op).filter(|form| form.collects())?;
    contextual_equations(
        form,
        inputs,
        output,
        carrier_payload(output, owner)?,
        |ty| carrier_payload(ty, owner),
        |_| Some(shape),
        false,
    )?
    .then_some(shape)
}

pub(super) fn signature(
    capabilities: &CheckedCapabilities<'_>,
    op: CoreOp,
    owner: &NominalId,
    inputs: &[&Type],
    output: &Type,
    at: Span,
) -> Result<(), Error> {
    let bad = || invalid(at, "invalid checked ordered traversal signature");
    // Confirm effect identity before checking a possibly nominal source.
    // A program cannot substitute a different owner with the same carrier.
    let input_effect = match (op, inputs) {
        (CoreOp::ContextTraverse, [Type::Fun(_, effect), _]) => Some(effect.as_ref()),
        (CoreOp::ContextCollect, [source]) => TraversalShape::of(source)
            .and_then(|shape| shape.parts(source))
            .map(|(item, _)| item)
            .or_else(|| {
                let (nominal, args) = source.nominal_parts()?;
                args.get(
                    *capabilities
                        .program
                        .nominal_payload_positions
                        .get(nominal)?,
                )
            }),
        _ => None,
    };
    carrier_payload(output, owner).ok_or_else(bad)?;
    carrier_payload(input_effect.ok_or_else(bad)?, owner).ok_or_else(bad)?;
    if !nominal_structures::signature(capabilities, op, None, inputs, output, at)?
        && native_shape(op, owner, inputs, output).is_none()
    {
        return Err(bad());
    }
    capabilities.structure(op, inputs, output, at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir::{self, ExprKind, Target},
        hir_eval, parser,
        semantic::{self, Mode},
        types::Prim,
    };

    const SOURCE: &str = r#"
carrier[~a] ::
    value : ?~a
wrap(x: ?~a): carrier[~a] := carrier =>
    value := x
map(f: ~a -> ~b, x: carrier[~a]): carrier[~b] := wrap (@: f (.value x))
pure(x: ~a): carrier[~a] := wrap (?1 x)
ap(f: carrier[~a -> ~b], x: carrier[~a]): carrier[~b] := wrap (@:: (.value f) (.value x))
instance carrier ::
    @: := map
    @1 := pure
    @:: := ap
traversal carrier ::
    value
visit(x: z): carrier[z] := pure x
direct := @>/ visit [1z]
reference : (z -> carrier[z]) -> [z] -> carrier[[z]] := &@>/
! =>
    ! print (.value direct)
"#;

    fn rejected(p: &HirProgram, message: &str) {
        let err = hir::validate(p).unwrap_err();
        assert!(err.message.contains(message), "{err}");
        let mut stdout = Vec::new();
        assert!(hir_eval::run_with_output(p, &mut stdout).is_err());
        assert!(stdout.is_empty());
    }

    #[test]
    fn rejects_forged_carrier_evidence_and_mismatched_uses_before_execution() {
        let parsed = parser::parse(SOURCE).unwrap();
        let ready = semantic::prepare(&parsed, Mode::Script).unwrap();
        let checked = ready.hir();

        let mut bad = checked.clone();
        *bad.ordered_effects.values_mut().next().unwrap() = OrderedEffectCarrier::Action;
        rejected(&bad, "invalid ordered traversal carrier evidence");

        let mut bad = checked.clone();
        bad.contextual_methods
            .retain(|(_, role), _| *role != ContextMethod::Pure);
        rejected(&bad, "invalid ordered traversal carrier evidence");

        let mut bad = checked.clone();
        bad.ordered_effects.clear();
        rejected(&bad, "invalid checked ordered traversal target");

        let mut bad = checked.clone();
        bad.arena
            .iter_mut()
            .find(|node| matches!(node.kind, ExprKind::Call(Target::OrderedContext(..), _)))
            .unwrap()
            .ty = Type::Prim(Prim::Z);
        rejected(&bad, "invalid checked ordered traversal signature");

        let mut bad = checked.clone();
        bad.arena
            .iter_mut()
            .find(|node| matches!(node.kind, ExprKind::Reference(Target::OrderedContext(..))))
            .unwrap()
            .ty = Type::Prim(Prim::Z);
        rejected(&bad, "invalid checked ordered traversal reference");
    }
}
