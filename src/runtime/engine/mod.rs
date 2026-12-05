//! Internal typed HIR interpreter: frames, closures, dispatch and host entry points.
use super::{function, resources, Function, RuntimeInput, VariantValue, V};
use crate::{
    hir::{
        CallableDescriptor, CallableDescriptors, Definition, DirectSlot, ExprId, HirProgram,
        LayoutId, LexicalSlots, Span,
    },
    resolve::SymbolId,
};
use std::{
    io::{BufRead, Write},
    rc::Rc,
};
mod application;
mod array_builder;
#[cfg(feature = "backend-audit")]
mod audit;
#[cfg(feature = "backend-audit")]
pub(crate) use audit::{
    execution_api_scope, record_authority_guard, record_cancellation_observed, ExecutionApi,
};
#[cfg(feature = "backend-audit")]
mod audit_trace;
#[cfg(feature = "backend-audit")]
#[doc(hidden)]
pub use audit::with_backend_audit_route;
#[cfg(feature = "backend-audit")]
pub(in crate::hir_eval) use audit_trace::Phase as ReferencePhase;
pub(in crate::hir_eval) mod call_args;
mod captures;
pub(in crate::hir_eval) use captures::LexicalEnv;
mod contexts;
mod continuatio;
pub(in crate::hir_eval) use continuatio::SeededPrefix;
mod control;
mod dictionary;
mod evidence;
mod execution;
mod frames;
mod host;
mod host_leaf;
mod initium;
mod kernel_call;
mod measure;
#[doc(hidden)]
pub use measure::ExecutionMetrics;
mod ordered;
mod primitives;
mod projected_sort;
mod scalar_vm;
mod shape;
#[doc(hidden)]
pub use scalar_vm::with_registrum;
pub(crate) use scalar_vm::VmPlanCache;

pub(super) use contexts::Suspension;
pub(super) use control::{error, invariant, succeeded, Control, Failure, R};
use evidence::FrameEvidence;
pub(super) use evidence::{fun_arg, inner_type, type_heap_bytes};
pub use host::{
    run, run_admitted_in_host, run_admitted_in_host_phase_detail, run_in_host,
    run_in_host_cancellation, run_with_host, run_with_host_cancellation, run_with_host_options,
    run_with_host_resource_metrics, run_with_io, run_with_options, run_with_output, view_entry,
    view_with_host, view_with_host_options, view_with_io, view_with_options, view_with_output,
    EvaluationStats, NumericalMetrics, PresentedOutput, ResourceMetrics, RuntimeLayouts,
    RuntimePhaseReport,
};
pub(crate) use host::{
    run_execution_measured_prevalidated, run_measured_prevalidated, run_options_prevalidated,
    run_phase_detail_prevalidated, run_phase_measured_prevalidated, run_profiled_prevalidated,
    run_with_host_cancellation_prevalidated, run_with_host_options_prevalidated,
    view_options_prevalidated, view_presented_with_host_options_prevalidated,
    view_timed_with_host_options_prevalidated, view_with_host_options_prevalidated,
};
pub(super) use primitives::operation_arity;

// Bounded virtual callback nesting keeps bulk leaf admission well within
// the ordinary physical stack bridge. This is not a source language limit.
pub(in crate::hir_eval) const NATIVE_LEAF_DEPTH_CEILING: u16 = 8;

#[derive(Default)]
struct Frame {
    parent: Option<LexicalEnv>,
    layout: LayoutId,
    ready: frames::BindingSlots,
    evidence: FrameEvidence,
}

struct ResourceWatermarks {
    peak_frames: usize,
    peak_expression_depth: u16,
}

pub(in crate::hir_eval) struct Eval<'a> {
    pub(in crate::hir_eval) p: &'a HirProgram,
    frames: frames::FrameArena,
    lexical_slots: Rc<LexicalSlots>,
    // Host code may independently re-admit this same immutable graph. An
    // active run must compare callable identities only within its own epoch.
    callable_descriptors: Option<Rc<CallableDescriptors>>,
    pub(in crate::hir_eval) input: &'a mut dyn RuntimeInput,
    pub(in crate::hir_eval) output: &'a mut dyn Write,
    pub(in crate::hir_eval) capabilities: crate::HostCapabilities,
    pub(in crate::hir_eval) stdin: &'a mut dyn BufRead,
    pub(in crate::hir_eval) args: &'a [String],
    pub(in crate::hir_eval) fuel: super::resources::WorkBudget,
    pub(in crate::hir_eval) depth: u16,
    pub(in crate::hir_eval) max_depth: u16,
    effects: u16,
    // Ordinary runs need no TLS/atomic read on each charged node.
    controlled: bool,
    native_stack_anchor: &'a u8,
    // Avoid repeated speculative work during checked ordered replay.
    suppress_dag: bool,
    pub(in crate::hir_eval) numerical_metrics: Option<NumericalMetrics>,
    resource_watermarks: Option<ResourceWatermarks>,
    execution_metrics: Option<&'a measure::Counters>,
    #[cfg(feature = "backend-audit")]
    reference_audit: Option<&'a audit::ReferenceAudit>,
    executable: Option<&'a scalar_vm::Images>,
    backend: super::ExecutionBackend,
    vm_startup_active: bool,
}

#[cfg(feature = "backend-audit")]
impl<'a> Eval<'a> {
    pub(in crate::hir_eval) fn trace_phase(
        &self,
        phase: ReferencePhase,
        origin: &'static str,
        continuation: &'static str,
    ) -> Option<audit_trace::PhaseScope<'a>> {
        self.reference_audit
            .and_then(audit::ReferenceAudit::trace)
            .map(|trace| trace.phase(phase, origin, continuation, false))
    }

    fn trace_stage(
        &self,
        stage: ReferencePhase,
        origin: &'static str,
        continuation: &'static str,
    ) -> Option<audit_trace::PhaseScope<'a>> {
        self.reference_audit
            .and_then(audit::ReferenceAudit::trace)
            .map(|trace| trace.phase(stage, origin, continuation, true))
    }
}

impl Eval<'_> {
    #[inline]
    fn record(&self, event: measure::Event) {
        if let Some(counters) = self.execution_metrics {
            counters.record(event);
        }
    }

    pub(super) fn record_owned_stream_pull(&self) {
        self.record(measure::Event::VmStreamPull);
    }

    /// Opaque native calls are synchronous Rust bridges; they cannot be
    /// trampolined as if they were ordinary checked user tail transfers.
    /// Bound *additional* native stack use since host entry, leaving room
    /// for constructing the diagnostic and unwinding. This is not an OS
    /// stack-size probe; embeddings must provide ordinary native headroom.
    fn check_native_bridge(&self, span: Span) -> R<()> {
        const BRIDGE_BYTES: usize = 384 * 1024;
        if self.native_stack_used() > BRIDGE_BYTES {
            return Err(error(
                span,
                "native callback or action stack safety limit exceeded",
            ));
        }
        Ok(())
    }

    #[inline]
    fn native_stack_used(&self) -> usize {
        let here = 0u8;
        let anchor = std::ptr::from_ref(self.native_stack_anchor).addr();
        let current = std::ptr::from_ref(std::hint::black_box(&here)).addr();
        current.abs_diff(anchor)
    }

    pub(in crate::hir_eval) fn native_leaf_headroom(&self) -> bool {
        // The bounded DAG can replace nested expression frames; leave room
        // for the ordinary paths and a native leaf dispatch. Do not classify
        // physically deep embedding/recursion as a virtual scalar kernel.
        self.depth <= NATIVE_LEAF_DEPTH_CEILING
            && self.effects <= 2
            && self.native_stack_used() <= 64 * 1024
    }

    fn enter_expression(&mut self, span: Span) -> R<()> {
        self.tick(span)?;
        if self.depth >= self.max_depth {
            return Err(error(
                span,
                format!(
                    "prototype nesting or recursion limit ({}) exceeded",
                    self.max_depth
                ),
            ));
        }
        self.depth += 1;
        if let Some(watermarks) = &mut self.resource_watermarks {
            watermarks.peak_expression_depth = watermarks.peak_expression_depth.max(self.depth);
        }
        Ok(())
    }

    fn with_expression<T>(&mut self, span: Span, run: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        self.enter_expression(span)?;
        let result = run(self);
        self.depth -= 1;
        result
    }

    fn entry_layout(&self, body: ExprId, span: Span) -> R<LayoutId> {
        self.lexical_slots
            .entry(body)
            .ok_or_else(|| invariant(span, "checked lexical entry layout is absent"))
    }

    fn block_layout(&self, expr: ExprId, span: Span) -> R<LayoutId> {
        self.lexical_slots
            .block(expr)
            .ok_or_else(|| invariant(span, "checked lexical block layout is absent"))
    }

    fn binding_index(&self, env: usize, symbol: SymbolId, span: Span) -> R<usize> {
        self.lexical_slots
            .binding(symbol)
            .filter(|slot| slot.layout == self.frames[env].layout)
            .map(|slot| slot.index)
            .ok_or_else(|| invariant(span, "checked binding is not in the active lexical layout"))
    }

    fn prepare_binding(&mut self, env: usize, symbol: SymbolId, span: Span) -> R<()> {
        let index = self.binding_index(env, symbol, span)?;
        self.prepare_slot(env, index, span)
    }

    #[inline(always)]
    fn prepare_slot(&mut self, env: usize, index: usize, span: Span) -> R<()> {
        let frame = &mut self.frames[env];
        frame
            .ready
            .prepare(index, self.lexical_slots.width(frame.layout))
            .map_err(|why| error(span, why))
    }

    fn put(&mut self, env: usize, symbol: SymbolId, value: V, span: Span) -> R<()> {
        let index = self.binding_index(env, symbol, span)?;
        self.put_slot(env, index, value, span)
    }

    fn put_slot(&mut self, env: usize, index: usize, value: V, span: Span) -> R<()> {
        let frame = &mut self.frames[env];
        frame
            .ready
            .put(index, self.lexical_slots.width(frame.layout), value)
            .map_err(|why| error(span, why))
    }

    pub(in crate::hir_eval) fn ready_numeric(&self, env: usize, symbol: SymbolId) -> Option<&V> {
        self.record(measure::Event::LexicalLookup);
        self.lookup_binding(env, symbol)
    }

    /// Site-less native references and captured bindings resolve their admitted
    /// symbol address once, then locate the owner among live lexical parents.
    /// No frame stores a hash table. Owned snapshots end the lexical parent
    /// walk; linked closures use the established fallback.
    fn lookup_binding(&self, env: usize, symbol: SymbolId) -> Option<&V> {
        self.lookup_binding_at_most(env, symbol, usize::MAX)
    }

    fn lookup_binding_at_most(
        &self,
        mut env: usize,
        symbol: SymbolId,
        max_probes: usize,
    ) -> Option<&V> {
        self.record(measure::Event::LexicalSymbolLookup);
        let slot = self.lexical_slots.binding(symbol)?;
        if slot.layout == LayoutId::ROOT {
            return self.frames[0].ready.get(slot.index);
        }
        for _ in 0..max_probes {
            let frame = self.frames.get(env)?;
            self.record(measure::Event::LexicalProbe);
            if frame.layout == slot.layout {
                return frame.ready.get(slot.index);
            }
            env = match frame.parent.as_ref()? {
                LexicalEnv::Linked(parent) => *parent,
                LexicalEnv::Owned(capture) => {
                    if let Some(value) = capture.get(symbol) {
                        return Some(value);
                    }
                    0
                }
            };
        }
        None
    }

    fn load_at(&self, env: usize, expr: ExprId, symbol: SymbolId, span: Span) -> R<V> {
        self.record(measure::Event::LexicalLookup);
        let value = match self.lexical_slots.read(expr) {
            Some(DirectSlot::Root(index)) => {
                self.record(measure::Event::LexicalSlotRead);
                self.frames[0].ready.get(index)
            }
            Some(DirectSlot::Current(index)) => {
                self.record(measure::Event::LexicalSlotRead);
                self.frames[env].ready.get(index)
            }
            None => self.lookup_binding(env, symbol),
        };
        self.loaded(value, span)
    }

    fn load_current_slot(&self, env: usize, index: usize, span: Span) -> R<V> {
        self.record(measure::Event::LexicalLookup);
        self.record(measure::Event::LexicalSlotRead);
        self.loaded(self.frames[env].ready.get(index), span)
    }

    fn load(&self, env: usize, symbol: SymbolId, span: Span) -> R<V> {
        self.loaded(self.ready_numeric(env, symbol), span)
    }

    fn loaded(&self, value: Option<&V>, span: Span) -> R<V> {
        value
            .map(|value| {
                self.record(measure::Event::LexicalClone);
                value.clone()
            })
            .ok_or_else(|| error(span, "value used before initialization"))
    }
    fn define_fun(&mut self, d: &Definition, env: usize) -> R<()> {
        self.prepare_binding(env, d.symbol, d.span)?;
        let callable = self.user_function(d.body, LexicalEnv::Linked(env), d.span)?;
        self.put(env, d.symbol, callable, d.span)
    }

    fn callable_descriptor(&self, body: ExprId) -> Option<Rc<CallableDescriptor>> {
        self.callable_descriptors.as_ref()?.get(&body).cloned()
    }

    fn user_function(&self, body: ExprId, env: LexicalEnv, span: Span) -> R<V> {
        let descriptor = self
            .callable_descriptor(body)
            .ok_or_else(|| invariant(span, "admitted callable descriptor is unavailable"))?;
        self.record(measure::Event::UserClosure);
        Ok(function(Function::User { descriptor, env }))
    }
    fn make_variant(&mut self, id: SymbolId, fields: Vec<V>, span: Span) -> R<V> {
        let info = self
            .p
            .constructors
            .get(&id)
            .ok_or_else(|| invariant(span, "checked constructor identity is absent"))?;
        if fields.len() != info.payload.len() {
            return Err(invariant(span, "checked constructor payload arity differs"));
        }
        let name = info.name.clone();
        let depth = super::value::depth::nominal_depth(&fields, || self.tick(span))?
            .ok_or_else(|| error(span, "recursive nominal value nesting limit exceeded"))?;
        let fields =
            resources::SharedValues::try_collect(fields.len(), span, fields.into_iter().map(Ok))?;
        Ok(V::Variant(Rc::new(VariantValue {
            constructor: id,
            name,
            depth,
            fields,
        })))
    }
    pub(in crate::hir_eval) fn tick(&mut self, span: Span) -> R<()> {
        self.charge_work(1, span)
    }
    pub(in crate::hir_eval) fn charge_work(&mut self, units: usize, span: Span) -> R<()> {
        if self.controlled {
            super::cancellation::checkpoint(span)?;
        }
        self.fuel
            .charge(units)
            .map_err(|message| error(span, message))
    }
}
