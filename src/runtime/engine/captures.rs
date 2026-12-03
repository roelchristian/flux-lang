//! An admitted closure may own a small immutable snapshot instead of keeping
//! its defining activation alive. Root bindings are never snapshotted.
use super::{Eval, V};
use crate::{
    hir::{CaptureSite, ExprId},
    hir_eval::resources,
    resolve::SymbolId,
};
use std::rc::Rc;

#[derive(Clone)]
pub(in crate::hir_eval) enum LexicalEnv {
    Linked(usize),
    Owned(Rc<Captured>),
}

pub(in crate::hir_eval) struct Captured {
    // Sorted by the independently admitted plan. Only frame-free scalars can
    // be installed here; an owned environment cannot form an Rc cycle.
    slots: Vec<(SymbolId, V)>,
    _memory: resources::MemoryReservation,
}

impl LexicalEnv {
    pub(super) fn linked_frame(&self) -> Option<usize> {
        match self {
            Self::Linked(id) => Some(*id),
            Self::Owned(_) => None,
        }
    }
}

impl Captured {
    fn get_indexed(&self, slot: u8, symbol: SymbolId) -> Option<&V> {
        let (identity, value) = self.slots.get(usize::from(slot))?;
        (*identity == symbol).then_some(value)
    }
    pub(super) fn get(&self, symbol: SymbolId) -> Option<&V> {
        let slot = self
            .slots
            .binary_search_by_key(&symbol, |(id, _)| *id)
            .ok()?;
        Some(&self.slots[slot].1)
    }
}

fn scalar(value: &V) -> bool {
    matches!(
        value,
        V::Exact(_)
            | V::Wide(_)
            | V::Real(_)
            | V::Complex(_)
            | V::Bool(_)
            | V::String(_)
            | V::Char(_)
            | V::Unit
    )
}

impl Eval<'_> {
    /// The image proves the admitted capture index and lexical identity.
    /// Linked environments retain the ordinary readiness and lookup policy.
    pub(super) fn vm_capture(
        &self,
        env: usize,
        expr: ExprId,
        slot: u8,
        symbol: SymbolId,
        span: crate::hir::Span,
    ) -> super::R<V> {
        if let Some(LexicalEnv::Owned(capture)) = self.frames[env].parent.as_ref() {
            let value = capture.get_indexed(slot, symbol).ok_or_else(|| {
                super::invariant(span, "owned capture does not match its verified layout")
            })?;
            self.record(super::measure::Event::LexicalLookup);
            self.record(super::measure::Event::VmOwnedCaptureRead);
            return self.loaded(Some(value), span);
        }
        self.record(super::measure::Event::VmLinkedCaptureRead);
        self.load_at(env, expr, symbol, span)
    }

    pub(super) fn capture_environment(&self, id: ExprId, env: usize) -> LexicalEnv {
        if env == 0 {
            return LexicalEnv::Linked(0);
        }
        // Applied type/row/constructor evidence may be supplied by an outer
        // activation even if no value is used there. Retain the existing link.
        if self.type_scope(env).is_some() {
            return LexicalEnv::Linked(env);
        }
        if self.p.root_only_capture(id) {
            return LexicalEnv::Linked(0);
        }
        self.owned_snapshot(CaptureSite::Expression(id), env)
            .unwrap_or(LexicalEnv::Linked(env))
    }

    /// Reify an already initialized named callable, never its early shell.
    /// A recursive reference inside its body or a forward value that isn't
    /// ready makes the admission miss; the original callable is unchanged.
    pub(super) fn snapshot_named_reference(&self, mut value: V) -> V {
        use crate::hir_eval::Function;
        let V::Fun(fun) = &mut value else {
            return value;
        };
        let Function::User {
            descriptor,
            env: LexicalEnv::Linked(env),
        } = &fun.code
        else {
            return value;
        };
        if *env == 0 || fun.bound.is_some() || self.type_scope(*env).is_some() {
            return value;
        }
        if let Some(snapshot) =
            self.owned_snapshot(CaptureSite::CallableBody(descriptor.body), *env)
        {
            if let Function::User { env, .. } = &mut Rc::make_mut(fun).code {
                *env = snapshot;
            }
        }
        value
    }

    fn owned_snapshot(&self, site: CaptureSite, env: usize) -> Option<LexicalEnv> {
        if !resources::optimized() {
            return None;
        }
        self.p.with_capture_plan(site, |symbols| {
            if symbols.is_empty() {
                return Some(LexicalEnv::Linked(0));
            }
            // Bound actual ancestry probes as well as the admitted set size.
            let mut ready = [None; 16];
            for (i, &symbol) in symbols.iter().enumerate() {
                self.record(super::measure::Event::LexicalLookup);
                let value = self.lookup_binding_at_most(env, symbol, 16)?;
                if !scalar(value) {
                    return None;
                }
                *ready.get_mut(i)? = Some(value);
            }
            let bytes = size_of::<(SymbolId, V)>()
                .checked_mul(symbols.len())?
                .checked_add(size_of::<Captured>() + 2 * size_of::<usize>())?;
            let memory = resources::reserve(bytes).ok()?;
            let mut slots = Vec::new();
            slots.try_reserve_exact(symbols.len()).ok()?;
            for (&symbol, value) in symbols.iter().zip(ready.into_iter().flatten()) {
                slots.push((symbol, value.clone()));
            }
            self.record(super::measure::Event::OwnedCapture);
            Some(LexicalEnv::Owned(Rc::new(Captured {
                slots,
                _memory: memory,
            })))
        })?
    }
}

/// Only a bounded, known value graph may cross an ownership boundary. The
/// result must contain an owned capture for this optimization to change
/// reclamation; existing opaque plans retain their current behavior.
pub(super) fn releases_owned_capture(value: &V, mark: usize) -> bool {
    fn inspect(value: &V, mark: usize, budget: &mut usize, depth: usize, found: &mut bool) -> bool {
        if *budget == 0 || depth == 16 {
            return false;
        }
        *budget -= 1;
        let env_safe = |env: &LexicalEnv, found: &mut bool| match env {
            LexicalEnv::Linked(id) => *id < mark,
            LexicalEnv::Owned(_) => {
                *found = true;
                true
            }
        };
        let mut child = |value| inspect(value, mark, budget, depth + 1, found);
        use crate::hir_eval::{Action, Function};
        match value {
            V::Tuple(values) | V::Sequence(values) => values.iter().all(child),
            V::Record(fields) => fields.iter().all(|(_, value)| child(value)),
            V::Dict(entries) => entries
                .iter()
                .all(|(key, value)| child(key) && child(value)),
            V::Variant(value) => value.fields.iter().all(child),
            V::Optional(value) => value.as_deref().is_none_or(child),
            V::Outcome(Ok(value)) => child(value),
            V::Outcome(Err(failure)) => child(&failure.payload),
            V::Fun(fun) => {
                let safe = match &fun.code {
                    Function::User { env, .. } => env_safe(env, found),
                    Function::OrderedCarrier(_) => false,
                    Function::LinearSolver(_) => {
                        *found = true;
                        true
                    }
                    _ => true,
                };
                safe && fun.bound.as_ref().is_none_or(|bound| {
                    bound
                        .values
                        .iter()
                        .all(|value| inspect(value, mark, budget, depth + 1, found))
                })
            }
            V::Action(action) | V::ComposedAction(_, action) => match action.as_ref() {
                Action::Block { env, .. } => env_safe(env, found),
                _ => false,
            },
            _ => scalar(value),
        }
    }
    let mut found = false;
    inspect(value, mark, &mut 256, 0, &mut found) && found
}
