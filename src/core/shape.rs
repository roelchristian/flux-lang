//! Compact admitted input refinements. Shape slots are local to one saturated call.
use std::sync::Arc;

pub(crate) const MAX_RANK: usize = 16;
pub(crate) const MAX_VARIABLES: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Dimension {
    Exact(u64),
    Slot(usize),
    Any,
}

pub(crate) type Inputs = Arc<[Option<Box<[Dimension]>>]>;
