//! Host I/O adapters for evaluation and REPL inspection.
use super::{
    control::{uncaught, Control},
    measure::{Counters, ExecutionMetrics},
    scalar_vm::RootExecution,
    Eval,
};
use crate::{
    eval::Output,
    hir::{ExecutionIr, HirProgram, Span},
    hir_eval::{
        cancellation, error, inspect, invariant, phase_detail, resources,
        value::presentation::present, wide, CancellationToken, ExecutionBackend, FsInput,
        PresentationOptions, RuntimeInput, RuntimeOptions, RuntimePhaseDetail, R, V,
    },
    Error, HostCapabilities, HostEnvironment,
};
use num_traits::ToPrimitive;
use std::{
    io::{BufRead, Write},
    time::{Duration, Instant},
};

/// Counters measured by the typed evaluator, independent of presentation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EvaluationStats {
    /// Actual logical work debited against the configured budget.
    pub work_used: usize,
    pub work_limit: usize,
    /// Lexical frames retained by the completed evaluation, including root.
    pub frames: usize,
    /// Whether the typed evaluator was configured to permit optimized paths.
    pub optimized: bool,
    /// Peak simultaneous leased payload bytes, not the process's memory use.
    pub tracked_peak_bytes: Option<usize>,
}

/// One evaluated value and its presentation timings. Explicit I/O was
/// streamed to the caller's supplied sink, not captured or replayed here.
#[derive(Debug)]
pub struct PresentedOutput {
    pub value: String,
    pub evaluation: Duration,
    pub presentation: Duration,
    pub stats: EvaluationStats,
}

/// Optional counters from one checked evaluation. Tracked peak covers the
/// instrumented runtime allocator, not resident process memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NumericalMetrics {
    pub plan_candidates: usize,
    pub plan_fused: usize,
    pub plan_replayed: usize,
    pub work_units: usize,
    pub tracked_peak_bytes: usize,
    pub tracked_alloc_bytes: usize,
    pub fused_output_cells: usize,
}

/// Target-specific inline layout measurements; exclude heap contents,
/// allocator headers, bookkeeping, and padding in enclosing structures.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct RuntimeLayouts {
    pub value: (usize, usize),
    pub frame: (usize, usize),
    pub function: (usize, usize),
    pub callable_instance: (usize, usize),
    pub bound_args: (usize, usize),
    pub type_descriptor: (usize, usize),
    pub lexical_evidence: (usize, usize),
    pub action: (usize, usize),
    /// Label-and-value slot used by the native named-record fallback.
    pub record_field: (usize, usize),
    /// Value slot in a record with a separate shared layout.
    pub packed_record_field: (usize, usize),
    pub shared_values: (usize, usize),
    pub memory_reservation: (usize, usize),
}

impl RuntimeLayouts {
    fn measure() -> Self {
        use crate::{hir_eval::value, types::Type};
        const fn layout<T>() -> (usize, usize) {
            (size_of::<T>(), align_of::<T>())
        }
        Self {
            value: layout::<V>(),
            frame: layout::<super::Frame>(),
            function: layout::<value::Function>(),
            callable_instance: layout::<value::Fun>(),
            bound_args: layout::<value::BoundArgs>(),
            type_descriptor: layout::<Type>(),
            lexical_evidence: layout::<super::evidence::Instances>(),
            action: layout::<value::Action>(),
            record_field: layout::<(Box<str>, V)>(),
            packed_record_field: layout::<V>(),
            shared_values: layout::<resources::SharedValues<V>>(),
            memory_reservation: layout::<resources::MemoryReservation>(),
        }
    }
}

/// Resource measurements from one successful execution. The byte counters
/// describe instrumented reservations and admitted I/O, not process RSS.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct ResourceMetrics {
    pub work_units: usize,
    /// Live tracked bytes at completion, before the evaluator drops its state.
    pub tracked_live_bytes: usize,
    pub tracked_peak_bytes: usize,
    /// Cumulative admitted reservation bytes, not the number of allocations.
    pub tracked_cumulative_bytes: usize,
    pub retained_frames: usize,
    /// High-water count of live lexical frames, including root.
    pub peak_frames: usize,
    /// High-water evaluator expression depth, not native stack or action depth.
    pub peak_expression_depth: u16,
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub memory_breakdown: resources::ResourceMemoryBreakdown,
    pub allocation_events: resources::ResourceAllocationEvents,
    pub runtime_layouts: RuntimeLayouts,
}

/// Optional, developer-only attribution from one actual script execution.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct RuntimePhaseReport {
    /// Executable lowering, independent verification, startup-view admission
    /// and actual root selection. Absent when the backend does not request a VM.
    pub executable_admission: Option<Duration>,
    /// Host runtime scopes and evaluator creation, callable installation and
    /// eager initializers. Excludes executable admission above.
    pub runtime_startup: Duration,
    /// Root construction, execution and return, including native effects and
    /// their rendering. Final accounting and the host's `finish` (including
    /// entry exit-status handling) are excluded.
    pub root_execution: Duration,
    /// Additional exclusive intervals and occurrence counts, only in v2.
    pub detail: Option<RuntimePhaseDetail>,
    pub execution: Option<ExecutionMetrics>,
    pub numerical: Option<NumericalMetrics>,
}

#[derive(Default)]
struct RunObservation<'a> {
    options: RuntimeOptions,
    track_peak: bool,
    capabilities: Option<HostCapabilities>,
    numerical: Option<&'a mut NumericalMetrics>,
    resource: Option<&'a mut ResourceMetrics>,
    execution: Option<&'a Counters>,
    phases: Option<&'a mut RuntimePhaseReport>,
    cancellation: Option<&'a CancellationToken>,
}

fn evaluate(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    output: &mut dyn Write,
    options: RuntimeOptions,
) -> R<V> {
    evaluate_observed(
        program,
        input,
        stdin,
        args,
        output,
        RunObservation {
            options,
            ..Default::default()
        },
        |_| {},
    )
}

fn evaluate_observed(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    output: &mut dyn Write,
    observed: RunObservation<'_>,
    complete: impl FnOnce(&Eval<'_>),
) -> R<V> {
    #[cfg(feature = "backend-audit")]
    let execution_api = super::audit::take_execution_api();
    let RunObservation {
        mut options,
        track_peak,
        capabilities,
        numerical,
        resource,
        execution,
        mut phases,
        cancellation: token,
    } = observed;
    // Capture the request once for this evaluator. Host callbacks may run
    // independent executions under a different scoped request.
    let backend = ExecutionBackend::selected();
    let entry_span = program
        .entry
        .map_or_else(Span::default, |id| program.node(id).span);
    #[cfg(feature = "vm-only-qualification")]
    if backend != ExecutionBackend::Vm {
        return Err(error(
            entry_span,
            "VM-only qualification build requires the VM backend; HIR and Preview are unavailable",
        ));
    }
    let detailed = phases
        .as_ref()
        .is_some_and(|report| report.detail.is_some());
    let detail_scope = phase_detail::Scope::enter(detailed);
    if backend == ExecutionBackend::Vm {
        // Preserve host configuration and up-front cancellation precedence
        // even when VM admission would decline. This does not open a ledger
        // or consume the existing authored execution checkpoint.
        options.validate().map_err(Control::Fatal)?;
        if token.is_some_and(CancellationToken::is_cancelled) {
            return Err(error(entry_span, cancellation::CANCELLED));
        }
    }
    let admission_start = (phases.is_some() && backend.requests_vm()).then(Instant::now);
    let ir = ExecutionIr::from_prepared(program);
    let vm_plan = if backend == ExecutionBackend::Vm {
        super::scalar_vm::explicit_plan(ir, entry_span)?
    } else {
        None
    };
    let preview = if backend == ExecutionBackend::Preview {
        super::scalar_vm::admit(program, backend)?
    } else {
        None
    };
    let executable = vm_plan
        .as_ref()
        .map(|plan| plan.images())
        .or(preview.as_ref());
    let startup = match executable {
        Some(images) => images.startup(ir)?,
        None => None,
    };
    let root = RootExecution::select(program.entry, executable, backend);
    if let Some(report) = phases.as_deref_mut() {
        report.executable_admission = admission_start.map(|start| start.elapsed());
    }
    let unsupported = if backend == ExecutionBackend::Vm {
        // An executable island does not prove ownership of startup or entry.
        // Decline unowned execution before any authored work or host I/O.
        let mut unsupported = None;
        if startup.is_none() {
            let eager = program
                .groups
                .iter()
                .flatten()
                .find(|def| def.formals.is_empty());
            unsupported = eager.map(|def| {
                (
                    def.span,
                    "VM backend cannot own an eager initializer in this program",
                )
            });
        }
        if let (None, RootExecution::Reference(entry)) = (unsupported, root) {
            unsupported = Some((
                program.node(entry).span,
                "VM backend cannot own this program entry",
            ));
        }
        unsupported
    } else {
        None
    };
    #[cfg(feature = "backend-audit")]
    let request = super::audit::Request::current().map_err(|why| error(entry_span, why))?;
    #[cfg(feature = "backend-audit")]
    let reference_audit = request.as_ref().and_then(super::audit::Request::reference);
    #[cfg(feature = "backend-audit")]
    let audit_counters = (request.is_some() && execution.is_none()).then(Counters::default);
    #[cfg(feature = "backend-audit")]
    let execution = execution.or(audit_counters.as_ref());
    #[cfg(feature = "backend-audit")]
    let evidence = request
        .as_ref()
        .map(|_| super::audit::ExecutionEvidence::new(execution_api));
    #[cfg(feature = "backend-audit")]
    let _execution_scope = super::audit::ExecutionScope::enter(evidence.as_ref());
    #[cfg(feature = "backend-audit")]
    let _audit = request.map(|request| {
        request.observe(
            execution.expect("audit counters when requested"),
            if backend == ExecutionBackend::Vm {
                unsupported.is_some()
            } else {
                backend.requests_vm() && executable.is_none()
            },
            reference_audit.as_ref(),
            evidence.as_ref(),
        )
    });
    if let Some((span, reason)) = unsupported {
        return Err(error(span, reason));
    }
    if let Some(plan) = &vm_plan {
        // Ingress has claimed startup and the root. Do not retain a partial
        // executable that strict execution would refuse.
        plan.remember();
    }
    detail_scope.stage(phase_detail::Stage::Startup);
    let startup_start = phases.is_some().then(Instant::now);
    // Install even for ordinary nested runs, so their execution is isolated
    // from a calling host's unrelated token.
    let _io = crate::hir_eval::io_budget::Scope::enter();
    let _record_layouts = crate::hir_eval::value::RecordLayoutScope::enter();
    let _cancellation = cancellation::Scope::enter(token);
    if token.is_some() {
        // Until the speculative kernels support in-flight checkpoints and a
        // distinct non-replay cancellation path, controlled runs stay generic.
        options.optimize = false;
    }
    let scope = if resource.is_some() {
        resources::enter_profiled(options)
    } else if track_peak || numerical.is_some() {
        resources::enter_measured(options, true)
    } else {
        resources::enter(options)
    }
    .map_err(Control::Fatal)?;
    #[cfg(feature = "backend-audit")]
    let _logical_charges = _audit
        .as_ref()
        .and_then(|audit| audit.logical_scope(|| scope.work(), options.resources.max_work));
    cancellation::checkpoint(entry_span)?;
    let native_stack_anchor = 0u8;
    let mut eval = Eval {
        native_stack_anchor: &native_stack_anchor,
        p: program,
        frames: super::frames::FrameArena::new(),
        lexical_slots: program
            .lexical_slots()
            .ok_or_else(|| super::invariant(entry_span, "checked lexical slot plan is absent"))?,
        callable_descriptors: program.callable_descriptors(),
        input,
        capabilities: capabilities.unwrap_or(HostCapabilities::ALL),
        stdin,
        args,
        output,
        fuel: scope.work(),
        depth: 0,
        max_depth: options.resources.max_depth,
        effects: 0,
        suppress_dag: false,
        execution_metrics: execution,
        #[cfg(feature = "backend-audit")]
        reference_audit: reference_audit.as_ref(),
        executable,
        backend,
        vm_startup_active: false,
        controlled: token.is_some(),
        numerical_metrics: numerical.is_some().then(NumericalMetrics::default),
        resource_watermarks: resource.is_some().then_some(super::ResourceWatermarks {
            peak_frames: 1,
            peak_expression_depth: 0,
        }),
    };
    #[cfg(feature = "backend-audit")]
    if let Some(evidence) = &evidence {
        evidence.begin();
    }
    {
        #[cfg(feature = "backend-audit")]
        let _stage = eval.trace_stage(
            super::ReferencePhase::EagerInitialization,
            "host.startup",
            "initializer",
        );
        if let Some((image, startup)) = startup {
            super::initium::execute(&mut eval, image, &startup)?;
        } else {
            // Type-directed contextual calls are not in the authored SCC graph.
            // Install the independently admitted callable shells without evaluating
            // any of their bodies, then keep the lexical initializer order intact.
            let early = program.early_callables();
            if let Some(plan) = &early {
                for &(group, slot) in &plan.positions {
                    let def = &program.groups[group][slot];
                    cancellation::checkpoint(def.span)?;
                    eval.define_fun(def, 0)?;
                }
            }
            for group in &program.groups {
                for d in group {
                    if !d.formals.is_empty()
                        && !early
                            .as_ref()
                            .is_some_and(|plan| plan.symbols.contains(&d.symbol))
                    {
                        eval.define_fun(d, 0)?;
                    }
                }
                for d in group {
                    if d.formals.is_empty() {
                        eval.prepare_binding(0, d.symbol, d.span)?;
                        let v = eval.eval(d.body, 0)?;
                        eval.put(0, d.symbol, v, d.span)?;
                    }
                }
            }
        }
    }
    // Share the boundary timestamp when enabled, without reading the
    // clock at all for ordinary and paired benchmark executions.
    let root_start = startup_start.map(|start| {
        let bound = Instant::now();
        if let Some(report) = phases.as_deref_mut() {
            report.runtime_startup = bound.duration_since(start);
        }
        bound
    });
    detail_scope.stage(phase_detail::Stage::Root);
    let value = match root {
        RootExecution::Absent => V::Unit,
        RootExecution::OwnedAction {
            source,
            image,
            function,
        } => {
            #[cfg(feature = "backend-audit")]
            let _stage = eval.trace_stage(
                super::ReferencePhase::RootForce,
                "host.verified_root",
                "root_action",
            );
            super::scalar_vm::run_closed_root_action(&mut eval, image, function, source)?
        }
        RootExecution::NonAction {
            source,
            image,
            function,
        } => {
            // Evaluate before checking the entry contract: faults in this
            // authored expression outrank the non-action diagnostic.
            let mark = eval.frames.len();
            let value = super::scalar_vm::run(&mut eval, image, function, 0, (mark, 0))?;
            eval.reject_non_action_entry(value, program.node(source).span)?
        }
        RootExecution::Reference(id) => {
            let v = {
                #[cfg(feature = "backend-audit")]
                let _stage = eval.trace_stage(
                    super::ReferencePhase::RootConstruction,
                    "host.root_value",
                    "root_expression",
                );
                eval.eval(id, 0)?
            };
            #[cfg(feature = "backend-audit")]
            let _stage = eval.trace_stage(
                super::ReferencePhase::RootForce,
                "host.reference_force",
                "root_action",
            );
            eval.record(super::measure::Event::HirRootActionEntry);
            eval.execute(v, program.node(id).span)?
        }
    };
    let settle_start = root_start.map(|start| {
        let bound = Instant::now();
        if let Some(report) = phases.as_deref_mut() {
            report.root_execution = bound.duration_since(start);
        }
        bound
    });
    detail_scope.stage(phase_detail::Stage::Settlement);
    #[cfg(feature = "backend-audit")]
    let _stage = eval.trace_stage(
        super::ReferencePhase::Finalization,
        "host.completion",
        "root_return",
    );
    cancellation::checkpoint(entry_span)?;
    if let (Some(report), Some(mut counters)) = (numerical, eval.numerical_metrics) {
        counters.work_units = options.resources.max_work - eval.fuel.remaining();
        (counters.tracked_peak_bytes, counters.tracked_alloc_bytes) = scope.tracked_memory();
        *report = counters;
    }
    if let (Some(report), Some(watermarks)) = (resource, &eval.resource_watermarks) {
        let io = crate::hir_eval::io_budget::metrics();
        let (tracked_peak_bytes, tracked_cumulative_bytes) = scope.tracked_memory();
        *report = ResourceMetrics {
            work_units: options.resources.max_work - eval.fuel.remaining(),
            tracked_live_bytes: scope.tracked_live_bytes(),
            tracked_peak_bytes,
            tracked_cumulative_bytes,
            retained_frames: eval.frames.len(),
            peak_frames: watermarks.peak_frames,
            peak_expression_depth: watermarks.peak_expression_depth,
            memory_breakdown: scope.reservation_breakdown(),
            allocation_events: scope.allocation_events(),
            runtime_layouts: RuntimeLayouts::measure(),
            input_bytes: io.input_bytes,
            output_bytes: io.output_bytes,
        };
    }
    complete(&eval);
    if let (Some(report), Some(start), Some(mut detail)) =
        (phases, settle_start, detail_scope.detail())
    {
        detail.retained_executable_plans = usize::from(
            program
                .lexical_slots()
                .is_some_and(|generation| program.vm_plan.contains_generation(&generation)),
        );
        detail.runtime_settlement = start.elapsed();
        detail.executable_preparation = report
            .executable_admission
            .unwrap_or_default()
            .saturating_sub(detail.executable_lowering)
            .saturating_sub(detail.executable_verification);
        report.detail = Some(detail);
    }
    Ok(value)
}

/// Execute using injected files and output; line input is EOF and arguments are empty.
pub fn run_with_io(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    sink: &mut dyn Write,
) -> Result<Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    run_with_host(program, input, &mut std::io::empty(), &[], sink)
}

/// Execute with explicit host file input, line input, script arguments, and output.
pub fn run_with_host(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
) -> Result<Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    run_with_host_options(program, input, stdin, args, sink, RuntimeOptions::default())
}

/// Execute a checked program with explicit host resources and optimization policy.
pub fn run_with_host_options(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
) -> Result<Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    crate::hir::validate(program)?;
    run_with_host_options_prevalidated(program, input, stdin, args, sink, options)
}

/// Execute a checked program with a host cancellation signal.
///
/// This opt-in entry point uses generic checked execution. Cancellation is
/// fatal and remains distinct from a Flux result. Synchronous host calls
/// cannot be interrupted in flight; completed effects are not rolled back.
pub fn run_with_host_cancellation(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
    token: &CancellationToken,
) -> Result<Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    crate::hir::validate(program)?;
    run_with_host_cancellation_prevalidated(program, input, stdin, args, sink, options, token)
}

pub(crate) fn run_with_host_cancellation_prevalidated(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
    token: &CancellationToken,
) -> Result<Output, Error> {
    let value = evaluate_observed(
        program,
        input,
        stdin,
        args,
        sink,
        RunObservation {
            options,
            cancellation: Some(token),
            ..Default::default()
        },
        |_| {},
    )
    .map_err(Control::into_error)?;
    finish(program, value)
}

/// Execute independently validated HIR using only the supplied host grants.
pub fn run_in_host(
    program: &HirProgram,
    host: HostEnvironment<'_>,
    options: RuntimeOptions,
) -> Result<Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    run_admitted_in_host(
        crate::hir::ExecutionIr::admit(program)?,
        host,
        options,
        None,
    )
}

/// Execute restricted HIR with the host's fatal cancellation token.
pub fn run_in_host_cancellation(
    program: &HirProgram,
    host: HostEnvironment<'_>,
    options: RuntimeOptions,
    token: &CancellationToken,
) -> Result<Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    run_admitted_in_host(
        crate::hir::ExecutionIr::admit(program)?,
        host,
        options,
        Some(token),
    )
}

/// Execute an admitted, immutable graph with explicit host grants.
/// Uses the scoped [ExecutionBackend] selection.
pub fn run_admitted_in_host(
    program: crate::hir::ExecutionIr<'_>,
    host: HostEnvironment<'_>,
    options: RuntimeOptions,
    token: Option<&CancellationToken>,
) -> Result<Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Admitted);
    run_in_host_prevalidated(program.program(), host, options, token)
}

fn run_in_host_prevalidated(
    program: &HirProgram,
    host: HostEnvironment<'_>,
    options: RuntimeOptions,
    token: Option<&CancellationToken>,
) -> Result<Output, Error> {
    let value = evaluate_observed(
        program,
        host.files,
        host.stdin,
        host.arguments,
        host.stdout,
        RunObservation {
            options,
            capabilities: Some(host.capabilities),
            cancellation: token,
            ..Default::default()
        },
        |_| {},
    )
    .map_err(Control::into_error)?;
    finish(program, value)
}

pub(crate) fn run_with_host_options_prevalidated(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
) -> Result<Output, Error> {
    let value =
        evaluate(program, input, stdin, args, sink, options).map_err(Control::into_error)?;
    finish(program, value)
}

pub(crate) fn run_measured_prevalidated(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
) -> Result<(Output, NumericalMetrics), Error> {
    let mut report = NumericalMetrics::default();
    let value = evaluate_observed(
        program,
        input,
        stdin,
        args,
        sink,
        RunObservation {
            options,
            numerical: Some(&mut report),
            ..Default::default()
        },
        |_| {},
    )
    .map_err(Control::into_error)?;
    Ok((finish(program, value)?, report))
}

pub(crate) fn run_execution_measured_prevalidated(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
    also_numerical: bool,
) -> Result<(Output, ExecutionMetrics, Option<NumericalMetrics>), Error> {
    let execution = Counters::default();
    let mut numerical = also_numerical.then(NumericalMetrics::default);
    let value = evaluate_observed(
        program,
        input,
        stdin,
        args,
        sink,
        RunObservation {
            options,
            numerical: numerical.as_mut(),
            execution: Some(&execution),
            ..Default::default()
        },
        |_| {},
    )
    .map_err(Control::into_error)?;
    Ok((finish(program, value)?, execution.snapshot(), numerical))
}

pub(crate) fn run_phase_measured_prevalidated(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
    metrics: (bool, bool),
) -> Result<(Output, RuntimePhaseReport), Error> {
    run_host_phases(
        program,
        HostEnvironment {
            files: input,
            stdin,
            arguments: args,
            stdout: sink,
            capabilities: HostCapabilities::ALL,
        },
        options,
        None,
        (metrics, false),
    )
}

pub(crate) fn run_phase_detail_prevalidated(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
    metrics: (bool, bool),
) -> Result<(Output, RuntimePhaseReport), Error> {
    run_host_phases(
        program,
        HostEnvironment {
            files: input,
            stdin,
            arguments: args,
            stdout: sink,
            capabilities: HostCapabilities::ALL,
        },
        options,
        None,
        (metrics, true),
    )
}

/// Observe an already admitted graph without re-admitting it or changing its
/// current host, backend, or cancellation policy.
#[doc(hidden)]
pub fn run_admitted_in_host_phase_detail(
    program: ExecutionIr<'_>,
    host: HostEnvironment<'_>,
    options: RuntimeOptions,
    token: Option<&CancellationToken>,
) -> Result<(Output, RuntimePhaseReport), Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Admitted);
    run_host_phases(
        program.program(),
        host,
        options,
        token,
        ((false, false), true),
    )
}

fn run_host_phases(
    program: &HirProgram,
    host: HostEnvironment<'_>,
    options: RuntimeOptions,
    cancellation: Option<&CancellationToken>,
    ((measure_execution, measure_numerical), detailed): ((bool, bool), bool),
) -> Result<(Output, RuntimePhaseReport), Error> {
    let execution = measure_execution.then(Counters::default);
    let mut numerical = measure_numerical.then(NumericalMetrics::default);
    let mut report = RuntimePhaseReport {
        detail: detailed.then(RuntimePhaseDetail::default),
        ..RuntimePhaseReport::default()
    };
    let value = evaluate_observed(
        program,
        host.files,
        host.stdin,
        host.arguments,
        host.stdout,
        RunObservation {
            options,
            capabilities: Some(host.capabilities),
            numerical: numerical.as_mut(),
            execution: execution.as_ref(),
            phases: Some(&mut report),
            cancellation,
            ..Default::default()
        },
        |_| {},
    )
    .map_err(Control::into_error)?;
    let finish_start = detailed.then(Instant::now);
    let output = finish(program, value)?;
    if let (Some(detail), Some(start)) = (&mut report.detail, finish_start) {
        detail.runtime_settlement += start.elapsed();
    }
    report.execution = execution.as_ref().map(Counters::snapshot);
    report.numerical = numerical;
    Ok((output, report))
}

/// Execute checked HIR exactly once; emit effects through the supplied host
/// and return the same status or authored error as ordinary execution.
pub fn run_with_host_resource_metrics(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
) -> Result<(Output, ResourceMetrics), Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    crate::hir::validate(program)?;
    run_profiled_prevalidated(program, input, stdin, args, sink, options)
}

pub(crate) fn run_profiled_prevalidated(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
) -> Result<(Output, ResourceMetrics), Error> {
    let mut report = ResourceMetrics::default();
    let value = evaluate_observed(
        program,
        input,
        stdin,
        args,
        sink,
        RunObservation {
            options,
            resource: Some(&mut report),
            ..Default::default()
        },
        |_| {},
    )
    .map_err(Control::into_error)?;
    Ok((finish(program, value)?, report))
}

fn finish(program: &HirProgram, mut value: V) -> Result<Output, Error> {
    let span = program
        .entry
        .map(|id| program.node(id).span)
        .unwrap_or_default();
    if let V::Outcome(v) = value {
        value = match v {
            Ok(v) => v.as_ref().clone(),
            Err(f) => return Err(uncaught(program, &f)),
        };
    }
    let status = match value {
        V::Unit => 0,
        V::Wide(_) => wide::integral(&value)
            .ok()
            .and_then(|n| n.to_u8())
            .ok_or_else(|| error(span, "entry exit status must be from 0 to 255").into_error())?,
        V::Exact(n) if n.denominator() == 1 => u8::try_from(n.numerator())
            .map_err(|_| error(span, "entry exit status must be from 0 to 255").into_error())?,
        _ => {
            return Err(
                invariant(span, "entry must return unit or a natural exit status").into_error(),
            )
        }
    };
    Ok(Output {
        stdout: String::new(),
        status,
    })
}
pub fn run_with_output(program: &HirProgram, sink: &mut dyn Write) -> Result<Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    run_with_io(program, &mut FsInput, sink)
}

pub fn run(program: &HirProgram) -> Result<Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    run_with_options(program, RuntimeOptions::default())
}

/// Execute with captured stdout and explicit runtime options.
pub fn run_with_options(program: &HirProgram, options: RuntimeOptions) -> Result<Output, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    crate::hir::validate(program)?;
    run_options_prevalidated(program, options)
}

pub(crate) fn run_options_prevalidated(
    program: &HirProgram,
    options: RuntimeOptions,
) -> Result<Output, Error> {
    let mut sink = Vec::new();
    let mut out = run_with_host_options_prevalidated(
        program,
        &mut FsInput,
        &mut std::io::empty(),
        &[],
        &mut sink,
        options,
    )?;
    out.stdout = String::from_utf8(sink)
        .map_err(|_| invariant(Span::default(), "output sink was not UTF-8").into_error())?;
    Ok(out)
}

/// Inspect an entry with EOF line input and no script arguments.
pub fn view_with_io(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    sink: &mut dyn Write,
) -> Result<crate::eval::ReplOutput, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    view_with_host(program, input, &mut std::io::empty(), &[], sink)
}

/// Inspect an entry using explicit host streams and script arguments.
pub fn view_with_host(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
) -> Result<crate::eval::ReplOutput, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    view_with_host_options(program, input, stdin, args, sink, RuntimeOptions::default())
}

/// Inspect an entry with explicit host resources and optimization policy.
pub fn view_with_host_options(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
) -> Result<crate::eval::ReplOutput, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    crate::hir::validate(program)?;
    view_with_host_options_prevalidated(program, input, stdin, args, sink, options)
}

pub(crate) fn view_with_host_options_prevalidated(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
) -> Result<crate::eval::ReplOutput, Error> {
    let value =
        evaluate(program, input, stdin, args, sink, options).map_err(Control::into_error)?;
    Ok(crate::eval::ReplOutput {
        value: inspect(&value),
        stdout: String::new(),
    })
}

fn view_rendered_with_host_options_prevalidated(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: (RuntimeOptions, bool),
    render: impl FnOnce(&V) -> String,
) -> Result<PresentedOutput, Error> {
    let mut stats = EvaluationStats {
        work_limit: options.0.resources.max_work,
        work_used: 0,
        frames: 0,
        optimized: options.0.optimize,
        tracked_peak_bytes: None,
    };
    let start = Instant::now();
    let value = evaluate_observed(
        program,
        input,
        stdin,
        args,
        sink,
        RunObservation {
            options: options.0,
            track_peak: options.1,
            ..Default::default()
        },
        |eval| {
            stats.work_used = stats.work_limit - eval.fuel.remaining();
            stats.frames = eval.frames.len();
            stats.tracked_peak_bytes = resources::tracked_peak_bytes();
        },
    )
    .map_err(Control::into_error)?;
    let evaluation = start.elapsed();
    let start = Instant::now();
    let value = render(&value);
    let presentation = start.elapsed();
    Ok(PresentedOutput {
        value,
        evaluation,
        presentation,
        stats,
    })
}

pub(crate) fn view_presented_with_host_options_prevalidated(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
    presentation: PresentationOptions,
) -> Result<PresentedOutput, Error> {
    view_rendered_with_host_options_prevalidated(
        program,
        input,
        stdin,
        args,
        sink,
        (options, presentation.profile),
        |v| present(v, presentation),
    )
}

pub(crate) fn view_timed_with_host_options_prevalidated(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    sink: &mut dyn Write,
    options: RuntimeOptions,
) -> Result<PresentedOutput, Error> {
    view_rendered_with_host_options_prevalidated(
        program,
        input,
        stdin,
        args,
        sink,
        (options, true),
        inspect,
    )
}

pub fn view_with_output(
    program: &HirProgram,
    sink: &mut dyn Write,
) -> Result<crate::eval::ReplOutput, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    view_with_io(program, &mut FsInput, sink)
}

pub fn view_entry(program: &HirProgram) -> Result<crate::eval::ReplOutput, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    view_with_options(program, RuntimeOptions::default())
}

/// Inspect an entry with captured stdout and explicit runtime options.
pub fn view_with_options(
    program: &HirProgram,
    options: RuntimeOptions,
) -> Result<crate::eval::ReplOutput, Error> {
    #[cfg(feature = "backend-audit")]
    let _api = crate::hir_eval::execution_api_scope(crate::hir_eval::ExecutionApi::Hir);
    crate::hir::validate(program)?;
    view_options_prevalidated(program, options)
}

pub(crate) fn view_options_prevalidated(
    program: &HirProgram,
    options: RuntimeOptions,
) -> Result<crate::eval::ReplOutput, Error> {
    let mut sink = Vec::new();
    let mut out = view_with_host_options_prevalidated(
        program,
        &mut FsInput,
        &mut std::io::empty(),
        &[],
        &mut sink,
        options,
    )?;
    out.stdout = String::from_utf8(sink)
        .map_err(|_| invariant(Span::default(), "output sink was not UTF-8").into_error())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        parser::parse,
        semantic::{prepare, Mode},
    };

    #[test]
    fn profiled_host_counts_each_execution_and_reports_whole_run_high_waters() {
        struct CountedInput(usize);
        impl RuntimeInput for CountedInput {
            fn open(&mut self, path: &str) -> std::io::Result<crate::OpenedInput> {
                assert_eq!(path, "fixture");
                self.0 += 1;
                Ok(crate::OpenedInput {
                    reader: Box::new(&b"sample"[..]),
                    byte_len: Some(6),
                })
            }
        }
        let program = parse(
            r#"<<"io"
huge := 1361129467683753853853498429727072845824z
grow(x:z):z := + x huge
!^ =>
    text := ^? ! io.read "fixture"
    ! print (text, grow 1z)
    23n
"#,
        )
        .unwrap();
        let prepared = prepare(&program, Mode::Script).unwrap();
        let options = RuntimeOptions::default();
        let mut input = CountedInput(0);
        let mut sink = Vec::new();
        // Exercise the public raw-HIR path as well as the prepared CLI path.
        let (output, metrics) = run_with_host_resource_metrics(
            prepared.hir(),
            &mut input,
            &mut std::io::empty(),
            &[],
            &mut sink,
            options,
        )
        .unwrap();
        assert_eq!(input.0, 1);
        assert_eq!(metrics.input_bytes, 6);
        assert_eq!(metrics.output_bytes, sink.len() as u64);
        assert_eq!(output.status, 23);
        assert_eq!(
            sink,
            b"(sample, 1361129467683753853853498429727072845825)\n"
        );
        let bytes = metrics.memory_breakdown;
        assert!(bytes.wide_exact_bytes > 0);
        assert!(bytes.text_bytes > 0);
        assert!(bytes.frame_arena_bytes > 0);
        assert!(metrics.tracked_live_bytes <= metrics.tracked_peak_bytes);
        assert!(metrics.tracked_peak_bytes <= metrics.tracked_cumulative_bytes);
        assert_eq!(
            metrics.tracked_cumulative_bytes,
            bytes.frame_arena_bytes + bytes.text_bytes + bytes.wide_exact_bytes + bytes.other_bytes
        );
        assert!(metrics.peak_frames > metrics.retained_frames);
        assert!(metrics.peak_expression_depth > 0);
        let (_, numerical) = prepared
            .run_with_host_numerical_metrics(
                &mut CountedInput(0),
                &mut std::io::empty(),
                &[],
                &mut Vec::new(),
                options,
            )
            .unwrap();
        assert_eq!(metrics.work_units, numerical.work_units);
        assert_eq!(metrics.tracked_peak_bytes, numerical.tracked_peak_bytes);
        assert_eq!(
            metrics.tracked_cumulative_bytes,
            numerical.tracked_alloc_bytes
        );
    }

    #[test]
    fn repeated_closures_share_descriptors_but_not_captures_or_prefixes() {
        use crate::hir_eval::Function;
        use std::rc::Rc;

        let source = r#"make(x:z):z -> z -> z :=
    add(a:z,b:z):z := + x (+ a b)
    &add
lambda(x:z):z -> z := \y -> + x y
first := @ (make 1z) 2z
second := @ (make 10z) 20z
a := lambda 3z
b := lambda 4z
! =>
    (first, second, a, b, @ first 4z, @ second 4z, @ a 5z, @ b 5z)
"#;
        let program = parse(source).unwrap();
        let prepared = prepare(&program, Mode::Inspection).unwrap();
        let value = evaluate(
            prepared.hir(),
            &mut FsInput,
            &mut std::io::empty(),
            &[],
            &mut Vec::new(),
            RuntimeOptions::default(),
        )
        .map_err(Control::into_error)
        .unwrap();
        let V::Tuple(items) = value else {
            panic!("expected a callable tuple");
        };
        let [V::Fun(first), V::Fun(second), V::Fun(a), V::Fun(b), p, q, r, s] = items.as_ref()
        else {
            panic!("expected four callables and four results");
        };
        for [left, right] in [[first, second], [a, b]] {
            let (
                Function::User {
                    descriptor: l,
                    env: left_env,
                },
                Function::User {
                    descriptor: r,
                    env: right_env,
                },
            ) = (&left.code, &right.code)
            else {
                panic!("expected user callables");
            };
            assert!(Rc::ptr_eq(l, r));
            match (left_env, right_env) {
                (super::super::LexicalEnv::Linked(a), super::super::LexicalEnv::Linked(b)) => {
                    assert_ne!(a, b)
                }
                (super::super::LexicalEnv::Owned(a), super::super::LexicalEnv::Owned(b)) => {
                    assert!(!Rc::ptr_eq(a, b))
                }
                _ => panic!("different environment representations for one declaration"),
            }
        }
        assert!(!Rc::ptr_eq(
            first.bound.as_ref().unwrap(),
            second.bound.as_ref().unwrap()
        ));
        assert!(a.bound.is_none() && b.bound.is_none());
        assert_eq!([p, q, r, s].map(inspect), ["7", "34", "8", "9"]);
    }

    #[test]
    fn root_capture_checks_nested_uses_and_preserves_applied_evidence() {
        use crate::hir_eval::{Action, Function};

        let captures_root = |definition: &str, is_action| {
            let source = format!("bias := 7z\n{definition}\n! =>\n    make 3z\n");
            let program = parse(&source).unwrap();
            let prepared = prepare(&program, Mode::Inspection).unwrap();
            let value = evaluate(
                prepared.hir(),
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut Vec::new(),
                RuntimeOptions::default(),
            )
            .map_err(Control::into_error)
            .unwrap();
            if is_action {
                let V::Action(action) = value else {
                    panic!("expected a suspended block");
                };
                matches!(
                    action.as_ref(),
                    Action::Block {
                        env: super::super::LexicalEnv::Linked(0),
                        ..
                    }
                )
            } else {
                let V::Fun(f) = value else {
                    panic!("expected a user closure");
                };
                matches!(
                    f.code,
                    Function::User {
                        env: super::super::LexicalEnv::Linked(0),
                        ..
                    }
                )
            }
        };

        assert!(captures_root(r"make(x:z):z -> z := \k -> + k bias", false));
        assert!(!captures_root(r"make(x:z):z -> z := \k -> + k x", false));
        assert!(!captures_root(
            r"make(x:z):z -> (z -> z) := \k -> (\n -> + n x)",
            false
        ));
        assert!(captures_root(
            r"make(x:z):z -> (z -> z) := \k -> (\n -> + n k)",
            false
        ));
        assert!(!captures_root(
            "make(x:z):z -> z :=\n    local(y:z):z := + y x\n    \\k -> local k",
            false,
        ));
        assert!(!captures_root(
            "make(x:z):z -> z :=\n    local(y:z):z := + y x\n    \\k -> @ &local k",
            false,
        ));
        // Hoisted named functions still use the original shared scope.
        assert!(!captures_root(
            "make(x:z):z -> z :=\n    saved := &read\n    later := + x 1z\n    read(y:z):z := + later y\n    saved",
            false,
        ));
        assert!(!captures_root(
            r"make(x:~a):z -> z := \k -> + k bias",
            false
        ));
        assert!(captures_root("make(x:z):!z := ! =>\n    bias", true));
        assert!(!captures_root("make(x:z):!z := ! =>\n    x", true));
        assert!(!captures_root("make(x:~a):!z := ! =>\n    bias", true));
    }

    #[test]
    fn presented_and_timed_paths_execute_and_stream_each_effect_once() {
        let program =
            crate::parser::parse("!^ =>\n    ! print \"once\"\n    [1z 2z 3z]\n").unwrap();
        let prepared = prepare(&program, Mode::Inspection).unwrap();
        let mut sink = Vec::new();
        let ordinary = prepared.view_with_output(&mut sink).unwrap();
        assert_eq!(sink, b"once\n");
        sink.clear();
        let timed = prepared
            .view_timed_with_host_options(
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut sink,
                RuntimeOptions::default(),
            )
            .unwrap();
        assert_eq!(timed.value, ordinary.value);
        assert_eq!(sink, b"once\n");
        sink.clear();
        let preview = prepared
            .view_presented_with_host_options(
                &mut FsInput,
                &mut std::io::empty(),
                &[],
                &mut sink,
                RuntimeOptions::default(),
                PresentationOptions {
                    max_items: 1,
                    profile: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(sink, b"once\n");
        assert!(
            preview.value.contains("… (+2 items)"),
            "{:?}",
            preview.value
        );
        assert_eq!(timed.stats, preview.stats);
        assert!(preview.stats.work_used > 0 && preview.stats.work_used <= preview.stats.work_limit);
        assert!(preview.stats.frames > 1);
        assert!(preview.stats.optimized);
        // The activation and its leased payload storage are now accounted.
        assert!(preview
            .stats
            .tracked_peak_bytes
            .is_some_and(|peak| peak > 0));
    }
}
