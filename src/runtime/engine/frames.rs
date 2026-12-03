//! Indexed lexical environments. The root is inline; heap growth is charged to
//! this evaluation. Truncation drops bindings without pretending the arena's
//! retained capacity has been returned to the allocator.
use super::{error, Eval, Frame, R};
use crate::{
    hir::Span,
    hir_eval::resources::{max_frames, TrackedVec},
    types::Type,
};
use std::ops::{Index, IndexMut};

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
    ) {
        if callee_env < mark && actual_inputs.iter().all(|ty| matches!(ty, Type::Prim(_))) {
            self.truncate(mark);
        }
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
    pub(super) fn frame(&mut self, parent: usize, span: Span) -> R<usize> {
        let id = self.frames.len();
        if id >= self.frames.cap {
            return Err(error(span, "runtime live lexical frame limit exceeded"));
        }
        let evidence = super::FrameEvidence::inherited(self.type_scope(parent));
        self.frames
            .children
            .try_push_classified(
                Frame {
                    parent: Some(parent),
                    evidence,
                    ..Frame::default()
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
        arena.reclaim_scalar_tail(mark, 0, &[Type::Var(0)]);
        assert_eq!(arena.len(), 2);
        arena.reclaim_scalar_tail(mark, 1, &[Type::Prim(Prim::Z)]);
        assert_eq!(arena.len(), 2);
        assert!(arena.children.try_push(Frame::default()).is_err());
        for _ in 0..1000 {
            arena.reclaim_scalar_tail(mark, 0, &[Type::Prim(Prim::Z)]);
            assert_eq!(arena.len(), mark);
            pushed(&mut arena);
        }
        assert_eq!(scope.tracked_memory(), (bytes, bytes));
        drop(arena);
        assert_eq!(resources::available_memory(), bytes);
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
