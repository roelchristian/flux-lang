//! Non-authoritative field offsets for independently admitted projections.
//! Structural row equality does not imply a particular materialized order;
//! the evaluator checks the candidate label and falls back on mismatch.
use super::{ExprId, ExprKind, HirProgram, Target};
use crate::types::Type;
use std::borrow::Cow;

impl HirProgram {
    pub(super) fn derive_record_slots(&self) {
        // Allocate the index only when at least one eligible site exists.
        let mut found = self.arena.iter().enumerate().filter_map(|(index, node)| {
            let (field, input) = match &node.kind {
                ExprKind::Call(Target::Projection(field), args) => {
                    let [arg] = args.as_slice() else { return None };
                    (field, &self.node(*arg).ty)
                }
                ExprKind::Reference(Target::Projection(field)) => {
                    let Type::Fun(input, _) = &node.ty else {
                        return None;
                    };
                    (field, input.as_ref())
                }
                _ => return None,
            };
            let row = match input {
                Type::Record(row) => Cow::Borrowed(row),
                input => Cow::Owned(self.nominal_row(input)?),
            };
            if row.tail.is_some() {
                return None;
            }
            row.fields
                .iter()
                .position(|(label, _)| label.as_str() == field.as_ref())
                .and_then(|slot| u32::try_from(slot).ok())
                .filter(|slot| *slot != u32::MAX)
                .map(|slot| (index, slot))
        });
        *self.record_slots.borrow_mut() = found.next().map(|(index, slot)| {
            let mut slots = vec![u32::MAX; self.arena.len()];
            slots[index] = slot;
            for (index, slot) in found {
                slots[index] = slot;
            }
            slots.into()
        });
    }

    pub(crate) fn record_slot(&self, site: ExprId) -> Option<usize> {
        let slot = *self.record_slots.borrow().as_ref()?.get(site.0)?;
        (slot != u32::MAX).then_some(slot as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir::validate,
        semantic::{prepare, Mode},
    };

    #[test]
    fn slot_evidence_is_closed_layout_only_and_refreshed_on_readmission() {
        let source = "closed(row:.{first:z,second:z}):z := .first row\nopen(row) := .first row\ns:.{first:z,second:z} -> z := &.second\n";
        let program = crate::parser::parse(source).unwrap();
        let prepared = prepare(&program, Mode::Script).unwrap();
        let mut raw = prepared.hir().clone();
        let direct = raw
            .arena
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                if matches!(&n.kind, ExprKind::Call(Target::Projection(_), _)) {
                    Some(ExprId(i))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(direct.len(), 2);
        assert_eq!(
            direct
                .iter()
                .filter_map(|&id| raw.record_slot(id))
                .collect::<Vec<_>>(),
            [0]
        );
        let reference = raw
            .arena
            .iter()
            .position(|n| matches!(&n.kind, ExprKind::Reference(Target::Projection(_))))
            .unwrap();
        assert_eq!(raw.record_slot(ExprId(reference)), Some(1));
        let span = raw.arena[reference].span;
        raw.arena[reference].span.start = span.end + 1;
        assert!(validate(&raw).is_err());
        assert!(raw.record_slot(ExprId(reference)).is_none());
        raw.arena[reference].span = span;
        validate(&raw).unwrap();
        assert_eq!(raw.record_slot(ExprId(reference)), Some(1));
    }
}
