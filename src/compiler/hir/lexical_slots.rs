//! Static lexical addresses for the reference evaluator. An activation still
//! owns its values and its existing parent/capture link. The layout says
//! which binding occupies each slot, never whether the binding is ready.
use super::{ExprId, ExprKind, HirProgram};
use crate::resolve::SymbolId;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct LayoutId(usize);

impl LayoutId {
    pub(crate) const ROOT: Self = Self(0);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Slot {
    pub(crate) layout: LayoutId,
    pub(crate) index: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DirectSlot {
    Root(usize),
    Current(usize),
}

#[derive(Clone, Copy, Default)]
struct Site {
    /// An expression evaluated after a callable application, stage or arm
    /// creates a frame. A block at this same expression may create another.
    entry: Option<LayoutId>,
    block: Option<LayoutId>,
    read: Option<DirectSlot>,
}

/// Rebuilt by independent admission; raw HIR cannot supply slot metadata.
pub(crate) struct LexicalSlots {
    sites: Box<[Site]>,
    symbols: Box<[(SymbolId, Slot)]>,
    widths: Box<[usize]>,
}

pub(super) struct SlotPlan {
    sites: Vec<Site>,
    symbols: Vec<(SymbolId, Slot)>,
    widths: Vec<usize>,
}

impl SlotPlan {
    pub(super) fn new(nodes: usize) -> Self {
        Self {
            sites: vec![Site::default(); nodes],
            symbols: Vec::new(),
            widths: vec![0],
        }
    }

    pub(super) fn root(&mut self, symbols: impl IntoIterator<Item = SymbolId>) {
        self.bind(LayoutId::ROOT, symbols);
    }

    fn bind(&mut self, layout: LayoutId, symbols: impl IntoIterator<Item = SymbolId>) {
        let width = &mut self.widths[layout.0];
        for symbol in symbols {
            self.symbols.push((
                symbol,
                Slot {
                    layout,
                    index: *width,
                },
            ));
            *width += 1;
        }
    }

    pub(super) fn entry(&mut self, body: ExprId, symbols: impl IntoIterator<Item = SymbolId>) {
        let layout = LayoutId(self.widths.len());
        self.widths.push(0);
        self.bind(layout, symbols);
        debug_assert!(self.sites[body.0].entry.is_none());
        self.sites[body.0].entry = Some(layout);
    }

    pub(super) fn block(&mut self, expr: ExprId, symbols: impl IntoIterator<Item = SymbolId>) {
        let layout = LayoutId(self.widths.len());
        self.widths.push(0);
        self.bind(layout, symbols);
        self.sites[expr.0].block = Some(layout);
    }

    pub(super) fn finish(mut self, p: &HirProgram, parents: &[Option<usize>]) -> Rc<LexicalSlots> {
        self.symbols.sort_unstable_by_key(|(symbol, _)| *symbol);
        let mut current = vec![LayoutId::ROOT; self.sites.len()];
        for (i, node) in p.arena.iter().enumerate().rev() {
            // Parents are later in the postorder arena. Entry overrides a
            // block's layout for a declared function body. A reservation
            // for an outer local cannot turn a captured use into a local.
            current[i] = self.sites[i].entry.unwrap_or_else(|| {
                parents[i].map_or(LayoutId::ROOT, |parent| {
                    self.sites[parent].block.unwrap_or(current[parent])
                })
            });
            let symbol = match &node.kind {
                ExprKind::Load(symbol)
                | ExprKind::Reference(super::Target::Symbol(symbol))
                | ExprKind::Call(super::Target::Symbol(symbol), _) => *symbol,
                _ => continue,
            };
            let Ok(at) = self
                .symbols
                .binary_search_by_key(&symbol, |(symbol, _)| *symbol)
            else {
                continue;
            };
            let slot = self.symbols[at].1;
            self.sites[i].read = if slot.layout == LayoutId::ROOT {
                Some(DirectSlot::Root(slot.index))
            } else if slot.layout == current[i] {
                Some(DirectSlot::Current(slot.index))
            } else {
                None
            };
        }
        Rc::new(LexicalSlots {
            sites: self.sites.into(),
            symbols: self.symbols.into(),
            widths: self.widths.into(),
        })
    }
}

impl LexicalSlots {
    pub(crate) fn block(&self, expr: ExprId) -> Option<LayoutId> {
        self.sites.get(expr.0)?.block
    }

    pub(crate) fn entry(&self, body: ExprId) -> Option<LayoutId> {
        self.sites.get(body.0)?.entry
    }

    pub(crate) fn read(&self, expr: ExprId) -> Option<DirectSlot> {
        self.sites.get(expr.0)?.read
    }

    pub(crate) fn binding(&self, symbol: SymbolId) -> Option<Slot> {
        let at = self
            .symbols
            .binary_search_by_key(&symbol, |(symbol, _)| *symbol)
            .ok()?;
        Some(self.symbols[at].1)
    }

    pub(crate) fn width(&self, layout: LayoutId) -> usize {
        self.widths[layout.0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir::{validate, ExecutionIr},
        semantic::{prepare, Mode},
    };

    #[test]
    fn lexical_slots_are_rederived_from_the_exact_admitted_hir() {
        let source = "base := 7z\nadd(value:z):z := + base value\n";
        let parsed = crate::parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let mut raw = prepared.hir().clone();
        let old = raw.lexical_slots().unwrap();
        let def = raw
            .groups
            .iter()
            .flatten()
            .find(|d| !d.formals.is_empty())
            .unwrap();
        let body = def.body;
        let ExprKind::Call(_, args) = &raw.node(body).kind else {
            panic!("checked sum must be a call");
        };
        let (global, local) = (args[0], args[1]);
        assert_eq!(old.read(global), Some(DirectSlot::Root(0)));
        assert_eq!(old.read(local), Some(DirectSlot::Current(0)));
        assert_eq!(old.width(old.entry(body).unwrap()), 1);

        raw.arena[local.0].span.start = raw.arena[local.0].span.end + 1;
        assert!(validate(&raw).is_err());
        assert!(raw.lexical_slots().is_none());
        assert_eq!(old.read(local), Some(DirectSlot::Current(0)));
        raw.arena[local.0].span = prepared.hir().node(local).span;
        let admitted = ExecutionIr::admit(&raw).unwrap();
        let fresh = admitted.program().lexical_slots().unwrap();
        assert!(!Rc::ptr_eq(&old, &fresh));
        assert_eq!(fresh.read(local), Some(DirectSlot::Current(0)));
    }
}
