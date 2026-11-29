//! Admission of checked array dimensions at saturated calls and their returns.
use super::Eval;
use crate::{
    core::shape::{Contract, Dimension, Operand, Refinement, MAX_RANK, MAX_VARIABLES},
    hir::Span,
    hir_eval::{error, invariant, resources, R, V},
};

struct Bindings {
    dimensions: [Option<u64>; MAX_VARIABLES],
    frame: Option<ObservedFrame>,
}

struct ObservedFrame {
    extents: [usize; MAX_RANK],
    rank: usize,
}

impl ObservedFrame {
    fn new(leading: &[usize]) -> Self {
        let mut extents = [0; MAX_RANK];
        extents[..leading.len()].copy_from_slice(leading);
        Self {
            extents,
            rank: leading.len(),
        }
    }

    fn shape(&self) -> &[usize] {
        &self.extents[..self.rank]
    }
}

#[derive(Clone, Copy)]
enum Site {
    Argument(usize),
    Result,
}

impl Site {
    fn label(self) -> String {
        match self {
            Self::Argument(index) => format!("argument {}", index + 1),
            Self::Result => "result".into(),
        }
    }
}

pub(super) struct ReturnShape {
    contract: Contract,
    bindings: Bindings,
    pub(super) span: Span,
    _memory: resources::MemoryReservation,
}

impl Eval<'_> {
    pub(super) fn shape_call(
        &mut self,
        contract: Contract,
        values: &[V],
        span: Span,
    ) -> R<Option<Box<ReturnShape>>> {
        let mut bindings = Bindings {
            dimensions: [None; MAX_VARIABLES],
            frame: None,
        };
        for (index, (shape, value)) in contract.inputs.iter().zip(values).enumerate() {
            if let Some(shape) = shape {
                self.check_shape(shape, value, &mut bindings, Site::Argument(index), span)?;
            }
        }
        if contract.output.is_none() {
            return Ok(None);
        }
        let memory = resources::reserve_for::<ReturnShape>(1).map_err(|why| error(span, why))?;
        Ok(Some(Box::new(ReturnShape {
            contract,
            bindings,
            span,
            _memory: memory,
        })))
    }

    pub(super) fn check_shape_return(&mut self, guard: &mut ReturnShape, value: &V) -> R<()> {
        let shape = guard
            .contract
            .output
            .as_ref()
            .expect("checked result guard");
        self.check_shape(shape, value, &mut guard.bindings, Site::Result, guard.span)
    }

    fn check_shape(
        &mut self,
        mut input: &Refinement,
        mut value: &V,
        bindings: &mut Bindings,
        site: Site,
        span: Span,
    ) -> R<()> {
        let (dims, array, framed) = loop {
            match (input, value) {
                (Refinement::Array(dims), V::Dense(array)) => break (dims, array, false),
                (Refinement::FramedArray(dims), V::Dense(array)) => break (dims, array, true),
                (Refinement::Optional(inner), V::Optional(Some(payload))) => {
                    self.charge_work(1, span)?;
                    input = inner;
                    value = payload;
                }
                (Refinement::Optional(_), V::Optional(None)) => {
                    self.charge_work(1, span)?;
                    return Ok(());
                }
                (Refinement::Result { success, failure }, V::Outcome(outcome)) => {
                    self.charge_work(1, span)?;
                    let (next, payload) = match outcome {
                        Ok(value) => (success, value.as_ref()),
                        Err(failure_value) => (failure, failure_value.payload.as_ref()),
                    };
                    let Some(next) = next else { return Ok(()) };
                    input = next;
                    value = payload;
                }
                _ => {
                    return Err(invariant(
                        span,
                        format!(
                            "checked shaped {} does not match its value contract",
                            site.label()
                        ),
                    ))
                }
            }
        };
        self.charge_work(dims.len() + 1, span)?;
        let shape = array.shape();
        let (axis_offset, shape) = if framed {
            let frame_rank = shape.len().checked_sub(dims.len()).ok_or_else(|| {
                error(
                    span,
                    format!(
                        "array {} needs at least {} trailing axes, got rank {}",
                        site.label(),
                        dims.len(),
                        shape.len()
                    ),
                )
            })?;
            let (leading, trailing) = shape.split_at(frame_rank);
            self.charge_work(leading.len(), span)?;
            if let Some(bound) = &bindings.frame {
                if bound.rank != leading.len() {
                    return Err(error(
                        span,
                        format!(
                            "array {} frame rank mismatch: expected {}, got {}",
                            site.label(),
                            bound.rank,
                            leading.len()
                        ),
                    ));
                }
                for (axis, (&expected, &actual)) in bound.shape().iter().zip(leading).enumerate() {
                    if expected != actual {
                        return Err(error(
                            span,
                            format!(
                                "array {} frame axis {} dimension mismatch: expected {}, got {}",
                                site.label(),
                                axis + 1,
                                expected,
                                actual
                            ),
                        ));
                    }
                }
            } else if matches!(site, Site::Argument(_)) {
                bindings.frame = Some(ObservedFrame::new(leading));
            } else {
                return Err(invariant(span, "checked result frame was not bound"));
            }
            (frame_rank, trailing)
        } else if shape.len() != dims.len() {
            return Err(error(
                span,
                format!(
                    "array {} rank mismatch: expected {}, got {}",
                    site.label(),
                    dims.len(),
                    shape.len(),
                ),
            ));
        } else {
            (0, shape)
        };
        let slots = &mut bindings.dimensions;
        for (axis, (&want, &actual)) in dims.iter().zip(shape).enumerate() {
            let actual = actual as u64;
            let missing = || invariant(span, "checked result dimension slot was not bound");
            let expected = match want {
                Dimension::Any => continue,
                Dimension::Exact(n) => n,
                Dimension::Slot(j) => match site {
                    Site::Argument(_) => *slots[j].get_or_insert(actual),
                    Site::Result => slots[j].ok_or_else(missing)?,
                },
                Dimension::Computed(op, left, right) => {
                    self.charge_work(1, span)?;
                    let operand = |term| match term {
                        Operand::Exact(n) => Ok(n),
                        Operand::Slot(i) => slots[i].ok_or_else(missing),
                    };
                    op.evaluate(operand(left)?, operand(right)?)
                        .ok_or_else(|| {
                            error(
                                span,
                                format!(
                            "array result axis {} computed dimension overflows native array size",
                            axis + axis_offset + 1,
                        ),
                            )
                        })?
                }
            };
            if expected != actual {
                return Err(error(
                    span,
                    format!(
                        "array {} axis {} dimension mismatch: expected {}, got {}",
                        site.label(),
                        axis + axis_offset + 1,
                        expected,
                        actual,
                    ),
                ));
            }
        }
        Ok(())
    }
}
