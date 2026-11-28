//! Host I/O adapters for evaluation and REPL inspection.
use super::{
    control::{uncaught, Control},
    Eval,
};
use crate::{
    eval::Output,
    hir::{HirProgram, Span},
    hir_eval::{
        cancellation, error, inspect, invariant, resources, value::presentation::present, wide,
        CancellationToken, FsInput, PresentationOptions, RuntimeInput, RuntimeOptions, R, V,
    },
    Error,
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
        (options, false, None, None),
        |_| {},
    )
}

fn evaluate_observed(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn BufRead,
    args: &[String],
    output: &mut dyn Write,
    (options, profile, measured, token): (
        RuntimeOptions,
        bool,
        Option<&mut NumericalMetrics>,
        Option<&CancellationToken>,
    ),
    complete: impl FnOnce(&Eval<'_>),
) -> R<V> {
    // Install even for ordinary nested runs, so their execution is isolated
    // from a calling host's unrelated token.
    let _cancellation = cancellation::Scope::enter(token);
    let mut options = options;
    if token.is_some() {
        // Until the speculative kernels support in-flight checkpoints and a
        // distinct non-replay cancellation path, controlled runs stay generic.
        options.optimize = false;
    }
    let scope = if profile || measured.is_some() {
        resources::enter_measured(options, true)
    } else {
        resources::enter(options)
    }
    .map_err(Control::Fatal)?;
    let entry_span = program
        .entry
        .map_or_else(Span::default, |id| program.node(id).span);
    cancellation::checkpoint(entry_span)?;
    let native_stack_anchor = 0u8;
    let mut eval = Eval {
        native_stack_anchor: &native_stack_anchor,
        p: program,
        frames: super::frames::FrameArena::new(),
        input,
        stdin,
        args,
        output,
        fuel: scope.work(),
        depth: 0,
        max_depth: options.resources.max_depth,
        effects: 0,
        suppress_dag: false,
        controlled: token.is_some(),
        numerical_metrics: measured.is_some().then(NumericalMetrics::default),
    };
    for group in &program.groups {
        for d in group {
            if !d.formals.is_empty() {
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
    let value = if let Some(id) = program.entry {
        let v = eval.eval(id, 0)?;
        eval.execute(v, program.node(id).span)?
    } else {
        V::Unit
    };
    cancellation::checkpoint(entry_span)?;
    if let (Some(report), Some(mut counters)) = (measured, eval.numerical_metrics) {
        counters.work_units = options.resources.max_work - eval.fuel.remaining();
        (counters.tracked_peak_bytes, counters.tracked_alloc_bytes) = scope.tracked_memory();
        *report = counters;
    }
    complete(&eval);
    Ok(value)
}

/// Execute using injected files and output; line input is EOF and arguments are empty.
pub fn run_with_io(
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    sink: &mut dyn Write,
) -> Result<Output, Error> {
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
        (options, false, None, Some(token)),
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
        (options, false, Some(&mut report), None),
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
        V::Exact(n) if n.d == 1 => u8::try_from(n.n)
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
    run_with_io(program, &mut FsInput, sink)
}

pub fn run(program: &HirProgram) -> Result<Output, Error> {
    run_with_options(program, RuntimeOptions::default())
}

/// Execute with captured stdout and explicit runtime options.
pub fn run_with_options(program: &HirProgram, options: RuntimeOptions) -> Result<Output, Error> {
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
        (options.0, options.1, None, None),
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
    view_with_io(program, &mut FsInput, sink)
}

pub fn view_entry(program: &HirProgram) -> Result<crate::eval::ReplOutput, Error> {
    view_with_options(program, RuntimeOptions::default())
}

/// Inspect an entry with captured stdout and explicit runtime options.
pub fn view_with_options(
    program: &HirProgram,
    options: RuntimeOptions,
) -> Result<crate::eval::ReplOutput, Error> {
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
        semantic::{prepare, Mode, Policy},
    };

    #[test]
    fn root_capture_checks_nested_uses_and_preserves_applied_evidence() {
        use crate::hir_eval::{Action, Function};

        let captures_root = |definition: &str, is_action| {
            let source = format!("bias := 7z\n{definition}\n! =>\n    make 3z\n");
            let program = parse(&source).unwrap();
            let prepared = prepare(&program, Mode::Inspection, Policy::TypedOnly).unwrap();
            let value = evaluate(
                prepared.hir().unwrap(),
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
                matches!(action.as_ref(), Action::Block { env: 0, .. })
            } else {
                let V::Fun(f) = value else {
                    panic!("expected a user closure");
                };
                matches!(f.code, Function::User { env: 0, .. })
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
        let program = parse("!^{ ! print \"once\"; [1z 2z 3z] };").unwrap();
        let prepared = prepare(&program, Mode::Inspection, Policy::TypedOnly).unwrap();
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
