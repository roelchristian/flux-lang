//! Compact admitted input and result refinements. Shape slots are local to one saturated call.
use std::sync::Arc;

pub(crate) const MAX_RANK: usize = 16;
pub(crate) const MAX_VARIABLES: usize = 64;
pub(crate) const MAX_WRAPPER_DEPTH: usize = 16;

/// One finite, native-sized computation over input dimensions.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum DimOp {
    Add,
    Multiply,
}

impl DimOp {
    pub(crate) fn spelling(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Multiply => "*",
        }
    }

    pub(crate) fn evaluate(self, a: u64, b: u64) -> Option<u64> {
        let (a, b) = (usize::try_from(a).ok()?, usize::try_from(b).ok()?);
        match self {
            Self::Add => a.checked_add(b),
            Self::Multiply => a.checked_mul(b),
        }
        .map(|n| n as u64)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Operand {
    Exact(u64),
    Slot(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Dimension {
    Exact(u64),
    Slot(usize),
    Computed(DimOp, Operand, Operand),
    Any,
}

/// A contract follows only value constructors. Optional absence has no
/// array to check; a Result checks only the branch it actually contains.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Refinement {
    Array(Box<[Dimension]>),
    FramedArray(Box<[Dimension]>),
    Optional(Box<Refinement>),
    Result {
        success: Option<Box<Refinement>>,
        failure: Option<Box<Refinement>>,
    },
}

impl Refinement {
    pub(crate) fn framed(&self) -> bool {
        match self {
            Self::FramedArray(_) => true,
            Self::Array(_) => false,
            Self::Optional(inner) => inner.framed(),
            Self::Result { success, failure } => {
                [success, failure].into_iter().flatten().any(|r| r.framed())
            }
        }
    }

    pub(crate) fn requires_return_check(&self) -> bool {
        self.computed() || self.framed()
    }

    pub(crate) fn slots_guaranteed(&self, known: &[bool; MAX_VARIABLES]) -> bool {
        let has = |slot: usize| known.get(slot).copied().unwrap_or(false);
        let valid = |operand| match operand {
            Operand::Exact(_) => true,
            Operand::Slot(slot) => has(slot),
        };
        match self {
            Self::Array(dims) | Self::FramedArray(dims) => dims.iter().all(|d| match *d {
                Dimension::Slot(i) => has(i),
                Dimension::Computed(_, left, right) => valid(left) && valid(right),
                _ => true,
            }),
            Self::Optional(inner) => inner.slots_guaranteed(known),
            Self::Result { success, failure } => [success, failure]
                .into_iter()
                .flatten()
                .all(|r| r.slots_guaranteed(known)),
        }
    }

    pub(crate) fn computed(&self) -> bool {
        match self {
            Self::Array(dims) | Self::FramedArray(dims) => {
                dims.iter().any(|d| matches!(d, Dimension::Computed(..)))
            }
            Self::Optional(inner) => inner.computed(),
            Self::Result { success, failure } => [success, failure]
                .into_iter()
                .flatten()
                .any(|r| r.computed()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CallableShape {
    pub(crate) inputs: Vec<Option<Refinement>>,
    pub(crate) output: Option<Refinement>,
}

pub(crate) type Contract = Arc<CallableShape>;

/// Slots guaranteed to bind even when all optional/inactive branches are absent.
pub(crate) fn unconditional_slots(inputs: &[Option<Refinement>]) -> [bool; MAX_VARIABLES] {
    let mut known = [false; MAX_VARIABLES];
    for input in inputs.iter().flatten() {
        if let Refinement::Array(dims) | Refinement::FramedArray(dims) = input {
            for &dimension in dims {
                if let Dimension::Slot(slot) = dimension {
                    if let Some(found) = known.get_mut(slot) {
                        *found = true;
                    }
                }
            }
        }
    }
    known
}
