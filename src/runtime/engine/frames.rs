//! Indexed lexical environments. The root is inline; heap growth is charged to
//! this evaluation. Truncation drops bindings without pretending the arena's
//! retained capacity has been returned to the allocator.
use super::{error, Eval, Frame, LexicalEnv, R};
use crate::{
    hir::{LayoutId, Span},
    hir_eval::resources::{max_frames, TrackedVec},
    types::Type,
};
use std::ops::{Index, IndexMut};

/// A reservation attaches to slot backing, not to readiness. Unacquired
/// indices and reserved-but-uninitialized slots are both unreadable.
pub(super) struct BindingSlots(TrackedVec<Option<super::V>>);

impl Default for BindingSlots {
    fn default() -> Self {
        Self(TrackedVec::new())
    }
}

impl BindingSlots {
    pub(super) fn get(&self, index: usize) -> Option<&super::V> {
        self.0.get(index)?.as_ref()
    }

    pub(super) fn prepare(&mut self, index: usize, width: usize) -> Result<(), &'static str> {
        while self.0.len() <= index {
            self.0.try_push_bounded(None, width)?;
        }
        Ok(())
    }

    pub(super) fn put(
        &mut self,
        index: usize,
        width: usize,
        value: super::V,
    ) -> Result<(), &'static str> {
        self.prepare(index, width)?;
        self.0[index] = Some(value);
        Ok(())
    }
}

pub(super) struct FrameArena {
    root: Frame,
    children: TrackedVec<Frame>,
    cap: usize,
}

impl FrameArena {
    pub(super) fn new() -> Self {
        Self {
            root: Frame::default(),
            children: TrackedVec::new(),
            cap: max_frames(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.children.len() + 1
    }

    pub(super) fn truncate(&mut self, mark: usize) {
        assert!(mark > 0, "cannot reclaim the root lexical frame");
        self.children.truncate(mark - 1);
    }

    pub(super) fn get(&self, id: usize) -> Option<&Frame> {
        if id == 0 {
            Some(&self.root)
        } else {
            self.children.get(id - 1)
        }
    }

    /// Caller has detached all return evidence; values cannot write bindings
    /// into a pre-mark frame. Unknown, open or aggregate argument types retain
    /// the suffix: their values may carry an escaping frame identity.
    pub(super) fn reclaim_scalar_tail(
        &mut self,
        mark: usize,
        callee_env: usize,
        actual_inputs: &[Type],
        callee_layout: Option<LayoutId>,
    ) -> Option<BindingSlots> {
        if callee_env >= mark || actual_inputs.iter().any(|ty| !matches!(ty, Type::Prim(_))) {
            return None;
        }
        // Reuse only the first retired activation with this exact layout.
        // Its bounded slot capacity already has a lease; keep that backing,
        // but discard all values and readiness before any argument is put.
        let slots = self
            .children
            .get_mut(mark - 1)
            .filter(|frame| Some(frame.layout) == callee_layout)
            .map(|frame| {
                let mut slots = std::mem::take(&mut frame.ready);
                slots.0.truncate(0);
                slots
            });
        self.truncate(mark);
        slots
    }
}

impl Index<usize> for FrameArena {
    type Output = Frame;
    fn index(&self, id: usize) -> &Frame {
        self.get(id).expect("checked frame identity")
    }
}

impl IndexMut<usize> for FrameArena {
    fn index_mut(&mut self, id: usize) -> &mut Frame {
        if id == 0 {
            &mut self.root
        } else {
            &mut self.children[id - 1]
        }
    }
}

impl Eval<'_> {
    pub(super) fn frame(&mut self, parent: usize, layout: LayoutId, span: Span) -> R<usize> {
        self.frame_with_slots(
            LexicalEnv::Linked(parent),
            layout,
            span,
            BindingSlots::default(),
        )
    }

    pub(super) fn frame_with_slots(
        &mut self,
        parent: LexicalEnv,
        layout: LayoutId,
        span: Span,
        ready: BindingSlots,
    ) -> R<usize> {
        let id = self.frames.len();
        if id >= self.frames.cap {
            return Err(error(span, "runtime live lexical frame limit exceeded"));
        }
        let evidence = super::FrameEvidence::inherited(
            parent.linked_frame().and_then(|id| self.type_scope(id)),
        );
        self.frames
            .children
            .try_push_classified(
                Frame {
                    parent: Some(parent),
                    layout,
                    evidence,
                    ready,
                },
                crate::hir_eval::resources::ReservationClass::FrameArena,
            )
            .map_err(|why| error(span, why))?;
        if let Some(watermarks) = &mut self.resource_watermarks {
            watermarks.peak_frames = watermarks.peak_frames.max(id + 1);
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir_eval::resources::{self, ResourcePolicy, RuntimeOptions},
        types::Prim,
    };
    fn pushed(arena: &mut FrameArena) {
        arena.children.try_push(Frame::default()).unwrap();
    }
    #[test]
    fn arena_high_water_mark_is_charged_once_and_reused_only_for_proven_scalar_roots() {
        let bytes = size_of::<Frame>();
        let scope = resources::enter_measured(
            RuntimeOptions {
                resources: ResourcePolicy {
                    max_memory: bytes,
                    ..Default::default()
                },
                ..Default::default()
            },
            true,
        )
        .unwrap();
        let mut arena = FrameArena::new();
        let mark = arena.len();
        pushed(&mut arena);
        assert_eq!(resources::available_memory(), 0);
        arena.reclaim_scalar_tail(mark, 0, &[Type::Var(0)], Some(LayoutId::ROOT));
        assert_eq!(arena.len(), 2);
        arena.reclaim_scalar_tail(mark, 1, &[Type::Prim(Prim::Z)], Some(LayoutId::ROOT));
        assert_eq!(arena.len(), 2);
        assert!(arena.children.try_push(Frame::default()).is_err());
        for _ in 0..1000 {
            arena.reclaim_scalar_tail(mark, 0, &[Type::Prim(Prim::Z)], Some(LayoutId::ROOT));
            assert_eq!(arena.len(), mark);
            pushed(&mut arena);
        }
        assert_eq!(scope.tracked_memory(), (bytes, bytes));
        drop(arena);
        assert_eq!(resources::available_memory(), bytes);
    }

    #[test]
    fn reserved_slots_do_not_publish_values_and_tail_reuse_clears_readiness() {
        let cap = size_of::<Frame>() + 2 * size_of::<Option<super::super::V>>();
        let scope = resources::enter_measured(
            RuntimeOptions {
                resources: ResourcePolicy {
                    max_memory: cap,
                    ..Default::default()
                },
                ..Default::default()
            },
            true,
        )
        .unwrap();
        let mut arena = FrameArena::new();
        let mark = arena.len();
        pushed(&mut arena);
        let slots = &mut arena[1].ready;
        assert!(slots.get(0).is_none());
        slots.prepare(0, 2).unwrap();
        assert!(slots.get(0).is_none());
        slots.put(0, 2, super::super::V::Bool(true)).unwrap();
        slots.put(1, 2, super::super::V::Bool(false)).unwrap();
        assert_eq!(resources::available_memory(), 0);
        let mut reused = arena
            .reclaim_scalar_tail(mark, 0, &[Type::Prim(Prim::B)], Some(LayoutId::ROOT))
            .expect("same layout reuse");
        assert_eq!(arena.len(), mark);
        assert!(reused.get(0).is_none());
        assert!(reused.get(1).is_none());
        reused.put(1, 2, super::super::V::Bool(false)).unwrap();
        assert_eq!(scope.tracked_memory(), (cap, cap));
    }

    #[test]
    fn frame_growth_belongs_to_the_arena_that_acquired_the_lease() {
        let bytes = size_of::<Frame>();
        let opts = |n| RuntimeOptions {
            resources: ResourcePolicy {
                max_memory: n,
                ..Default::default()
            },
            ..Default::default()
        };
        let _outer = resources::enter(opts(bytes)).unwrap();
        let mut arena = FrameArena::new();
        {
            let _inner = resources::enter(opts(bytes * 2)).unwrap();
            pushed(&mut arena);
            assert!(arena.children.try_push(Frame::default()).is_err());
            assert_eq!(resources::available_memory(), bytes * 2);
        }
        assert_eq!(resources::available_memory(), 0);
        drop(arena);
        assert_eq!(resources::available_memory(), bytes);
    }
}
