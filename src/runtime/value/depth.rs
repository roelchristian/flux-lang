//! Stack safety at construction of recursive nominal data.
//!
//! A tail transfer no longer contributes host stack depth, so a loop can
//! build a deep sum even when every individual expression is shallow. Reject
//! the next constructor before it owns an unsafe chain. Cache admitted sum
//! depth on the immutable node; extending an ordinary linked sum is O(1).
use super::{super::Table, array, SharedValues, V};
use crate::hir_eval::R;
use std::rc::Rc;

pub(in crate::hir_eval) const NOMINAL_DEPTH_LIMIT: u16 = 256;

enum Children {
    Values(SharedValues<V>),
    Dense(Rc<array::Dense>),
    Record(SharedValues<(Box<str>, V)>),
    Table(Rc<Table>),
    Dict(SharedValues<(V, V)>),
}

impl Children {
    fn child(&self, index: usize) -> Option<V> {
        match self {
            Self::Values(values) => values.get(index).cloned(),
            Self::Dense(values) => values.get(index),
            Self::Record(fields) => fields.get(index).map(|(_, field)| field.clone()),
            // Visit logical rows in both layouts; each row adds a record or
            // tuple level, regardless of how it is physically laid out.
            Self::Table(table) => table.get(index),
            Self::Dict(entries) => entries.get(index / 2).map(|(key, value)| {
                if index % 2 == 0 {
                    key.clone()
                } else {
                    value.clone()
                }
            }),
        }
    }
}

struct Cursor {
    children: Children,
    nest: u16,
    next: usize,
}

/// The optional result is absent if the proposed enclosing constructor
/// exceeds the internal bound. Debit only newly walked payload fields, not
/// cached nominal interiors. The cursor stack is bounded by the depth bound,
/// independent of the width of a sequence/record/table.
pub(in crate::hir_eval) fn nominal_depth(
    fields: &[V],
    mut visit: impl FnMut() -> R<()>,
) -> R<Option<u16>> {
    let mut max = 1u16;
    let mut cursors: Vec<Cursor> = Vec::new();
    for field in fields {
        let mut value = field.clone();
        let mut nest = 1u16;
        loop {
            let children = match value {
                V::Variant(v) => {
                    max = max.max(nest + v.depth);
                    None
                }
                V::Optional(Some(child)) | V::Outcome(Ok(child)) => {
                    nest += 1;
                    if nest > NOMINAL_DEPTH_LIMIT {
                        return Ok(None);
                    }
                    visit()?;
                    value = child.as_ref().clone();
                    continue;
                }
                V::Outcome(Err(failure)) => {
                    nest += 1;
                    if nest > NOMINAL_DEPTH_LIMIT {
                        return Ok(None);
                    }
                    visit()?;
                    value = failure.payload.as_ref().clone();
                    continue;
                }
                V::Tuple(values) | V::Sequence(values) => Some(Children::Values(values)),
                V::Dense(values) => Some(Children::Dense(values)),
                V::Record(fields) => Some(Children::Record(fields)),
                V::Table(table) => Some(Children::Table(table)),
                V::Dict(entries) => Some(Children::Dict(entries)),
                // Function, action and query internals are opaque to data
                // traversal. Their own boundaries retain separate guards.
                _ => None,
            };
            if let Some(children) = children {
                nest += 1;
                cursors.push(Cursor {
                    children,
                    nest,
                    next: 0,
                });
            }
            max = max.max(nest);
            if max > NOMINAL_DEPTH_LIMIT {
                return Ok(None);
            }
            let Some(next) = next_field(&mut cursors) else {
                break;
            };
            visit()?;
            (value, nest) = next;
        }
    }
    Ok(Some(max))
}

fn next_field(cursors: &mut Vec<Cursor>) -> Option<(V, u16)> {
    while let Some(cursor) = cursors.last_mut() {
        if let Some(v) = cursor.children.child(cursor.next) {
            cursor.next += 1;
            return Some((v, cursor.nest));
        }
        cursors.pop();
    }
    None
}
