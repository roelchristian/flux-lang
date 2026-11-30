//! Abstract shape evidence and conservative assertions about normal values.
use crate::{
    core::shape::{
        DimOp, Dimension, FrameId, Operand, Refinement, MAX_DIMENSION_DEPTH, MAX_DIMENSION_NODES,
        MAX_FRAMES, MAX_RANK, MAX_VARIABLES, MAX_WRAPPER_DEPTH,
    },
    hir::CoreOp,
    resolve::SymbolId,
};
use std::rc::Rc;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Extent {
    Symbol(SymbolId, usize),
    Computed(DimOp, Rc<Extent>, Rc<Extent>, usize, usize),
    Exact(u64),
    Unknown,
}

impl Extent {
    /// Normal facts may ignore the order of commutative operands and
    /// combine trailing constants. This never rewrites the authored
    /// runtime guard and only reasons about successfully produced values.
    pub(super) fn compute(op: DimOp, mut left: Self, mut right: Self) -> Self {
        if left == Self::Unknown || right == Self::Unknown {
            return Self::Unknown;
        }
        if let (Self::Exact(a), Self::Exact(b)) = (&left, &right) {
            return op.evaluate(*a, *b).map_or(Self::Unknown, Self::Exact);
        }
        if left > right {
            std::mem::swap(&mut left, &mut right);
        }
        if matches!(
            (op, &right),
            (DimOp::Add, Self::Exact(0)) | (DimOp::Multiply, Self::Exact(1))
        ) {
            return left;
        }
        if let (Self::Computed(inner, a, b, ..), Self::Exact(c)) = (&left, &right) {
            if let (true, Self::Exact(b)) = (*inner == op, b.as_ref()) {
                if let Some(total) = op.evaluate(*b, *c) {
                    return Self::compute(op, (**a).clone(), Self::Exact(total));
                }
            }
        }
        let (left_nodes, left_depth) = left.complexity();
        let (right_nodes, right_depth) = right.complexity();
        let nodes = 1 + left_nodes + right_nodes;
        let depth = 1 + left_depth.max(right_depth);
        if nodes > MAX_DIMENSION_NODES || depth > MAX_DIMENSION_DEPTH {
            return Self::Unknown;
        }
        Self::Computed(op, Rc::new(left), Rc::new(right), nodes, depth)
    }

    fn complexity(&self) -> (usize, usize) {
        match self {
            Self::Computed(_, _, _, nodes, depth) => (*nodes, *depth),
            _ => (1, 1),
        }
    }

    fn substitute(operand: &Operand, bind: &impl Fn(usize) -> Self) -> Self {
        match operand {
            Operand::Exact(n) => Self::Exact(*n),
            Operand::Slot(i) => bind(*i),
            Operand::Computed(op, a, b) => {
                Self::compute(*op, Self::substitute(a, bind), Self::substitute(b, bind))
            }
        }
    }
}
pub(super) type Shape = Vec<Extent>;

pub(super) type Frames = [Option<Shape>; MAX_FRAMES];
pub(super) const NO_FRAMES: Frames = [const { None }; MAX_FRAMES];

/// Facts describe only normal values. A typed failure is an ordinary Result
/// value, whereas Impossible identifies an unreachable constructor payload.
#[derive(Clone, Default)]
pub(super) enum Fact {
    #[default]
    Unknown,
    Impossible,
    Array(Shape),
    Natural(u64),
    NaturalList(Vec<u64>),
    Optional {
        absent: bool,
        present: Rc<Fact>,
    },
    Result {
        success: Rc<Fact>,
        failure: Rc<Fact>,
    },
    Function(Rc<Callable>),
}

pub(super) enum Callable {
    Named(SymbolId, Vec<Fact>),
    Core(CoreOp, Vec<Fact>),
    Axis(Rc<AxisTemplate>, Vec<Fact>),
    Compose {
        outer: Rc<Callable>,
        inner: Rc<Callable>,
        steps: usize,
    },
    Rank(usize),
}

/// A single known kernel call in a named or anonymous callable body.
/// Its configured axis/rank is literal; only data parameters carry shape facts.
pub(super) struct AxisTemplate {
    pub(super) op: CoreOp,
    pub(super) arity: usize,
    pub(super) configuration: Fact,
    pub(super) operand_count: usize,
    pub(super) sources: Vec<(usize, usize)>,
}

impl Callable {
    pub(super) fn steps(&self) -> usize {
        match self {
            Self::Compose { steps, .. } => *steps,
            _ => 1,
        }
    }
}

impl Fact {
    pub(super) fn optional(absent: bool, present: Self) -> Self {
        Self::Optional {
            absent,
            present: Rc::new(present),
        }
    }

    pub(super) fn result(success: Self, failure: Self) -> Self {
        Self::Result {
            success: Rc::new(success),
            failure: Rc::new(failure),
        }
    }

    pub(super) fn array(&self) -> Option<&Shape> {
        match self {
            Self::Array(dims) => Some(dims),
            _ => None,
        }
    }

    pub(super) fn show(&self) -> String {
        match self {
            Self::Array(dims) => show(dims.iter().map(show_extent)),
            Self::Optional { present, .. } => format!("?({})", present.show()),
            Self::Result { success, failure } => {
                format!("({})^({})", success.show(), failure.show())
            }
            Self::Impossible => "no value".into(),
            _ => "dynamic shape".into(),
        }
    }

    pub(super) fn join(self, other: Self, depth: usize) -> Self {
        if depth > MAX_WRAPPER_DEPTH {
            return Self::Unknown;
        }
        match (self, other) {
            (Self::Impossible, fact) | (fact, Self::Impossible) => fact,
            (Self::Array(mut shape), Self::Array(next)) if shape.len() == next.len() => {
                for (known, alternative) in shape.iter_mut().zip(next) {
                    if *known != alternative {
                        *known = Extent::Unknown;
                    }
                }
                Self::Array(shape)
            }
            (
                Self::Optional { absent, present },
                Self::Optional {
                    absent: alt_absent,
                    present: alt_present,
                },
            ) => Self::optional(
                absent || alt_absent,
                (*present).clone().join((*alt_present).clone(), depth + 1),
            ),
            (
                Self::Result { success, failure },
                Self::Result {
                    success: alt_success,
                    failure: alt_failure,
                },
            ) => Self::result(
                (*success).clone().join((*alt_success).clone(), depth + 1),
                (*failure).clone().join((*alt_failure).clone(), depth + 1),
            ),
            (Self::Function(f), Self::Function(g)) if Rc::ptr_eq(&f, &g) => Self::Function(f),
            _ => Self::Unknown,
        }
    }
}

pub(super) fn fact(
    refinement: Option<&Refinement>,
    bind: &impl Fn(usize) -> Extent,
    frames: &Frames,
) -> Fact {
    match refinement {
        None => Fact::Unknown,
        Some(shape @ (Refinement::Array(dims) | Refinement::FramedArray(_, dims))) => {
            let frame = if let Refinement::FramedArray(FrameId(id), _) = shape {
                let Some(frame) = frames[*id].as_deref() else {
                    return Fact::Unknown;
                };
                frame
            } else {
                &[]
            };
            if frame.len() + dims.len() > MAX_RANK {
                return Fact::Unknown;
            }
            Fact::Array(
                frame
                    .iter()
                    .cloned()
                    .chain(dims.iter().map(|dim| match dim {
                        Dimension::Exact(n) => Extent::Exact(*n),
                        Dimension::Slot(i) => bind(*i),
                        Dimension::Computed(op, left, right) => Extent::compute(
                            *op,
                            Extent::substitute(left, bind),
                            Extent::substitute(right, bind),
                        ),
                        Dimension::Any => Extent::Unknown,
                    }))
                    .collect(),
            )
        }
        Some(Refinement::Optional(inner)) => Fact::optional(true, fact(Some(inner), bind, frames)),
        Some(Refinement::Result { success, failure }) => Fact::result(
            fact(success.as_deref(), bind, frames),
            fact(failure.as_deref(), bind, frames),
        ),
    }
}

fn show(dims: impl IntoIterator<Item = impl std::fmt::Display>) -> String {
    let s = dims.into_iter().map(|d| d.to_string()).collect::<Vec<_>>();
    format!("[{}]", s.join(" "))
}

fn show_extent(e: &Extent) -> String {
    match e {
        Extent::Exact(n) => n.to_string(),
        Extent::Symbol(_, index) => format!("~dim{}", index + 1),
        Extent::Computed(op, left, right, ..) => {
            format!(
                "({} {} {})",
                op.spelling(),
                show_extent(left),
                show_extent(right)
            )
        }
        Extent::Unknown => "_".into(),
    }
}

pub(super) fn proves(required: &Fact, actual: &Fact) -> bool {
    match (required, actual) {
        (Fact::Unknown, _) | (_, Fact::Impossible) => true,
        (Fact::Array(want), Fact::Array(got)) => {
            want.len() == got.len()
                && want
                    .iter()
                    .zip(got)
                    .all(|(want, got)| *want == Extent::Unknown || want == got)
        }
        (Fact::Optional { present: want, .. }, Fact::Optional { present: got, .. }) => {
            proves(want, got)
        }
        (
            Fact::Result {
                success: want_ok,
                failure: want_err,
            },
            Fact::Result {
                success: got_ok,
                failure: got_err,
            },
        ) => proves(want_ok, got_ok) && proves(want_err, got_err),
        _ => false,
    }
}

/// Static contradictions cannot be deferred; lack of proof may be guarded.
pub(super) fn facts_conflict(required: &Fact, actual: &Fact) -> bool {
    match (required, actual) {
        (Fact::Array(want), Fact::Array(got)) => {
            want.len() != got.len() || want.iter().zip(got).any(|(a, b)| contradict(a, b))
        }
        (Fact::Optional { present: want, .. }, Fact::Optional { present: got, .. }) => {
            facts_conflict(want, got)
        }
        (
            Fact::Result {
                success: want_ok,
                failure: want_err,
            },
            Fact::Result {
                success: got_ok,
                failure: got_err,
            },
        ) => facts_conflict(want_ok, got_ok) || facts_conflict(want_err, got_err),
        _ => false,
    }
}

pub(super) fn core_fact(op: CoreOp, facts: &[Fact]) -> Fact {
    match (op, facts) {
        (CoreOp::Absent, []) => Fact::optional(true, Fact::Impossible),
        (CoreOp::Present, [value]) => Fact::optional(false, value.clone()),
        (CoreOp::ResultSuccess, [value]) => Fact::result(value.clone(), Fact::Impossible),
        (CoreOp::ResultFailure, [value]) => Fact::result(Fact::Impossible, value.clone()),
        (CoreOp::Unwrap, [Fact::Optional { present, .. }]) => (**present).clone(),
        (CoreOp::Default, [fallback, Fact::Optional { absent, present }]) => {
            if *absent {
                (**present).clone().join(fallback.clone(), 0)
            } else {
                (**present).clone()
            }
        }
        (CoreOp::LinSolve, [_, Fact::Array(rhs)]) if matches!(rhs.len(), 1 | 2) => {
            // Both exact and approximate solver kernels return the RHS
            // shape on success. Errors (shape or singularity) remain data.
            Fact::result(Fact::Array(rhs.clone()), Fact::Unknown)
        }
        (CoreOp::Transpose, [Fact::Array(dims)]) => {
            Fact::Array(dims.iter().rev().cloned().collect())
        }
        _ => Fact::Unknown,
    }
}

pub(super) fn match_argument(
    expected: &Refinement,
    got: &Fact,
    bindings: &mut [Extent; MAX_VARIABLES],
    frames: &mut Frames,
) -> Result<(), String> {
    let (expected, got) = match (expected, got) {
        (Refinement::Array(expected), Fact::Array(got)) => (expected, got.as_slice()),
        (Refinement::FramedArray(FrameId(id), expected), Fact::Array(got)) => {
            let frame_rank = got.len().checked_sub(expected.len()).ok_or_else(|| {
                format!(
                    "array argument needs at least {} trailing axes, got rank {}",
                    expected.len(),
                    got.len()
                )
            })?;
            let (leading, trailing) = got.split_at(frame_rank);
            let frame = &mut frames[*id];
            if let Some(bound) = frame {
                if leading.len() != bound.len() {
                    return Err(format!(
                        "array argument frame rank mismatch: expected {}, got {}",
                        bound.len(),
                        leading.len()
                    ));
                }
                for (axis, (slot, dim)) in bound.iter_mut().zip(leading).enumerate() {
                    if contradict(slot, dim) {
                        return Err(format!(
                            "array argument frame axis {} dimension mismatch: expected {}, got {}",
                            axis + 1,
                            show_extent(slot),
                            show_extent(dim)
                        ));
                    }
                    if *slot == Extent::Unknown || matches!(dim, Extent::Exact(_)) {
                        *slot = dim.clone();
                    }
                }
            } else {
                *frame = Some(leading.to_vec());
            }
            (expected, trailing)
        }
        // A slot from a nested input can be learned only when its branch
        // is guaranteed active. An absent/inactive branch supplies no slot.
        (
            Refinement::Optional(inner),
            Fact::Optional {
                absent: false,
                present,
            },
        ) => {
            return match_argument(inner, present, bindings, frames);
        }
        (
            Refinement::Result { success, failure },
            Fact::Result {
                success: ok,
                failure: err,
            },
        ) => {
            if let Some(inner) = success.as_deref() {
                if matches!(err.as_ref(), Fact::Impossible) {
                    match_argument(inner, ok, bindings, frames)?;
                }
            }
            if let Some(inner) = failure.as_deref() {
                if matches!(ok.as_ref(), Fact::Impossible) {
                    match_argument(inner, err, bindings, frames)?;
                }
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    if expected.len() != got.len() {
        return Err(format!(
            "array argument rank mismatch: expected {}, got {}",
            expected.len(),
            got.len()
        ));
    }
    for (expected, actual) in expected.iter().zip(got) {
        let required = match expected {
            Dimension::Exact(n) => Extent::Exact(*n),
            Dimension::Slot(i) => {
                let bound = &mut bindings[*i];
                let previous = bound.clone();
                if *bound == Extent::Unknown
                    || matches!((&*bound, actual), (Extent::Symbol(..), Extent::Exact(_)))
                {
                    *bound = actual.clone();
                }
                previous
            }
            Dimension::Any | Dimension::Computed(..) => Extent::Unknown,
        };
        if contradict(&required, actual) {
            return Err(format!(
                "array argument dimension mismatch: expected {}, got {}",
                show_extent(&required),
                show_extent(actual)
            ));
        }
    }
    Ok(())
}

pub(super) fn frame_shape(shape: &[Extent], rank: usize) -> Option<Shape> {
    Some(shape[..shape.len().checked_sub(rank)?].to_vec())
}

pub(super) fn contradict(a: &Extent, b: &Extent) -> bool {
    matches!((a, b), (Extent::Exact(x), Extent::Exact(y)) if x != y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extent_proofs_normalize_bounded_commutativity_and_trailing_constants() {
        let n = Extent::Symbol(SymbolId(1), 0);
        let m = Extent::Symbol(SymbolId(1), 1);
        let compute = Extent::compute;
        assert_eq!(
            compute(DimOp::Add, n.clone(), m.clone()),
            compute(DimOp::Add, m, n.clone())
        );
        assert_eq!(
            compute(
                DimOp::Add,
                compute(DimOp::Add, n.clone(), Extent::Exact(1)),
                Extent::Exact(1),
            ),
            compute(DimOp::Add, Extent::Exact(2), n.clone())
        );
        let mut tree = n;
        for _ in 0..6 {
            tree = compute(DimOp::Add, tree.clone(), tree);
        }
        assert_eq!(tree.complexity().0, MAX_DIMENSION_NODES);
        assert_eq!(compute(DimOp::Add, tree.clone(), tree), Extent::Unknown);
    }
}
