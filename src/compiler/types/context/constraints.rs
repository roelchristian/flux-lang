//! Numeric, equality, ordering, and hash obligation checks.
use super::super::{Class, Constraint, Type};
use super::InferCtx;
use super::R;

impl InferCtx {
    pub fn require(&mut self, class: Class, ty: &Type) -> R<()> {
        let mut leaf = Vec::new();
        self.capabilities
            .obligations(class, &self.try_resolve(ty)?, &mut leaf)?;
        self.register(ty)?;
        self.pending.extend(leaf);
        self.pending.sort();
        self.pending.dedup();
        Ok(())
    }

    pub(crate) fn has_exact_obligation(&self, ty: &Type) -> bool {
        self.pending
            .binary_search(&Constraint {
                class: Class::Exact,
                ty: ty.clone(),
            })
            .is_ok()
    }

    pub(crate) fn has_numeric_obligation(&self, ty: &Type) -> bool {
        self.has_exact_obligation(ty)
            || self
                .pending
                .binary_search(&Constraint {
                    class: Class::Num,
                    ty: ty.clone(),
                })
                .is_ok()
    }

    pub fn constraints(&self) -> Vec<Constraint> {
        // Unification re-normalizes all pending obligations before committing.
        self.pending.clone()
    }

    pub(super) fn check_pending(&mut self) -> R<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut keep = Vec::new();
        for c in &self.pending {
            self.capabilities
                .obligations(c.class, &self.try_resolve(&c.ty)?, &mut keep)?;
        }
        keep.sort();
        keep.dedup();
        self.pending = keep;
        Ok(())
    }
}
