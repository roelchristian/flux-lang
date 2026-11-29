//! Admission of checked array dimensions at saturated calls and their returns.
use super::Eval;
use crate::{
    core::shape::{Contract, Dimension, Operand, Refinement, MAX_VARIABLES},
    hir::Span,
    hir_eval::{error, invariant, resources, R, V},
};

type Bindings = [Option<u64>; MAX_VARIABLES];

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
        let mut bindings = [None; MAX_VARIABLES];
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
        slots: &mut Bindings,
        site: Site,
        span: Span,
    ) -> R<()> {
        let (dims, array) = loop {
            match (input, value) {
                (Refinement::Array(dims), V::Dense(array)) => break (dims, array),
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
        if shape.len() != dims.len() {
            return Err(error(
                span,
                format!(
                    "array {} rank mismatch: expected {}, got {}",
                    site.label(),
                    dims.len(),
                    shape.len(),
                ),
            ));
        }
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
                            axis + 1,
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
                        axis + 1,
                        expected,
                        actual,
                    ),
                ));
            }
        }
        Ok(())
    }
}
