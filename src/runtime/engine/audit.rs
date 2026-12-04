//! Developer-only execution witness. Sidecar output is neither a Flux effect
//! nor part of its authority, resources, diagnostics or backend selection.
use super::{
    audit_trace as trace,
    measure::{Counters, ExecutionMetrics},
};
use crate::hir::{ExprId, ExprNode};
use serde_json::{json, Value};
use std::{cell::Cell, fs::OpenOptions, io::Write, path::PathBuf};

thread_local! {
    static ROUTE: Cell<&'static str> = const { Cell::new("embedding") };
    #[cfg(test)]
    static STRICT_TEST_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Label a CLI ingress for developer audits; the label never selects code.
#[doc(hidden)]
pub fn with_backend_audit_route<T>(route: &'static str, run: impl FnOnce() -> T) -> T {
    struct Restore(&'static str);
    impl Drop for Restore {
        fn drop(&mut self) {
            ROUTE.set(self.0);
        }
    }
    let _reset = Restore(ROUTE.replace(route));
    run()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReferenceMode {
    Observe,
    Strict,
}

impl ReferenceMode {
    fn current() -> Result<Option<Self>, &'static str> {
        match std::env::var_os("FLUX_BACKEND_AUDIT_REFERENCE").as_deref() {
            None => Ok(None),
            Some(mode) if mode == "observe" => Ok(Some(Self::Observe)),
            Some(mode) if mode == "strict" => Ok(Some(Self::Strict)),
            _ => Err("FLUX_BACKEND_AUDIT_REFERENCE must be observe or strict"),
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Observe => "observe",
            Self::Strict => "strict",
        }
    }
}

// Scope evidence to one evaluator, not one thread. A native host can start
// an independent embedding while its caller's register machine is active;
// that execution must not inherit the caller's already-enrolled region.
pub(super) struct ReferenceAudit {
    mode: ReferenceMode,
    machine: Cell<bool>,
    entries: Cell<usize>,
    refused: Cell<usize>,
    trace: Option<trace::Trace>,
}

impl ReferenceAudit {
    fn new(mode: ReferenceMode, trace_limit: Option<usize>) -> Self {
        Self {
            mode,
            machine: Cell::new(false),
            entries: Cell::new(0),
            refused: Cell::new(0),
            trace: trace_limit.map(trace::Trace::new),
        }
    }

    pub(super) fn machine(&self) -> MachineScope<'_> {
        MachineScope {
            audit: self,
            previous: self.machine.replace(true),
            _trace: self.trace().map(trace::Trace::enter_machine),
        }
    }

    pub(super) fn trace(&self) -> Option<&trace::Trace> {
        self.trace.as_ref()
    }

    /// Count the actual recursive method invocation, even if that method
    /// would next select an image rather than dispatching a HIR node.
    pub(super) fn enter_reference<'p>(
        &self,
        location: impl FnOnce() -> (ExprId, &'p ExprNode),
    ) -> (bool, Option<trace::EntryScope<'_>>) {
        let number = self.entries.get().saturating_add(1);
        self.entries.set(number);
        let forbidden = self.mode == ReferenceMode::Strict && self.machine.get();
        if forbidden {
            self.refused.set(self.refused.get().saturating_add(1));
        }
        let traced = self
            .trace()
            .map(|trace| trace.entry(number, self.machine.get(), forbidden, location));
        (forbidden, traced)
    }

    fn extend(&self, record: &mut Value) {
        record["reference_audit"] = json!(self.mode.name());
        record["reference_eval_entries"] = json!(self.entries.get());
        record["reference_reentries_refused"] = json!(self.refused.get());
        if let Some(trace) = self.trace() {
            trace.extend(record, self.entries.get());
        }
    }
}

pub(super) struct MachineScope<'a> {
    audit: &'a ReferenceAudit,
    previous: bool,
    _trace: Option<trace::MachineTraceScope<'a>>,
}

impl Drop for MachineScope<'_> {
    fn drop(&mut self) {
        self.audit.machine.set(self.previous);
    }
}

pub(super) struct Request {
    route: &'static str,
    path: PathBuf,
    reference: Option<ReferenceMode>,
    trace_limit: Option<usize>,
}

impl Request {
    #[cfg(test)]
    pub(super) fn during_strict_test<T>(path: PathBuf, run: impl FnOnce() -> T) -> T {
        struct Restore(Option<PathBuf>);
        impl Drop for Restore {
            fn drop(&mut self) {
                let _ = STRICT_TEST_PATH.replace(self.0.take());
            }
        }
        let _restore = Restore(STRICT_TEST_PATH.replace(Some(path)));
        run()
    }

    pub(super) fn current() -> Result<Option<Self>, &'static str> {
        #[cfg(test)]
        if let Some(path) = STRICT_TEST_PATH.with(|current| current.borrow().clone()) {
            return Ok(Some(Self {
                route: ROUTE.get(),
                path,
                reference: Some(ReferenceMode::Strict),
                trace_limit: Some(4),
            }));
        }
        let Some(path) = std::env::var_os("FLUX_BACKEND_AUDIT").filter(|path| !path.is_empty())
        else {
            return Ok(None);
        };
        let reference = ReferenceMode::current()?;
        let trace_limit = trace::requested_limit()?;
        if trace_limit.is_some() && reference.is_none() {
            return Err(
                "reference tracing requires FLUX_BACKEND_AUDIT_REFERENCE=observe or strict",
            );
        }
        Ok(Some(Self {
            route: ROUTE.get(),
            path: path.into(),
            reference,
            trace_limit,
        }))
    }

    pub(super) fn reference(&self) -> Option<ReferenceAudit> {
        self.reference
            .map(|mode| ReferenceAudit::new(mode, self.trace_limit))
    }

    pub(super) fn observe<'a>(
        self,
        counters: &'a Counters,
        image_declined: bool,
        reference: Option<&'a ReferenceAudit>,
    ) -> Observation<'a> {
        Observation {
            request: self,
            counters,
            image_declined,
            reference,
        }
    }
}

pub(super) struct Observation<'a> {
    request: Request,
    counters: &'a Counters,
    image_declined: bool,
    reference: Option<&'a ReferenceAudit>,
}

impl Drop for Observation<'_> {
    fn drop(&mut self) {
        // A panic or invariant in the host is not a completed observation.
        if std::thread::panicking() {
            return;
        }
        let metrics = self.counters.snapshot();
        let mut witness = record(self.request.route, metrics, self.image_declined);
        if let Some(reference) = self.reference {
            reference.extend(&mut witness);
            // These are actual transitions on the composed owner stack.
            // Keep the historic schema-2 preview inventory unchanged.
            for (path, count) in [
                ("context_forced", metrics.vm_context_action_forced),
                ("context_returned", metrics.vm_context_action_returned),
                (
                    "context_callback_entered",
                    metrics.vm_context_callback_entered,
                ),
                (
                    "context_callback_returned",
                    metrics.vm_context_callback_returned,
                ),
                ("context_child_entered", metrics.vm_context_child_entered),
                ("context_child_returned", metrics.vm_context_child_returned),
                ("query_owned", metrics.vm_owned_query_materialize),
                ("query_callback_entered", metrics.vm_query_callback_entries),
                ("query_callback_returned", metrics.vm_query_callback_returns),
                ("query_published", metrics.vm_query_publications),
                ("stream_owned", metrics.vm_owned_stream_collects),
                (
                    "stream_callback_entered",
                    metrics.vm_stream_callback_entries,
                ),
                (
                    "stream_callback_returned",
                    metrics.vm_stream_callback_returns,
                ),
                (
                    "stream_callback_ticket_bound",
                    metrics.vm_stream_callback_ticket_binds,
                ),
                (
                    "stream_callback_ticket_entered",
                    metrics.vm_stream_callback_ticket_entries,
                ),
                ("stream_published", metrics.vm_stream_publications),
                (
                    "sequence_traversal_owned",
                    metrics.vm_owned_sequence_traversals,
                ),
                (
                    "traversal_callback_entered",
                    metrics.vm_traversal_callback_entries,
                ),
                (
                    "traversal_callback_returned",
                    metrics.vm_traversal_callback_returns,
                ),
                ("traversal_published", metrics.vm_traversal_publications),
                ("seeded_fold_published", metrics.vm_seeded_fold_publications),
                ("ready_packed_committed", metrics.vm_ready_packed_commits),
                ("staged_packed_committed", metrics.vm_staged_packed_commits),
                ("ready_packed_replayed", metrics.vm_ready_packed_replays),
            ] {
                witness["paths"][path] = json!(count);
            }
            witness["startup"] = json!({
                "callables_installed": metrics.vm_startup_callable_installs,
                "initializers_entered": metrics.vm_startup_initializer_entries,
                "initializers_returned": metrics.vm_startup_initializer_returns,
                "initializers_published": metrics.vm_startup_initializer_publications,
                "numeric_calls": metrics.vm_startup_numeric_calls,
                "packed_range_forms": metrics.vm_startup_packed_range_forms,
                "ready_compare_attempted": metrics.vm_startup_ready_compare_attempts,
                "ready_compare_committed": metrics.vm_startup_ready_compare_commits,
                "ready_compare_replayed": metrics.vm_startup_ready_compare_replays,
            });
        }
        let mut row = witness.to_string();
        row.push('\n');
        if let Ok(mut sidecar) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.request.path)
        {
            // Unavailable or partial audit is a failing gate. Do not replace
            // a success, flux diagnostic, or ordered effects with audit I/O.
            let _ = sidecar.write_all(row.as_bytes());
        }
    }
}

fn record(route: &str, metrics: ExecutionMetrics, image_declined: bool) -> Value {
    // A request can leave a scalar image and enter the legacy root action
    // driver even when no HIR expression was dispatched (e.g. raw HIR).
    let legacy = metrics.hir_dispatches > 0 || metrics.hir_root_action_entries > 0;
    let backend = match (legacy, metrics.scalar_vm_instructions > 0) {
        (false, false) => "none",
        (true, false) => "hir",
        (false, true) => "vm",
        (true, true) => "mixed",
    };
    json!({
        "schema": 2,
        "route": route,
        "backend": backend,
        "image_entries": metrics.vm_image_entries,
        "vm_instructions": metrics.scalar_vm_instructions,
        // Count actual HIR node dispatches, including any HIR callback.
        "hir_eval_entries": metrics.hir_dispatches,
        "hir_root_action_entries": metrics.hir_root_action_entries,
        "hir_fallback_entries": metrics.hir_fallback_dispatches,
        // A requested image that declined all lowering. Partial lowering is
        // reported by the actual fallbacks above, not by planned node counts.
        "unsupported_entries": usize::from(image_declined),
        "paths": {
            "scalar": metrics.scalar_vm_instructions,
            "root_action_constructed": metrics.vm_root_action_constructed,
            "root_action_forced": metrics.vm_root_action_forced,
            "root_local_binds": metrics.vm_root_local_binds,
            "nested_action_constructed": metrics.vm_nested_action_constructed,
            "nested_action_entered": metrics.vm_nested_action_entered,
            "nested_action_returned": metrics.vm_nested_action_returned,
            "host_leaf_entered": metrics.vm_host_leaf_entered,
            "host_leaf_returned": metrics.vm_host_leaf_returned,
            "direct_call": metrics.vm_direct_calls,
            "indirect_call": metrics.vm_indirect_calls,
            "partial_call": metrics.vm_partial_calls,
            "tail_transfer": metrics.vm_tail_transfers,
            "closure_capture": metrics.vm_owned_capture_reads.saturating_add(
                metrics.vm_linked_capture_reads
            ),
            // These are narrower observations than full match/recovery/fold
            // orchestration. HIR still selects arms and owns generic callbacks.
            "selected_match_arm_body": metrics.vm_match_selected,
            "selected_recovery_arm_body": metrics.vm_recover_selected,
            "strict_fold_stage_resumes": metrics.vm_fold_callback_resumes,
            "strict_fold_vm_returns": metrics.vm_fold_callback_vm_returns,
            "dense_vm_native_dispatch": metrics.nucleus_array_calls,
            "query_vm_native_dispatch": metrics.nucleus_relational_calls,
            "stream_vm_native_dispatch": metrics.nucleus_stream_calls,
            // Success in packed arithmetic is backend-independent. Do not
            // infer an associated VM call, or claim fused HIR work as VM work.
            "packed_matrix_completed": metrics.packed_matrix_products,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positive_instructions_never_hide_actual_hir_dispatch() {
        let counters = Counters::default();
        use super::super::measure::Event;
        assert_eq!(
            record("embedding", counters.snapshot(), true)["unsupported_entries"],
            1
        );
        assert_eq!(
            record("embedding", counters.snapshot(), false)["backend"],
            "none"
        );
        counters.record(Event::VmImageEntry);
        counters.record(Event::ScalarVmInstruction);
        assert_eq!(
            record("embedding", counters.snapshot(), false)["backend"],
            "vm"
        );
        counters.record(Event::HirDispatch);
        counters.record(Event::HirFallbackDispatch);
        let mixed = record("embedding", counters.snapshot(), false);
        assert_eq!(mixed["backend"], "mixed");
        assert_eq!(mixed["image_entries"], 1);
        assert_eq!(mixed["hir_eval_entries"], 1);
        assert_eq!(mixed["hir_fallback_entries"], 1);
        assert!(mixed["paths"].get("native_kernel").is_none());
    }

    #[test]
    fn actual_reference_entry_is_independent_of_node_dispatch() {
        use super::super::measure::Event;

        let counters = Counters::default();
        counters.record(Event::VmImageEntry);
        counters.record(Event::ScalarVmInstruction);
        let mut row = record("embedding", counters.snapshot(), false);
        assert_eq!(row["backend"], "vm");
        assert_eq!(row["hir_eval_entries"], 0);
        assert!(row.get("reference_eval_entries").is_none());

        let reference = ReferenceAudit::new(ReferenceMode::Observe, None);
        let _machine = reference.machine();
        assert!(
            !reference
                .enter_reference(|| unreachable!("trace is disabled"))
                .0
        );
        reference.extend(&mut row);
        // A legacy node-dispatch-only witness misses this entry. The
        // additive field lets strict verification reject the observation.
        assert_eq!(row["backend"], "vm");
        assert_eq!(row["hir_eval_entries"], 0);
        assert_eq!(row["reference_eval_entries"], 1);
        assert_eq!(row["reference_reentries_refused"], 0);
    }

    #[test]
    fn strict_scope_nests_but_does_not_follow_an_independent_evaluator() {
        let caller = ReferenceAudit::new(ReferenceMode::Strict, None);
        let nested_execution = ReferenceAudit::new(ReferenceMode::Strict, None);
        assert!(
            !caller
                .enter_reference(|| unreachable!("trace is disabled"))
                .0
        );
        {
            let _outer = caller.machine();
            {
                let _inner = caller.machine();
                assert!(
                    caller
                        .enter_reference(|| unreachable!("trace is disabled"))
                        .0
                );
            }
            assert!(
                caller
                    .enter_reference(|| unreachable!("trace is disabled"))
                    .0
            );
            assert!(
                !nested_execution
                    .enter_reference(|| unreachable!("trace is disabled"))
                    .0
            );
        }
        assert!(
            !caller
                .enter_reference(|| unreachable!("trace is disabled"))
                .0
        );
        assert_eq!(caller.entries.get(), 4);
        assert_eq!(caller.refused.get(), 2);
        assert_eq!(nested_execution.entries.get(), 1);
        assert_eq!(nested_execution.refused.get(), 0);
    }

    #[test]
    fn nested_route_restores_outer_ingress() {
        assert_eq!(ROUTE.get(), "embedding");
        with_backend_audit_route("cli", || {
            assert_eq!(ROUTE.get(), "cli");
            with_backend_audit_route("profile", || assert_eq!(ROUTE.get(), "profile"));
            assert_eq!(ROUTE.get(), "cli");
        });
        assert_eq!(ROUTE.get(), "embedding");
    }
}
