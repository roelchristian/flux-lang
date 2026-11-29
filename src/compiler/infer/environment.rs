//! Inference scopes borrow their lexical parent rather than copying its schemes.

use crate::resolve::SymbolId;
use crate::types::Scheme;
use std::collections::HashMap;

/// The resolver assigns a distinct symbol ID to each binding, even when a
/// nested declaration shadows a name. A local update can therefore only
/// replace an entry in this scope (such as a provisional SCC header).
pub(super) struct Env<'outer> {
    local: HashMap<SymbolId, Scheme>,
    parent: Option<&'outer Env<'outer>>,
}

impl Env<'static> {
    pub(super) fn new() -> Self {
        Self {
            local: HashMap::new(),
            parent: None,
        }
    }
}

impl Env<'_> {
    pub(super) fn nested(&self) -> Env<'_> {
        Env {
            local: HashMap::new(),
            parent: Some(self),
        }
    }

    pub(super) fn get(&self, id: &SymbolId) -> Option<&Scheme> {
        self.scopes().find_map(|scope| scope.local.get(id))
    }

    pub(super) fn contains_key(&self, id: &SymbolId) -> bool {
        self.get(id).is_some()
    }

    pub(super) fn insert(&mut self, id: SymbolId, scheme: Scheme) {
        self.local.insert(id, scheme);
    }

    pub(super) fn remove(&mut self, id: &SymbolId) {
        self.local.remove(id);
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &Scheme> {
        self.scopes().flat_map(|scope| scope.local.values())
    }

    // The resolver, not the order of insertion or traversal here, determines
    // which binding a use can see. Generalization still sees all active
    // scopes, since unreferenced monomorphic bindings can constrain it.
    fn scopes(&self) -> impl Iterator<Item = &Env<'_>> {
        std::iter::successors(Some(self), |scope| scope.parent)
    }
}
