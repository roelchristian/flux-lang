//! Developer-only execution witness. Sidecar output is neither a Flux effect
//! nor part of its authority, resources, diagnostics or backend selection.
use super::measure::{Counters, ExecutionMetrics};
use serde_json::{json, Value};
use std::{cell::Cell, fs::OpenOptions, io::Write, path::PathBuf};

thread_local! {
    static ROUTE: Cell<&'static str> = const { Cell::new("embedding") };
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

pub(super) struct Request {
    route: &'static str,
    path: PathBuf,
}

impl Request {
    pub(super) fn current() -> Option<Self> {
        let path = std::env::var_os("FLUX_BACKEND_AUDIT")?;
        if path.is_empty() {
            return None;
        }
        Some(Self {
            route: ROUTE.get(),
            path: path.into(),
        })
    }

    pub(super) fn observe(self, counters: &Counters, image_declined: bool) -> Observation<'_> {
        Observation {
            request: self,
            counters,
            image_declined,
        }
    }
}

pub(super) struct Observation<'a> {
    request: Request,
    counters: &'a Counters,
    image_declined: bool,
}

impl Drop for Observation<'_> {
    fn drop(&mut self) {
        // A panic or invariant in the host is not a completed observation.
        if std::thread::panicking() {
            return;
        }
        let mut row = record(
            self.request.route,
            self.counters.snapshot(),
            self.image_declined,
        )
        .to_string();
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
    let backend = match (metrics.hir_dispatches, metrics.scalar_vm_instructions) {
        (0, 0) => "none",
        (_, 0) => "hir",
        (0, _) => "vm",
        (_, _) => "mixed",
    };
    json!({
        "schema": 1,
        "route": route,
        "backend": backend,
        "image_entries": metrics.vm_image_entries,
        "vm_instructions": metrics.scalar_vm_instructions,
        // Count actual HIR node dispatches, including any HIR callback.
        "hir_eval_entries": metrics.hir_dispatches,
        "hir_fallback_entries": metrics.hir_fallback_dispatches,
        // A requested image that declined all lowering. Partial lowering is
        // reported by the actual fallbacks above, not by planned node counts.
        "unsupported_entries": usize::from(image_declined),
        "paths": {
            "scalar": metrics.scalar_vm_instructions,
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
