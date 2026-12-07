//! Carry the query profile completion across owned native callbacks.
use super::{query_step, NativePending, NativeStep};
use crate::{
    hir::{ExprId, HirProgram, Span},
    hir_eval::{error, invariant, relational::query::Query, resources, Eval, R, V},
};
use std::rc::Rc;

pub(super) struct Profile {
    plan: Rc<Query>,
    before: usize,
    span: Span,
}

impl Profile {
    pub(super) fn new(plan: Rc<Query>, before: usize, span: Span) -> Self {
        Self { plan, before, span }
    }

    fn finish(&self, eval: &Eval<'_>, table: V) -> R<NativeStep> {
        self.plan
            .profile_result(eval, self.before, table, self.span)
            .map(NativeStep::Done)
    }

    pub(super) fn start(self, step: NativeStep, eval: &Eval<'_>) -> R<NativeStep> {
        match step {
            NativeStep::Done(table) => self.finish(eval, table),
            NativeStep::Call(request, pending) => {
                let memory = resources::reserve_for::<ProfilePending>(1)
                    .map_err(|why| error(self.span, why))?;
                Ok(NativeStep::Call(
                    request,
                    NativePending::QueryProfile(Box::new(ProfilePending {
                        profile: self,
                        pending: Some(pending),
                        _memory: memory,
                    })),
                ))
            }
        }
    }
}

pub(in super::super) struct ProfilePending {
    profile: Profile,
    pending: Option<NativePending>,
    _memory: resources::MemoryReservation,
}

impl ProfilePending {
    pub(in super::super) fn symbolic_reshape_body(&self) -> Option<ExprId> {
        let Some(NativePending::Query(pending)) = self.pending.as_ref() else {
            return None;
        };
        pending.symbolic_reshape_body()
    }

    pub(in super::super) fn curried_summary_factory(
        &self,
        program: &HirProgram,
    ) -> R<Option<ExprId>> {
        let Some(NativePending::QueryRows(pending)) = self.pending.as_ref() else {
            return Ok(None);
        };
        pending.curried_summary_factory(program)
    }

    pub(in super::super) fn accept(
        mut self: Box<Self>,
        eval: &mut Eval<'_>,
        value: V,
    ) -> R<NativeStep> {
        let step = match self.pending.take() {
            Some(NativePending::Query(pending)) => query_step(pending.accept(eval, value)?, eval)?,
            Some(NativePending::QueryRows(pending)) => pending.accept(eval, value)?,
            _ => {
                return Err(invariant(
                    self.profile.span,
                    "query profile received a foreign return",
                ))
            }
        };
        match step {
            NativeStep::Done(table) => self.profile.finish(eval, table),
            NativeStep::Call(request, pending) => {
                self.pending = Some(pending);
                Ok(NativeStep::Call(request, NativePending::QueryProfile(self)))
            }
        }
    }
}
