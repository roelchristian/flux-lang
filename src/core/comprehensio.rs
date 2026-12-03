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

/// A named entry generator can enumerate an ordered dictionary.
pub(crate) const ENTRIES: &str = "\0comprehensio.entries";
pub(crate) const ZIP_PRODUCT: &str = "\0comprehensio.zip-product";
pub(crate) const CARTESIAN_PRODUCT: &str = "\0comprehensio.cartesian-product";
pub(crate) const PRODUCT_WIDTH: std::ops::RangeInclusive<usize> = 2..=64;

/// Recognize only the counted spellings, leaving binary products untouched.
pub(crate) fn product_form(text: &str) -> Option<(&'static str, Option<usize>)> {
    let (head, op) = if let Some(suffix) = text.strip_prefix("*.") {
        (suffix, ZIP_PRODUCT)
    } else {
        (text.strip_prefix("*:")?, CARTESIAN_PRODUCT)
    };
    head.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_digit)
        .then(|| {
            (
                op,
                head.parse::<usize>()
                    .ok()
                    .filter(|width| PRODUCT_WIDTH.contains(width)),
            )
        })
}
