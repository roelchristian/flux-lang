//! Compact admitted input refinements. Shape slots are local to one saturated call.
use std::sync::Arc;

pub(crate) const MAX_RANK: usize = 16;
pub(crate) const MAX_VARIABLES: usize = 64;
pub(crate) const MAX_WRAPPER_DEPTH: usize = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Dimension {
    Exact(u64),
    Slot(usize),
    Any,
}

/// A contract follows only value constructors. Optional absence has no
/// array to check; a Result checks only the branch it actually contains.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Refinement {
    Array(Box<[Dimension]>),
    Optional(Box<Refinement>),
    Result {
        success: Option<Box<Refinement>>,
        failure: Option<Box<Refinement>>,
    },
}

pub(crate) type Inputs = Arc<[Option<Refinement>]>;
