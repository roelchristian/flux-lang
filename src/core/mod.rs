pub(crate) mod applicatio;
pub(crate) mod comprehensio;
pub(crate) mod derivatio;
pub(crate) mod lifting;
pub(crate) mod morphology;
pub(crate) mod numeric_domain;
pub(crate) mod operation;
pub mod registry;
pub(crate) mod semantics;
pub(crate) mod shape;
pub(crate) mod standard_errors;
pub(crate) mod textus;

/// Maximum authored (and admitted) prefix of a sequence match pattern.
pub(crate) const MAX_SEQUENCE_PATTERN_PREFIX: usize = 64;
