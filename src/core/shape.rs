//! Compact admitted input and result refinements. Shape slots are local to one saturated call.
use std::sync::Arc;

/// Private lowering target for rank-one, fixed-width array bindings.
pub(crate) const BIND_VECTOR: &str = "\0shape.bind-vector";
/// At least one cell and no more than the Vinculum pattern budget minus its root.
pub(crate) const VECTOR_BIND_WIDTH: std::ops::RangeInclusive<usize> = 1..=255;

pub(crate) const MAX_RANK: usize = 16;
pub(crate) const MAX_FRAMES: usize = 8;
pub(crate) const MAX_VARIABLES: usize = 64;
pub(crate) const MAX_WRAPPER_DEPTH: usize = 16;
pub(crate) const MAX_DIMENSION_DEPTH: usize = 16;
pub(crate) const MAX_DIMENSION_NODES: usize = 127;

/// Shared source/AST/HIR admission budget for a single computed extent.
pub(crate) struct DimensionBudget(usize);

impl DimensionBudget {
    pub(crate) fn new() -> Self {
        Self(MAX_DIMENSION_NODES)
    }

    pub(crate) fn admit(&mut self, depth: usize) -> bool {
        if depth >= MAX_DIMENSION_DEPTH || self.0 == 0 {
            return false;
        }
        self.0 -= 1;
        true
    }
}

pub(crate) fn dimension_limit_message() -> String {
    format!(
        "computed dimension exceeds the limit of {MAX_DIMENSION_DEPTH} levels or {MAX_DIMENSION_NODES} nodes"
    )
}

/// One finite, native-sized computation over input dimensions.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Operand {
    Exact(u64),
    Slot(usize),
    Computed(DimOp, Box<Operand>, Box<Operand>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Dimension {
    Exact(u64),
    Slot(usize),
    Computed(DimOp, Operand, Operand),
    Any,
}

impl Operand {
    /// Validate bounds and literal arithmetic before any executable use.
    /// The result distinguishes a static natural from a slot-dependent value.
    fn validate(&self, depth: usize, budget: &mut DimensionBudget) -> Result<Option<u64>, ()> {
        if !budget.admit(depth) {
            return Err(());
        }
        match self {
            Self::Exact(n) => usize::try_from(*n).map(|_| Some(*n)).map_err(|_| ()),
            Self::Slot(i) if *i < MAX_VARIABLES => Ok(None),
            Self::Slot(_) => Err(()),
            Self::Computed(op, a, b) => {
                let a = a.validate(depth + 1, budget)?;
                let b = b.validate(depth + 1, budget)?;
                constant(*op, a, b)
            }
        }
    }

    pub(crate) fn slots_guaranteed(&self, known: &[bool; MAX_VARIABLES]) -> bool {
        match self {
            Self::Exact(_) => true,
            Self::Slot(slot) => known.get(*slot).copied().unwrap_or(false),
            Self::Computed(_, a, b) => a.slots_guaranteed(known) && b.slots_guaranteed(known),
        }
    }

    pub(crate) fn evaluate<E>(
        &self,
        slot: &impl Fn(usize) -> Result<u64, E>,
        apply: &mut impl FnMut(DimOp, u64, u64) -> Result<u64, E>,
    ) -> Result<u64, E> {
        match self {
            Self::Exact(n) => Ok(*n),
            Self::Slot(i) => slot(*i),
            Self::Computed(op, a, b) => {
                let a = a.evaluate(slot, apply)?;
                let b = b.evaluate(slot, apply)?;
                apply(*op, a, b)
            }
        }
    }

    pub(crate) fn render(&self, name: &impl Fn(usize) -> String) -> String {
        match self {
            Self::Exact(n) => n.to_string(),
            Self::Slot(i) => name(*i),
            Self::Computed(op, a, b) => {
                format!("({} {} {})", op.spelling(), a.render(name), b.render(name))
            }
        }
    }
}

fn constant(op: DimOp, a: Option<u64>, b: Option<u64>) -> Result<Option<u64>, ()> {
    match (a, b) {
        (Some(a), Some(b)) => op.evaluate(a, b).map(Some).ok_or(()),
        _ => Ok(None),
    }
}

impl Dimension {
    pub(crate) fn valid_computation(op: DimOp, a: &Operand, b: &Operand) -> bool {
        let mut budget = DimensionBudget::new();
        budget.admit(0); // the outer operator
        let (Ok(a), Ok(b)) = (a.validate(1, &mut budget), b.validate(1, &mut budget)) else {
            return false;
        };
        constant(op, a, b).is_ok()
    }
}

/// Frame IDs are lexical slots local to one callable, not type variables.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FrameId(pub(crate) usize);

/// An explicit relation can bind one fresh result frame at saturation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct BroadcastFrame {
    pub(crate) left: FrameId,
    pub(crate) right: FrameId,
    pub(crate) output: FrameId,
}

impl BroadcastFrame {
    pub(crate) fn derive_slot(self, known: &mut [bool; MAX_FRAMES]) -> bool {
        let [FrameId(left), FrameId(right), FrameId(output)] = [self.left, self.right, self.output];
        if left == right
            || !known.get(left).copied().unwrap_or(false)
            || !known.get(right).copied().unwrap_or(false)
        {
            return false;
        }
        let Some(slot) = known.get_mut(output) else {
            return false;
        };
        if *slot {
            return false;
        }
        *slot = true;
        true
    }
}

/// A contract follows only value constructors. Optional absence has no
/// array to check; a Result checks only the branch it actually contains.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Refinement {
    Array(Box<[Dimension]>),
    FramedArray(FrameId, Box<[Dimension]>),
    Optional(Box<Refinement>),
    Result {
        success: Option<Box<Refinement>>,
        failure: Option<Box<Refinement>>,
    },
}

impl Refinement {
    pub(crate) fn framed(&self) -> bool {
        match self {
            Self::FramedArray(..) => true,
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
        match self {
            Self::Array(dims) | Self::FramedArray(_, dims) => dims.iter().all(|d| match d {
                Dimension::Slot(i) => has(*i),
                Dimension::Computed(_, left, right) => {
                    left.slots_guaranteed(known) && right.slots_guaranteed(known)
                }
                _ => true,
            }),
            Self::Optional(inner) => inner.slots_guaranteed(known),
            Self::Result { success, failure } => [success, failure]
                .into_iter()
                .flatten()
                .all(|r| r.slots_guaranteed(known)),
        }
    }

    pub(crate) fn uses_frame(&self, frame: FrameId) -> bool {
        match self {
            Self::FramedArray(id, _) => *id == frame,
            Self::Array(_) => false,
            Self::Optional(inner) => inner.uses_frame(frame),
            Self::Result { success, failure } => [success, failure]
                .into_iter()
                .flatten()
                .any(|r| r.uses_frame(frame)),
        }
    }

    pub(crate) fn frames_guaranteed(&self, known: &[bool; MAX_FRAMES]) -> bool {
        match self {
            Self::FramedArray(FrameId(i), _) => known.get(*i).copied().unwrap_or(false),
            Self::Array(_) => true,
            Self::Optional(inner) => inner.frames_guaranteed(known),
            Self::Result { success, failure } => [success, failure]
                .into_iter()
                .flatten()
                .all(|r| r.frames_guaranteed(known)),
        }
    }

    pub(crate) fn computed(&self) -> bool {
        match self {
            Self::Array(dims) | Self::FramedArray(_, dims) => {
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
    pub(crate) broadcast: Option<BroadcastFrame>,
    pub(crate) inputs: Vec<Option<Refinement>>,
    pub(crate) output: Option<Refinement>,
}

pub(crate) type Contract = Arc<CallableShape>;

/// Frame bindings are unconditional only at direct input positions.
pub(crate) fn unconditional_frames(inputs: &[Option<Refinement>]) -> [bool; MAX_FRAMES] {
    let mut known = [false; MAX_FRAMES];
    for input in inputs.iter().flatten() {
        if let Refinement::FramedArray(FrameId(i), _) = input {
            if let Some(slot) = known.get_mut(*i) {
                *slot = true;
            }
        }
    }
    known
}

/// Slots guaranteed to bind even when all optional/inactive branches are absent.
pub(crate) fn unconditional_slots(inputs: &[Option<Refinement>]) -> [bool; MAX_VARIABLES] {
    let mut known = [false; MAX_VARIABLES];
    for input in inputs.iter().flatten() {
        if let Refinement::Array(dims) | Refinement::FramedArray(_, dims) = input {
            for dimension in dims {
                if let Dimension::Slot(slot) = dimension {
                    if let Some(found) = known.get_mut(*slot) {
                        *found = true;
                    }
                }
            }
        }
    }
    known
}
