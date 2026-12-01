//! Pure structural steps shared by contextual kernels and action plans.
use super::{invariant, succeeded, Eval, Rc, Span, Type, R, V};
use crate::core::operation::TraversalShape;

/// A checked source with arbitrarily many logical members. The array case
/// reads directly from its view instead of materializing a sequence.
pub(super) enum Many<'a> {
    Sequence(&'a [V]),
    Dense(&'a super::array::Dense),
}

impl<'a> Many<'a> {
    pub(super) fn admit(value: &'a V, shape: TraversalShape, span: Span) -> R<Self> {
        match (shape, value) {
            (TraversalShape::Sequence, V::Sequence(items)) => Ok(Self::Sequence(items)),
            (TraversalShape::Dense, V::Dense(array)) => Ok(Self::Dense(array)),
            (TraversalShape::Sequence, _) => {
                Err(invariant(span, "expected checked traversal sequence"))
            }
            _ => Err(invariant(span, "expected checked dense traversal source")),
        }
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Self::Sequence(items) => items.len(),
            Self::Dense(array) => array.len(),
        }
    }

    pub(super) fn get(&self, index: usize) -> Option<V> {
        match self {
            Self::Sequence(items) => items.get(index).cloned(),
            Self::Dense(array) => array.get(index),
        }
    }

    pub(super) fn rebuild(&self, cells: super::resources::SharedValues<V>, span: Span) -> R<V> {
        match self {
            Self::Sequence(_) => Ok(V::Sequence(cells)),
            Self::Dense(array) => array.rebuild_traversal(cells, span),
        }
    }
}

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
        TraversalShape::Sequence | TraversalShape::Dense | TraversalShape::Abstract(_) => Err(
            invariant(span, "expected a concrete single-payload traversal shape"),
        ),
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
