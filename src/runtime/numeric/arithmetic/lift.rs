//! Apply a scalar kernel using the lift shape already selected in HIR.
use super::NumericResult;
use crate::{
    hir::LiftMode,
    hir_eval::{array, as_seq, cancellation::Periodic, resources::SharedValues, V},
};

pub(in crate::hir_eval) fn lift(
    a: V,
    b: V,
    mode: Option<LiftMode>,
    f: &impl Fn(V, V) -> NumericResult<V>,
) -> NumericResult<V> {
    // Indirect callable references are not specialized yet. Direct calls carry
    // an explicit static mode and never use these value tags for selection.
    let mode = mode.ok_or("direct or indirect call lacks checked lifting shape")?;
    let check = Periodic::new();
    let cell = |x, y| {
        check.step()?;
        f(x, y)
    };
    Ok(match mode {
        LiftMode::Scalar => f(a, b)?,
        LiftMode::LeftSequence => {
            let xs = as_seq(&a)?;
            V::Sequence(SharedValues::try_build(
                xs.len(),
                xs.iter().cloned().map(|x| cell(x, b.clone())),
                |why| why,
            )?)
        }
        LiftMode::RightSequence => {
            let xs = as_seq(&b)?;
            V::Sequence(SharedValues::try_build(
                xs.len(),
                xs.iter().cloned().map(|x| cell(a.clone(), x)),
                |why| why,
            )?)
        }
        LiftMode::LeftArray | LiftMode::RightArray | LiftMode::ArrayPair => {
            array::lift_binary(a, b, mode, &cell)?
        }
        LiftMode::Pairwise => {
            let (a, b) = (as_seq(&a)?, as_seq(&b)?);
            if a.len() != b.len() {
                return Err("shape mismatch: sequence lengths differ");
            }
            V::Sequence(SharedValues::try_build(
                a.len(),
                a.iter()
                    .cloned()
                    .zip(b.iter().cloned())
                    .map(|(x, y)| cell(x, y)),
                |why| why,
            )?)
        }
    })
}

pub(in crate::hir_eval) fn lift_one(
    a: V,
    mode: Option<LiftMode>,
    f: &impl Fn(V) -> NumericResult<V>,
) -> NumericResult<V> {
    let mode = mode.ok_or("direct or indirect call lacks checked lifting shape")?;
    let check = Periodic::new();
    let cell = |x| {
        check.step()?;
        f(x)
    };
    match mode {
        LiftMode::Scalar => f(a),
        LiftMode::LeftSequence => {
            let xs = as_seq(&a)?;
            SharedValues::try_build(xs.len(), xs.iter().cloned().map(&cell), |why| why)
                .map(V::Sequence)
        }
        LiftMode::LeftArray => array::lift_unary(a, &cell),
        _ => Err("invalid unary lifting mode in typed HIR"),
    }
}
