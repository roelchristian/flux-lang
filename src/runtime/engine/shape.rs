//! Admission of checked array dimensions at saturated calls and their returns.
use super::Eval;
use crate::{
    core::shape::{DimOp, Dimension, FrameId, Refinement, MAX_FRAMES, MAX_RANK, MAX_VARIABLES},
    hir::{CallableDescriptor, Span},
    hir_eval::{array::broadcast_shape, error, invariant, resources, R, V},
};
use std::rc::Rc;

struct Bindings {
    dimensions: [Option<u64>; MAX_VARIABLES],
    first_frame: Option<ObservedFrame>,
    additional_frames: Option<AdditionalFrames>,
}

// Keep the common single-frame guard inline. Calls with additional frame
// slots allocate their bounded backing storage only when a slot is bound.
struct AdditionalFrames {
    entries: Box<[Option<ObservedFrame>]>,
    _memory: resources::MemoryReservation,
}

impl Bindings {
    fn frame(&self, FrameId(index): FrameId) -> Option<&ObservedFrame> {
        if index == 0 {
            self.first_frame.as_ref()
        } else {
            self.additional_frames.as_ref()?.entries[index - 1].as_ref()
        }
    }

    fn bind_frame(&mut self, FrameId(index): FrameId, leading: &[usize], span: Span) -> R<()> {
        let shape = ObservedFrame::new(leading);
        if index == 0 {
            self.first_frame = Some(shape);
        } else {
            if self.additional_frames.is_none() {
                let count = MAX_FRAMES - 1;
                let memory = resources::reserve_for::<Option<ObservedFrame>>(count)
                    .map_err(|why| error(span, why))?;
                let mut entries = Vec::with_capacity(count);
                entries.resize_with(count, || None);
                self.additional_frames = Some(AdditionalFrames {
                    entries: entries.into_boxed_slice(),
                    _memory: memory,
                });
            }
            self.additional_frames.as_mut().expect("allocated").entries[index - 1] = Some(shape);
        }
        Ok(())
    }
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
    descriptor: Rc<CallableDescriptor>,
    bindings: Bindings,
    pub(super) span: Span,
    _memory: resources::MemoryReservation,
}

impl Eval<'_> {
    pub(super) fn shape_call(
        &mut self,
        descriptor: &Rc<CallableDescriptor>,
        values: &[V],
        span: Span,
    ) -> R<Option<Box<ReturnShape>>> {
        let Some(contract) = &descriptor.shape_contract else {
            return Ok(None);
        };
        if self.backend == crate::ExecutionBackend::Vm
            && (contract.broadcast.is_some()
                || contract
                    .inputs
                    .iter()
                    .zip(values)
                    .any(|(shape, _)| shape.is_some()))
        {
            self.record(super::measure::Event::VmInputShapeGuard);
        }
        let mut bindings = Bindings {
            dimensions: [None; MAX_VARIABLES],
            first_frame: None,
            additional_frames: None,
        };
        for (index, (shape, value)) in contract.inputs.iter().zip(values).enumerate() {
            if let Some(shape) = shape {
                self.check_shape(shape, value, &mut bindings, Site::Argument(index), span)?;
            }
        }
        if let Some(relation) = contract.broadcast {
            let invalid = || invariant(span, "checked broadcast source frame was not bound");
            let left = bindings.frame(relation.left).ok_or_else(invalid)?;
            let right = bindings.frame(relation.right).ok_or_else(invalid)?;
            self.charge_work(1 + left.rank.max(right.rank), span)?;
            let mut extents = [0; MAX_RANK];
            let rank = broadcast_shape(left.shape(), right.shape(), &mut extents)
                .map_err(|why| error(span, why))?;
            bindings.bind_frame(relation.output, &extents[..rank], span)?;
        }
        if contract.output.is_none() {
            return Ok(None);
        }
        let memory = resources::reserve_for::<ReturnShape>(1).map_err(|why| error(span, why))?;
        Ok(Some(Box::new(ReturnShape {
            descriptor: descriptor.clone(),
            bindings,
            span,
            _memory: memory,
        })))
    }

    pub(super) fn check_shape_return(&mut self, guard: &mut ReturnShape, value: &V) -> R<()> {
        let shape = guard
            .descriptor
            .shape_contract
            .as_ref()
            .and_then(|contract| contract.output.as_ref())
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
                (Refinement::Array(dims), V::Dense(array)) => break (dims, array, None),
                (Refinement::FramedArray(frame, dims), V::Dense(array)) => {
                    break (dims, array, Some(*frame))
                }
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
        let (axis_offset, shape) = if let Some(frame) = framed {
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
            if let Some(bound) = bindings.frame(frame) {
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
                bindings.bind_frame(frame, leading, span)?;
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
        for (axis, (want, &actual)) in dims.iter().zip(shape).enumerate() {
            let actual = actual as u64;
            let missing = || invariant(span, "checked result dimension slot was not bound");
            let expected = match want {
                Dimension::Any => continue,
                Dimension::Exact(n) => *n,
                Dimension::Slot(j) => match site {
                    Site::Argument(_) => *slots[*j].get_or_insert(actual),
                    Site::Result => slots[*j].ok_or_else(missing)?,
                },
                Dimension::Computed(op, left, right) => {
                    let slot = |i: usize| slots[i].ok_or_else(missing);
                    let mut apply = |op: DimOp, a, b| {
                        self.charge_work(1, span)?;
                        op.evaluate(a, b).ok_or_else(|| {
                            error(
                                span,
                                format!(
                                    "array result axis {} computed dimension overflows native array size",
                                    axis + axis_offset + 1,
                                ),
                            )
                        })
                    };
                    let left = left.evaluate(&slot, &mut apply)?;
                    let right = right.evaluate(&slot, &mut apply)?;
                    apply(*op, left, right)?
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
