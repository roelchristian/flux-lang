//! Parser-generated operations for comprehension lowering.

/// Not authorable as source syntax. Evaluate each surviving row's key
/// callback first and do not run its value callback for a duplicate key.
pub(crate) const DICTIONARY: &str = "\0comprehensio.dictionary";
/// A table comprehension accepts strict sequences and checked table row views.
pub(crate) const ROWS: &str = "\0comprehensio.rows";

/// Ordered, dependent lazy generators. Not an authored operation.
pub(crate) const STREAM_FLATMAP: &str = "\0comprehensio.stream-flatmap";
/// The generated singleton/empty sequence in a lazy qualifier becomes a stream.
pub(crate) const STREAM_LEAF: &str = "\0comprehensio.stream-leaf";
/// Synthetic type head to avoid capturing a user's nominal `stream`.
pub(crate) const STREAM_TYPE: &str = "\0comprehensio.stream-type";
