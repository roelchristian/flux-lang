//! Developer-only execution witness. Sidecar output is neither a Flux effect
//! nor part of its authority, resources, diagnostics or backend selection.
use super::{
    audit_trace as trace,
    measure::{Counters, ExecutionMetrics},
};
use crate::{
    hir::{ExprId, ExprNode},
    hir_eval::{io_budget, resources::WorkBudget},
};
use serde_json::{json, Value};
use std::{cell::Cell, fs::OpenOptions, io::Write, path::PathBuf};
mod execution_evidence;
pub(crate) use execution_evidence::{
    execution_api_scope, record_authority_guard, record_cancellation_observed, ExecutionApi,
};
pub(super) use execution_evidence::{take_execution_api, ExecutionEvidence, ExecutionScope};

thread_local! {
    static ROUTE: Cell<&'static str> = const { Cell::new("embedding") };
    #[cfg(test)]
    static STRICT_TEST_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    #[cfg(test)]
    static TEST_DISABLED: Cell<bool> = const { Cell::new(false) };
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
    fn during_disabled_test<T>(run: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                TEST_DISABLED.set(self.0);
            }
        }
        let _restore = Restore(TEST_DISABLED.replace(true));
        run()
    }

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
        if TEST_DISABLED.get() {
            return Ok(None);
        }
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
        evidence: Option<&'a ExecutionEvidence>,
    ) -> Observation<'a> {
        Observation {
            request: self,
            counters,
            image_declined,
            reference,
            evidence,
            logical: Cell::new(None),
        }
    }
}

pub(super) struct Observation<'a> {
    request: Request,
    counters: &'a Counters,
    image_declined: bool,
    reference: Option<&'a ReferenceAudit>,
    evidence: Option<&'a ExecutionEvidence>,
    logical: Cell<Option<LogicalCharges>>,
}

#[derive(Clone, Copy)]
struct LogicalCharges {
    work_units: usize,
    io: io_budget::IoMetrics,
}

/// Snapshot while this evaluator's ledgers are active, including early
/// returns from eager initialization, root execution, and cancellation.
pub(super) struct LogicalChargeScope<'a> {
    observation: &'a Cell<Option<LogicalCharges>>,
    budget: WorkBudget,
    limit: usize,
}

impl Drop for LogicalChargeScope<'_> {
    fn drop(&mut self) {
        self.observation.set(Some(LogicalCharges {
            work_units: self.limit - self.budget.remaining(),
            io: io_budget::metrics(),
        }));
    }
}

impl Observation<'_> {
    pub(super) fn logical_scope(
        &self,
        budget: impl FnOnce() -> WorkBudget,
        limit: usize,
    ) -> Option<LogicalChargeScope<'_>> {
        self.reference.as_ref()?;
        Some(LogicalChargeScope {
            observation: &self.logical,
            budget: budget(),
            limit,
        })
    }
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
            if let Some(logical) = self.logical.get() {
                witness["logical_charges"] = json!({
                    "work_units": logical.work_units,
                    "input_bytes": logical.io.input_bytes,
                    "output_bytes": logical.io.output_bytes,
                });
            }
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
                (
                    "tuple_apply_stage_entered",
                    metrics.vm_tuple_apply_stage_entries,
                ),
                (
                    "tuple_apply_stage_returned",
                    metrics.vm_tuple_apply_stage_returns,
                ),
                ("tuple_apply_published", metrics.vm_tuple_apply_publications),
                ("stream_owned", metrics.vm_owned_stream_collects),
                ("stream_fold_owned", metrics.vm_owned_stream_folds),
                ("stream_fold_published", metrics.vm_stream_fold_publications),
                ("data_fold_owned", metrics.vm_owned_data_folds),
                ("data_fold_published", metrics.vm_data_fold_publications),
                (
                    "data_fold_callback_entered",
                    metrics.vm_data_fold_callback_entries,
                ),
                (
                    "data_fold_callback_returned",
                    metrics.vm_data_fold_callback_returns,
                ),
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
            extend_vm_feature_paths(&mut witness, metrics);
            if let Some(evidence) = self.evidence {
                evidence.extend(&mut witness);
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

/// Export actual executed feature events for strict qualification. A planned
/// source site or a scalar instruction is not evidence for any feature here.
/// Keep these additions out of the historic, unaudited Preview record.
fn extend_vm_feature_paths(witness: &mut Value, metrics: ExecutionMetrics) {
    let total = |counts: &[usize]| counts.iter().copied().fold(0usize, usize::saturating_add);
    for (path, count) in [
        (
            "indirect_call",
            total(&[
                metrics.vm_indirect_calls,
                metrics.vm_seeded_prefix_entries,
                metrics.vm_seeded_element_entries,
            ]),
        ),
        (
            "strict_fold_vm_returns",
            total(&[
                metrics.vm_fold_callback_vm_returns,
                metrics.vm_seeded_fold_body_returns,
            ]),
        ),
        ("host_force", metrics.vm_host_leaf_entered),
        ("finalize", metrics.vm_finalization_returns),
        (
            "suspend",
            total(&[
                metrics.vm_nested_action_constructed,
                metrics.vm_inert_suspensions,
            ]),
        ),
        (
            "shape_guard",
            total(&[
                metrics.vm_input_shape_guards,
                metrics.vm_shape_calls,
                metrics.vm_shape_returns,
            ]),
        ),
        ("pattern_match", metrics.vm_match_dispatched),
        ("typed_raise", metrics.vm_raise),
        ("typed_propagation", metrics.vm_propagate),
        ("stream_pull", metrics.vm_stream_pulls),
        (
            "native_callback",
            total(&[
                metrics.vm_stream_callback_entries,
                metrics.vm_query_callback_entries,
                metrics.vm_traversal_callback_entries,
                metrics.vm_spectral_callback_entries,
                metrics.vm_map_callback_entries,
                metrics.vm_sort_callback_entries,
                metrics.vm_grade_callback_entries,
                metrics.vm_partial_context_callback_entries,
                metrics.vm_sequence_applicative_callback_entries,
                metrics.vm_sequence_bind_callback_entries,
                metrics.vm_join_callback_entries,
                metrics.vm_filter_callback_entries,
                metrics.vm_dropna_callback_entries,
                metrics.vm_inclusive_scan_callback_entries,
                metrics.vm_sequence_reduce_callback_entries,
                metrics.vm_iterate_callback_entries,
                metrics.vm_record_update_callback_entries,
                metrics.vm_table_select_callback_entries,
                metrics.vm_table_reshape_callback_entries,
                metrics.vm_pairwise_callback_entries,
                metrics.vm_cell_map_callback_entries,
                metrics.vm_axis_reduction_callback_entries,
                metrics.vm_derived_contraction_callback_entries,
                metrics.vm_multi_input_callback_entries,
                metrics.vm_distinct_by_callback_entries,
                metrics.vm_seeded_prefix_entries,
                metrics.vm_seeded_element_entries,
            ]),
        ),
        (
            "native_kernel",
            total(&[
                metrics.nucleus_array_calls,
                metrics.nucleus_relational_calls,
                metrics.nucleus_stream_calls,
                metrics.vm_native_leaf_calls,
                metrics.vm_native_value_transports,
                metrics.vm_native_host_constructor_calls,
                metrics.vm_deferred_plan_constructions,
                metrics.vm_native_spectrum_calls,
                metrics.vm_owned_spectral_calls,
            ]),
        ),
        (
            "relational_kernel",
            total(&[
                metrics.nucleus_relational_calls,
                metrics.vm_join_publications,
            ]),
        ),
        ("contextual_evidence", metrics.vm_contextual_map_selections),
        ("sequence_map_owned", metrics.vm_map_owned),
        ("sequence_map_published", metrics.vm_map_publications),
        ("sequence_bind_owned", metrics.vm_sequence_bind_owned),
        (
            "sequence_bind_published",
            metrics.vm_sequence_bind_publications,
        ),
        ("join_owned", metrics.vm_join_owned),
        ("join_published", metrics.vm_join_publications),
        ("filter_owned", metrics.vm_filter_owned),
        ("dropna_owned", metrics.vm_dropna_owned),
        (
            "dropna_callback_entered",
            metrics.vm_dropna_callback_entries,
        ),
        (
            "dropna_callback_returned",
            metrics.vm_dropna_callback_returns,
        ),
        ("dropna_published", metrics.vm_dropna_publications),
        ("filter_published", metrics.vm_filter_publications),
        ("distinct_by_owned", metrics.vm_distinct_by_owned),
        (
            "distinct_by_callback_entered",
            metrics.vm_distinct_by_callback_entries,
        ),
        (
            "distinct_by_callback_returned",
            metrics.vm_distinct_by_callback_returns,
        ),
        ("distinct_by_published", metrics.vm_distinct_by_publications),
        ("group_summary_owned", metrics.vm_group_summary_owned),
        (
            "group_summary_callback_entered",
            metrics.vm_group_summary_callback_entries,
        ),
        (
            "group_summary_callback_returned",
            metrics.vm_group_summary_callback_returns,
        ),
        (
            "group_summary_published",
            metrics.vm_group_summary_publications,
        ),
        ("group_owned", metrics.vm_group_owned),
        ("group_callback_entered", metrics.vm_group_callback_entries),
        ("group_callback_returned", metrics.vm_group_callback_returns),
        ("group_published", metrics.vm_group_publications),
        ("window_column_owned", metrics.vm_window_column_owned),
        (
            "window_column_callback_entered",
            metrics.vm_window_column_callback_entries,
        ),
        (
            "window_column_callback_returned",
            metrics.vm_window_column_callback_returns,
        ),
        (
            "window_column_published",
            metrics.vm_window_column_publications,
        ),
        ("table_select_owned", metrics.vm_table_select_owned),
        (
            "pairwise_callback_entered",
            metrics.vm_pairwise_callback_entries,
        ),
        (
            "pairwise_callback_returned",
            metrics.vm_pairwise_callback_returns,
        ),
        (
            "derived_contraction_callback_entered",
            metrics.vm_derived_contraction_callback_entries,
        ),
        (
            "derived_contraction_callback_returned",
            metrics.vm_derived_contraction_callback_returns,
        ),
        (
            "derived_contraction_published",
            metrics.vm_derived_contraction_publications,
        ),
        ("grade_callback_entered", metrics.vm_grade_callback_entries),
        ("grade_callback_returned", metrics.vm_grade_callback_returns),
        ("grade_published", metrics.vm_grade_publications),
        (
            "partial_context_callback_entered",
            metrics.vm_partial_context_callback_entries,
        ),
        (
            "partial_context_callback_returned",
            metrics.vm_partial_context_callback_returns,
        ),
        (
            "partial_context_published",
            metrics.vm_partial_context_publications,
        ),
        ("pairwise_published", metrics.vm_pairwise_publications),
        (
            "sequence_applicative_callback_entered",
            metrics.vm_sequence_applicative_callback_entries,
        ),
        (
            "sequence_applicative_callback_returned",
            metrics.vm_sequence_applicative_callback_returns,
        ),
        (
            "sequence_applicative_published",
            metrics.vm_sequence_applicative_publications,
        ),
        (
            "cell_map_callback_entered",
            metrics.vm_cell_map_callback_entries,
        ),
        (
            "cell_map_callback_returned",
            metrics.vm_cell_map_callback_returns,
        ),
        ("cell_map_published", metrics.vm_cell_map_publications),
        (
            "axis_reduction_callback_entered",
            metrics.vm_axis_reduction_callback_entries,
        ),
        (
            "axis_reduction_callback_returned",
            metrics.vm_axis_reduction_callback_returns,
        ),
        (
            "axis_reduction_published",
            metrics.vm_axis_reduction_publications,
        ),
        (
            "multi_input_callback_entered",
            metrics.vm_multi_input_callback_entries,
        ),
        (
            "multi_input_callback_returned",
            metrics.vm_multi_input_callback_returns,
        ),
        ("multi_input_published", metrics.vm_multi_input_publications),
        ("table_reshape_owned", metrics.vm_table_reshape_owned),
        (
            "table_reshape_callback_entered",
            metrics.vm_table_reshape_callback_entries,
        ),
        (
            "table_reshape_callback_returned",
            metrics.vm_table_reshape_callback_returns,
        ),
        (
            "table_reshape_published",
            metrics.vm_table_reshape_publications,
        ),
        (
            "table_select_callback_entered",
            metrics.vm_table_select_callback_entries,
        ),
        (
            "table_select_callback_returned",
            metrics.vm_table_select_callback_returns,
        ),
        (
            "table_select_published",
            metrics.vm_table_select_publications,
        ),
        ("record_update_owned", metrics.vm_record_update_owned),
        (
            "record_update_callback_entered",
            metrics.vm_record_update_callback_entries,
        ),
        (
            "record_update_callback_returned",
            metrics.vm_record_update_callback_returns,
        ),
        (
            "record_update_published",
            metrics.vm_record_update_publications,
        ),
        ("inclusive_scan_owned", metrics.vm_inclusive_scan_owned),
        (
            "inclusive_scan_published",
            metrics.vm_inclusive_scan_publications,
        ),
        (
            "inclusive_scan_callback_entered",
            metrics.vm_inclusive_scan_callback_entries,
        ),
        (
            "inclusive_scan_callback_returned",
            metrics.vm_inclusive_scan_callback_returns,
        ),
        ("sequence_reduce_owned", metrics.vm_sequence_reduce_owned),
        ("iterate_owned", metrics.vm_iterate_owned),
        ("iterate_published", metrics.vm_iterate_publications),
        (
            "iterate_callback_entered",
            metrics.vm_iterate_callback_entries,
        ),
        (
            "iterate_callback_returned",
            metrics.vm_iterate_callback_returns,
        ),
        (
            "sequence_reduce_published",
            metrics.vm_sequence_reduce_publications,
        ),
        (
            "sequence_reduce_callback_entered",
            metrics.vm_sequence_reduce_callback_entries,
        ),
        (
            "sequence_reduce_callback_returned",
            metrics.vm_sequence_reduce_callback_returns,
        ),
        ("sort_owned", metrics.vm_sort_owned),
        ("sort_published", metrics.vm_sort_publications),
    ] {
        witness["paths"][path] = json!(count);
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
        // Ingress decline and actual unsupported native continuation routes
        // are distinct facts. Neither is inferred from an arbitrary error.
        "unsupported_entries": usize::from(image_declined).saturating_add(metrics.vm_unsupported_routes),
        "static_unsupported_entries": usize::from(image_declined),
        "runtime_unsupported_entries": metrics.vm_unsupported_routes,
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
    fn qualification_feature_exports_require_their_executed_events() {
        use super::super::measure::Event;
        let counters = Counters::default();
        counters.record(Event::VmImageEntry);
        counters.record(Event::ScalarVmInstruction);
        // A selected legacy arm and prepared lexical frame cannot witness
        // whole-match orchestration or a host action actually being forced.
        counters.record(Event::VmMatchSelected);
        counters.record(Event::PrepareCall);
        counters.record(Event::VmOwnedJoin);
        counters.record(Event::VmRootActionConstructed);
        let mut row = record("embedding", counters.snapshot(), false);
        extend_vm_feature_paths(&mut row, counters.snapshot());
        for name in [
            "host_force",
            "finalize",
            "suspend",
            "shape_guard",
            "pattern_match",
            "typed_raise",
            "typed_propagation",
            "stream_pull",
            "native_callback",
            "native_kernel",
            "relational_kernel",
        ] {
            assert_eq!(row["paths"][name], 0, "{name}: {row}");
        }
        counters.record(Event::VmRaise);
        extend_vm_feature_paths(&mut row, counters.snapshot());
        assert_eq!(row["paths"]["typed_raise"], 1);
        assert_eq!(row["paths"]["typed_propagation"], 0);
        for (event, name) in [
            (Event::VmHostLeafEntered, "host_force"),
            (Event::VmFinalizationReturned, "finalize"),
            (Event::VmNestedActionConstructed, "suspend"),
            (Event::VmShapeCall, "shape_guard"),
            (Event::VmMatchDispatched, "pattern_match"),
            (Event::VmPropagate, "typed_propagation"),
            (Event::VmStreamPull, "stream_pull"),
            (Event::VmMapCallbackEnter, "native_callback"),
            (Event::VmNativeLeafCall, "native_kernel"),
            (Event::NucleusRelationalCall, "relational_kernel"),
        ] {
            counters.record(event);
            extend_vm_feature_paths(&mut row, counters.snapshot());
            assert!(row["paths"][name].as_u64().unwrap() > 0, "{name}: {row}");
        }
        counters.record(Event::VmJoinPublication);
        counters.record(Event::VmInertSuspension);
        extend_vm_feature_paths(&mut row, counters.snapshot());
        assert_eq!(row["paths"]["relational_kernel"], 2);
        assert_eq!(row["paths"]["suspend"], 2);
        // No invented proxies for proof obligations without an event ABI.
        assert_eq!(row["paths"]["tail_transfer"], 0);
    }

    #[test]
    fn runtime_refusal_counts_reconcile_without_leaking_to_another_evaluator() {
        use super::super::measure::Event;
        let caller = Counters::default();
        let nested = Counters::default();
        caller.record(Event::VmImageEntry);
        caller.record(Event::ScalarVmInstruction);
        caller.record(Event::VmUnsupportedRoute);
        let row = record("embedding", caller.snapshot(), false);
        assert_eq!(row["backend"], "vm");
        assert_eq!(row["static_unsupported_entries"], 0);
        assert_eq!(row["runtime_unsupported_entries"], 1);
        assert_eq!(row["unsupported_entries"], 1);
        let independent = record("embedding", nested.snapshot(), true);
        assert_eq!(independent["static_unsupported_entries"], 1);
        assert_eq!(independent["runtime_unsupported_entries"], 0);
        assert_eq!(independent["unsupported_entries"], 1);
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
