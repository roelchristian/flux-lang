use super::{
    config::{backend_selection, execution_scope, runtime_options},
    repl::repl,
};
use flux_lang::{
    builtin_documentation, format_path, interface_path, modules,
    parser::MemberKind,
    semantic::{Mode as SemanticMode, Timings},
    types::Type,
    ResourceMetrics, LANGUAGE_DRAFT, LANGUAGE_RELEASE,
};
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn cli() -> Result<u8, String> {
    const COMMANDS: &[&str] = &[
        "check",
        "fmt",
        "migrate",
        "hir",
        "interface",
        "phases",
        "profile",
        "plan",
        "run-hir",
        "doc",
    ];
    const USAGE: &str =
        "flux [--backend default|hir|vm] [FILE [-- ARGS...] | repl | check FILE | hir FILE | interface FILE | run-hir FILE [-- ARGS...] | phases FILE | profile FILE [-- ARGS...] | plan FILE | fmt [--check] FILE | doc [NAME] | --help | --version]";
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (backend, args) = match args.as_slice() {
        [flag, value, tail @ ..] if flag == "--backend" => {
            let value = value.to_str().ok_or("--backend requires valid UTF-8")?;
            let backend = backend_selection(value).map_err(|why| format!("--backend: {why}"))?;
            (Some(backend), tail)
        }
        [flag] if flag == "--backend" => {
            return Err("--backend: expected default, hir, or vm".into())
        }
        args => (None, args),
    };
    if args.first().is_some_and(|arg| arg == "--historical-syntax") {
        return Err(
            "historical execution was retired; see docs/migration.md for the archived converter"
                .into(),
        );
    }
    let separator = args.iter().position(|arg| arg == "--");
    let arguments = match separator {
        Some(at) => args[at + 1..]
            .iter()
            .map(|arg| {
                arg.to_str()
                    .map(str::to_owned)
                    .ok_or("script arguments must be UTF-8")
            })
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    let cli_args = &args[..separator.unwrap_or(args.len())];
    if separator.is_some()
        && !matches!(cli_args, [file] if file.to_str().is_none_or(|text| !text.starts_with('-') && text != "repl" && !COMMANDS.contains(&text)))
        && !matches!(cli_args, [cmd, _] if cmd == "run-hir" || cmd == "profile")
    {
        return Err(format!("usage: {USAGE}"));
    }
    let (mode, path) = match cli_args {
        [] => return execution_scope(backend, "repl", repl)?,
        [command] if command == "repl" => return execution_scope(backend, "repl", repl)?,
        [flag] if flag == "--help" || flag == "-h" => {
            println!("Flux Draft {LANGUAGE_DRAFT} {LANGUAGE_RELEASE}\n\nUsage: {USAGE}\n\nRun without arguments or use repl for the interactive interpreter.\nExecution, checking and formatting accept canonical source. See docs/migration.md for historical source.\ncheck FILE validates without evaluation.\nfmt FILE writes formatted source to stdout; --check verifies it.\ndoc [NAME] lists native documentation or explains a name (quote symbols).\ninterface FILE lists exports; hir FILE displays checked HIR.\nphases FILE reports compiler and evaluation timings on stderr.\nprofile FILE reports execution resource use on stderr.\nrun-hir FILE is the checked-input execution alias; it uses the selected backend.\n--backend hir uses the reference evaluator; --backend vm requires verified VM ownership (no fallback).\nFLUX_BACKEND selects the same policy when no flag is used; default currently uses HIR.");
            return Ok(0);
        }
        [flag] if flag == "--version" || flag == "-V" => {
            println!(
                "Flux Draft {LANGUAGE_DRAFT} {LANGUAGE_RELEASE}\nImplementation: {}",
                env!("CARGO_PKG_VERSION")
            );
            return Ok(0);
        }
        [command] if command == "doc" => {
            println!(
                "{}",
                builtin_documentation(None).expect("native documentation index")
            );
            return Ok(0);
        }
        [command, name] if command == "doc" => {
            let name = name.to_str().ok_or("documentation name must be UTF-8")?;
            let doc = builtin_documentation(Some(name))
                .ok_or_else(|| format!("unknown documentation name: {name:?}"))?;
            println!("{doc}");
            return Ok(0);
        }
        [file]
            if file.to_str().is_none_or(|text| {
                text != "repl" && !COMMANDS.contains(&text) && !text.starts_with('-')
            }) =>
        {
            ("run", Path::new(file))
        }
        [command, ..] if command == "migrate" => {
            return Err(
                "migration has moved to the pinned converter; see docs/migration.md".into(),
            );
        }
        [command, flag, file] if command == "fmt" && flag == "--check" => {
            ("fmt-check", Path::new(file))
        }
        [command, flag] if command == "fmt" && flag == "--check" => {
            return Err(format!("usage: {USAGE}"));
        }
        [command, file] => (
            command
                .to_str()
                .filter(|text| COMMANDS.contains(text))
                .ok_or_else(|| format!("usage: {USAGE}"))?,
            Path::new(file),
        ),
        _ => return Err(format!("usage: {USAGE}")),
    };
    if matches!(mode, "fmt" | "fmt-check") {
        let formatted = format_path(path).map_err(|error| error.diagnostic())?;
        if mode == "fmt" {
            print!("{formatted}");
        } else {
            let (_, original) = modules::read_fragment(path).map_err(|error| error.diagnostic())?;
            if original != formatted {
                return Err(format!("{}: needs formatting", path.display()));
            }
        }
        return Ok(0);
    }

    if mode == "interface" {
        let interface = interface_path(path).map_err(|error| error.diagnostic())?;
        println!("{}", interface.path.display());
        for export in interface.exports {
            let mut kind = super::member_label(&export.member.kind);
            if matches!(&export.member.kind, MemberKind::Callable(_)) {
                let slots = export.member.unary_callback_slots;
                if slots != 0 {
                    let positions = (0..u64::BITS)
                        .filter(|&i| slots & (1 << i) != 0)
                        .map(|i| (i + 1).to_string())
                        .collect::<Vec<_>>()
                        .join(",");
                    kind.push_str(&format!(" callbacks[{positions}]"));
                }
            }
            if let Some(row) = export.row {
                let name = export.member.name;
                if let Type::Applied(_, params) = &export.scheme.ty {
                    let params = params
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(",");
                    println!("  {kind} {name}[{params}]: {row}");
                } else {
                    println!("  {kind} {name}: {row}");
                }
            } else {
                let signature = export
                    .shape_signature
                    .unwrap_or_else(|| export.scheme.to_string());
                let effects = super::action_effect_suffix(
                    export.action_effects.as_deref(),
                    &export.action_effect_parameters,
                );
                println!("  {kind} {}: {signature}{effects}", export.member.name);
            }
        }
        return Ok(0);
    }

    // The parse phase now includes discovery, local loads, parse of each
    // dependency, and assembly. Keep the stable timing key for tooling.
    let start = Instant::now();
    let loaded = modules::load(path).map_err(|error| error.diagnostic())?;
    let parse = start.elapsed();
    let diagnostic = |error: flux_lang::Error| loaded.diagnostic(&error);
    let program = &loaded.program;
    match mode {
        "check" | "hir" | "plan" => {
            let prepared = loaded.prepare(SemanticMode::Script).map_err(diagnostic)?;
            if mode == "hir" {
                println!("{:#?}", prepared.hir());
            } else if mode == "plan" {
                print!("{}", prepared.numerical_plan());
                if std::env::var_os("FLUX_EXECUTABLE_IR").is_some_and(|value| value == "1") {
                    print!("{}", prepared.executable_ir_summary().map_err(diagnostic)?);
                }
            }
        }
        "phases" => {
            let mut timing = Timings::default();
            let plan = loaded
                .prepare_timed(SemanticMode::Script, &mut timing)
                .map_err(diagnostic)?;
            let detail_version = std::env::var_os("FLUX_TRANSITUS_PHASE_DETAIL");
            let detailed = detail_version.as_ref().is_some_and(|value| value == "2");
            let legacy_detail = detail_version.as_ref().is_some_and(|value| value == "1");
            let frontend = detailed.then(|| start.elapsed());
            let start = Instant::now();
            let measured =
                std::env::var_os("FLUX_MACHINA_METRICS").is_some_and(|value| value == "1");
            let execution_measured =
                std::env::var_os("FLUX_EXECUTION_METRICS").is_some_and(|value| value == "1");
            let (counters, execution, phases, status) = if program.entry.is_none() {
                (
                    measured.then(flux_lang::NumericalMetrics::default),
                    execution_measured.then(flux_lang::hir_eval::ExecutionMetrics::default),
                    None,
                    0,
                )
            } else {
                let options = runtime_options()?;
                execution_scope(backend, "phases", || {
                    if detailed {
                        let (output, report) = plan
                            .run_with_host_phase_detail(
                                &mut flux_lang::FsInput,
                                &mut io::stdin().lock(),
                                &[],
                                &mut io::stdout(),
                                options,
                                (execution_measured, measured),
                            )
                            .map_err(diagnostic)?;
                        Ok((
                            report.numerical,
                            report.execution,
                            Some(report),
                            output.status,
                        ))
                    } else if legacy_detail {
                        let (_, report) = plan
                            .run_with_host_phase_metrics(
                                &mut flux_lang::FsInput,
                                &mut io::stdin().lock(),
                                &[],
                                &mut io::stdout(),
                                options,
                                (execution_measured, measured),
                            )
                            .map_err(diagnostic)?;
                        Ok((report.numerical, report.execution, Some(report), 0))
                    } else if execution_measured {
                        let (_, execution, counters) = plan
                            .run_with_host_execution_metrics(
                                &mut flux_lang::FsInput,
                                &mut io::stdin().lock(),
                                &[],
                                &mut io::stdout(),
                                options,
                                measured,
                            )
                            .map_err(diagnostic)?;
                        Ok((counters, Some(execution), None, 0))
                    } else if measured {
                        let (_, counters) = plan
                            .run_with_host_numerical_metrics(
                                &mut flux_lang::FsInput,
                                &mut io::stdin().lock(),
                                &[],
                                &mut io::stdout(),
                                options,
                            )
                            .map_err(diagnostic)?;
                        Ok((Some(counters), None, None, 0))
                    } else {
                        plan.run_with_host_options(
                            &mut flux_lang::FsInput,
                            &mut io::stdin().lock(),
                            &[],
                            &mut io::stdout(),
                            options,
                        )
                        .map_err(diagnostic)?;
                        Ok::<_, String>((None, None, None, 0))
                    }
                })??
            };
            let run = start.elapsed();
            eprintln!(
                "parse_ns\t{}
resolve_ns\t{}
infer_ns\t{}
elaborate_ns\t{}
eval_ns\t{}",
                parse.as_nanos(),
                timing.resolution.as_nanos(),
                timing.inference.as_nanos(),
                timing.elaboration.as_nanos(),
                run.as_nanos()
            );
            if let Some(report) = phases {
                show_runtime_phases(&report, frontend, run);
            }
            if let Some(execution) = execution {
                eprint!("{}", execution.show());
            }
            if let Some(counters) = counters {
                eprintln!(
                    "plan_candidates\t{}\nplan_fused\t{}\nplan_replayed\t{}\nwork_units\t{}\ntracked_peak_bytes\t{}\ntracked_alloc_bytes\t{}\nfused_output_cells\t{}",
                    counters.plan_candidates,
                    counters.plan_fused,
                    counters.plan_replayed,
                    counters.work_units,
                    counters.tracked_peak_bytes,
                    counters.tracked_alloc_bytes,
                    counters.fused_output_cells,
                );
            }
            return Ok(status);
        }
        _ => {
            if program.entry.is_none() {
                return Err(format!(
                    "{}: no executable action block (start it with ! => or !^ =>, or run flux check)",
                    path.display()
                ));
            }
            let plan = loaded.prepare(SemanticMode::Script).map_err(diagnostic)?;
            let options = runtime_options()?;
            if mode == "profile" {
                let (output, metrics) = execution_scope(backend, "profile", || {
                    plan.run_with_host_resource_metrics(
                        &mut flux_lang::FsInput,
                        &mut io::stdin().lock(),
                        &arguments,
                        &mut io::stdout(),
                        options,
                    )
                })?
                .map_err(diagnostic)?;
                show_profile(&metrics);
                return Ok(output.status);
            }
            let output = execution_scope(backend, "cli", || {
                plan.run_with_host_options(
                    &mut flux_lang::FsInput,
                    &mut io::stdin().lock(),
                    &arguments,
                    &mut io::stdout(),
                    options,
                )
            })?
            .map_err(diagnostic)?;
            return Ok(output.status);
        }
    }
    Ok(0)
}

fn show_runtime_phases(
    report: &flux_lang::hir_eval::RuntimePhaseReport,
    frontend: Option<Duration>,
    eval: Duration,
) {
    let version = if report.detail.is_some() { 2 } else { 1 };
    eprintln!("runtime_phase_schema\t{version}");
    if let Some(admission) = report.executable_admission {
        eprintln!("executable_admission_ns\t{}", admission.as_nanos());
    }
    eprintln!("runtime_startup_ns\t{}", report.runtime_startup.as_nanos());
    eprintln!("root_execution_ns\t{}", report.root_execution.as_nanos());
    if let (Some(detail), Some(frontend)) = (report.detail, frontend) {
        let accounted = report.executable_admission.unwrap_or_default()
            + report.runtime_startup
            + report.root_execution
            + detail.runtime_settlement;
        for (label, value) in [
            ("frontend_prepare_ns", frontend.as_nanos()),
            (
                "executable_lowering_ns",
                detail.executable_lowering.as_nanos(),
            ),
            (
                "executable_verification_ns",
                detail.executable_verification.as_nanos(),
            ),
            (
                "executable_preparation_ns",
                detail.executable_preparation.as_nanos(),
            ),
            (
                "executable_lowering_attempts",
                detail.executable_lowering_attempts as u128,
            ),
            (
                "executable_verification_attempts",
                detail.executable_verification_attempts as u128,
            ),
            (
                "executable_cache_hits",
                detail.executable_cache_hits as u128,
            ),
            (
                "executable_cache_misses",
                detail.executable_cache_misses as u128,
            ),
            ("startup_render_ns", detail.startup_render.as_nanos()),
            ("startup_host_io_ns", detail.startup_host_io.as_nanos()),
            ("root_render_ns", detail.root_render.as_nanos()),
            ("root_host_io_ns", detail.root_host_io.as_nanos()),
            (
                "runtime_settlement_ns",
                detail.runtime_settlement.as_nanos(),
            ),
            (
                "runtime_other_ns",
                eval.saturating_sub(accounted).as_nanos(),
            ),
        ] {
            eprintln!("{label}\t{value}");
        }
    }
}

fn show_profile(metrics: &ResourceMetrics) {
    eprintln!(
        "Resource profile
work_units\t{}
tracked_live_bytes\t{}
tracked_peak_bytes\t{}
tracked_cumulative_bytes\t{}
retained_frames\t{}
peak_frames\t{}
peak_expression_depth\t{}
input_bytes\t{}
output_bytes\t{}
frame_arena_cumulative_bytes\t{}
text_cumulative_bytes\t{}
wide_exact_cumulative_bytes\t{}
other_cumulative_bytes\t{}",
        metrics.work_units,
        metrics.tracked_live_bytes,
        metrics.tracked_peak_bytes,
        metrics.tracked_cumulative_bytes,
        metrics.retained_frames,
        metrics.peak_frames,
        metrics.peak_expression_depth,
        metrics.input_bytes,
        metrics.output_bytes,
        metrics.memory_breakdown.frame_arena_bytes,
        metrics.memory_breakdown.text_bytes,
        metrics.memory_breakdown.wide_exact_bytes,
        metrics.memory_breakdown.other_bytes,
    );
    let events = &metrics.allocation_events;
    for (name, count) in [
        ("reservation_acquires", events.reservation_acquires),
        ("reservation_releases", events.reservation_releases),
        ("reservation_released_bytes", events.released_bytes),
        ("reservation_splits", events.reservation_splits),
        ("reservation_absorbs", events.reservation_absorbs),
        ("tracked_shared_aliases", events.tracked_shared_aliases),
    ] {
        eprintln!("{name}\t{count}");
    }
    let layouts = &metrics.runtime_layouts;
    for (name, (size, align)) in [
        ("value", layouts.value),
        ("frame", layouts.frame),
        ("function", layouts.function),
        ("callable_instance", layouts.callable_instance),
        ("bound_args", layouts.bound_args),
        ("type_descriptor", layouts.type_descriptor),
        ("lexical_evidence", layouts.lexical_evidence),
        ("action", layouts.action),
        ("record_field", layouts.record_field),
        ("packed_record_field", layouts.packed_record_field),
        ("shared_values", layouts.shared_values),
        ("memory_reservation", layouts.memory_reservation),
    ] {
        eprintln!("layout_{name}_bytes\t{size}\nlayout_{name}_align\t{align}");
    }
}
