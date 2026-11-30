//! Parser-generated operations for comprehension lowering.

/// Not authorable as source syntax. Evaluate each surviving row's key
/// callback first and do not run its value callback for a duplicate key.
pub(crate) const DICTIONARY: &str = "\0comprehensio.dictionary";
/// A table comprehension accepts strict sequences and checked table row views.
pub(crate) const ROWS: &str = "\0comprehensio.rows";
