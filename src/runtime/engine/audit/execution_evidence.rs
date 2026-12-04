//! Actual public execution ingress and runtime observations for one evaluator.
//! These scopes convey no execution permission, host grant or cancellation.
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExecutionApi {
    Source,
    Path,
    Prepared,
    Admitted,
    Hir,
}

thread_local! {
    static PENDING_API: Cell<Option<ExecutionApi>> = const { Cell::new(None) };
    static ACTIVE: RefCell<Option<Rc<Events>>> = const { RefCell::new(None) };
}

/// Only crate-owned public execution wrappers can seed provenance. Internal
/// delegation retains the first API until evaluator entry consumes it.
pub(crate) struct ApiScope(bool);

pub(crate) fn execution_api_scope(api: ExecutionApi) -> ApiScope {
    let owner = PENDING_API.get().is_none();
    if owner {
        PENDING_API.set(Some(api));
    }
    ApiScope(owner)
}

impl Drop for ApiScope {
    fn drop(&mut self) {
        if self.0 {
            PENDING_API.set(None);
        }
    }
}

pub(in crate::hir_eval::engine) fn take_execution_api() -> Option<ExecutionApi> {
    // A still-live outer public wrapper must not label a host-triggered
    // independent run. Failed admission consumes its pending origin too.
    PENDING_API.take()
}

struct Events {
    api: Option<ExecutionApi>,
    began: Cell<bool>,
    guards: Cell<usize>,
    denied: Cell<usize>,
    cancelled: Cell<usize>,
}

pub(in crate::hir_eval::engine) struct ExecutionEvidence(Rc<Events>);

impl ExecutionEvidence {
    pub(in crate::hir_eval::engine) fn new(api: Option<ExecutionApi>) -> Self {
        Self(Rc::new(Events {
            api,
            began: Cell::new(false),
            guards: Cell::new(0),
            denied: Cell::new(0),
            cancelled: Cell::new(0),
        }))
    }

    pub(in crate::hir_eval::engine) fn begin(&self) {
        self.0.began.set(true);
    }

    pub(super) fn extend(&self, record: &mut Value) {
        let api = self.0.began.get().then_some(self.0.api).flatten();
        for (name, expected) in [
            ("source_api", ExecutionApi::Source),
            ("path_api", ExecutionApi::Path),
            ("prepared_api", ExecutionApi::Prepared),
            ("admitted_api", ExecutionApi::Admitted),
            ("hir_api", ExecutionApi::Hir),
        ] {
            record["paths"][name] = json!(usize::from(api == Some(expected)));
        }
        record["paths"]["authority_guard"] = json!(self.0.guards.get());
        record["paths"]["authority_denied"] = json!(self.0.denied.get());
        record["paths"]["cancel"] = json!(self.0.cancelled.get());
    }
}

pub(in crate::hir_eval::engine) struct ExecutionScope(Option<Rc<Events>>);

impl ExecutionScope {
    pub(in crate::hir_eval::engine) fn enter(evidence: Option<&ExecutionEvidence>) -> Self {
        Self(ACTIVE.replace(evidence.map(|evidence| Rc::clone(&evidence.0))))
    }
}

impl Drop for ExecutionScope {
    fn drop(&mut self) {
        ACTIVE.replace(self.0.take());
    }
}

/// Called only by the actual current-run capability decision.
pub(crate) fn record_authority_guard(denied: bool) {
    ACTIVE.with_borrow(|active| {
        if let Some(events) = active {
            events.guards.set(events.guards.get().saturating_add(1));
            if denied {
                events.denied.set(events.denied.get().saturating_add(1));
            }
        }
    });
}

/// Called only when a runtime poll actually observes a cancelled signal.
pub(crate) fn record_cancellation_observed() {
    ACTIVE.with_borrow(|active| {
        if let Some(events) = active {
            events
                .cancelled
                .set(events.cancelled.get().saturating_add(1));
        }
    });
}

#[cfg(all(test, not(feature = "vm-only-qualification")))]
mod tests;
