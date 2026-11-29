//! Pure structural steps shared by contextual kernels and action plans.
use super::{invariant, succeeded, Eval, Rc, Span, Type, R, V};
use crate::core::operation::TraversalShape;

/// Finite structural instances with zero or one selected payload.
/// A Result failure is *structure*, not the effect's failure.
pub(super) fn selected(source: &V, shape: TraversalShape, span: Span) -> R<Option<&V>> {
    match (shape, source) {
        (TraversalShape::Optional, V::Optional(value)) => Ok(value.as_deref()),
        (TraversalShape::Result, V::Outcome(value)) => Ok(value.as_ref().ok().map(Rc::as_ref)),
        _ => Err(invariant(
            span,
            "invalid checked single-payload traversal source",
        )),
    }
}

pub(super) fn replace(shape: TraversalShape, value: V, span: Span) -> R<V> {
    match shape {
        TraversalShape::Optional => Ok(V::Optional(Some(Rc::new(value)))),
        TraversalShape::Result => Ok(succeeded(value)),
        TraversalShape::Sequence | TraversalShape::Abstract(_) => Err(invariant(
            span,
            "expected a concrete single-payload traversal shape",
        )),
    }
}

pub(super) fn fold_single(
    eval: &mut Eval<'_>,
    args: &[V],
    (shape, source): (TraversalShape, &Type),
    accumulator: &Type,
    span: Span,
) -> R<V> {
    let [callback, seed, structure] = args else {
        return Err(invariant(span, "invalid checked structural fold arity"));
    };
    let Some((element, _)) = shape.parts(source) else {
        return Err(invariant(span, "invalid checked structural fold signature"));
    };
    match selected(structure, shape, span)? {
        Some(item) => eval.apply_dyadic(
            callback,
            (seed.clone(), accumulator),
            (item.clone(), element),
            accumulator,
            span,
        ),
        None => Ok(seed.clone()),
    }
}
