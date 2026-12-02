use super::{
    config::{execution_scope, runtime_options},
    repl::repl,
};
use flux_lang::{
    builtin_documentation, format_path, interface_path, migrate_current, migrate_current_graph,
    migrate_path, modules,
    parser::MemberKind,
    semantic::{prepare_modules, prepare_modules_timed, Mode as SemanticMode, Policy, Timings},
    types::Type,
    MigrationTarget, ResourceMetrics, LANGUAGE_DRAFT, LANGUAGE_RELEASE,
};
use std::{io, path::Path, time::Instant};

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
        "flux [FILE [-- ARGS...] | repl | check FILE | hir FILE | interface FILE | run-hir FILE [-- ARGS...] | phases FILE | profile FILE [-- ARGS...] | plan FILE | fmt [--check] FILE | migrate --from VERSION --to current [--graph] FILE | doc [NAME] | --help | --version]";
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let args = match args.split_first() {
        Some((flag, rest)) if flag == "--canonical-syntax" => rest,
        Some((flag, _)) if flag == "--historical-syntax" => {
            return Err(
                "historical execution was retired; use flux migrate to convert legacy source"
                    .into(),
            );
        }
        _ => args.as_slice(),
    };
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
        [] => return execution_scope(repl)?,
        [command] if command == "repl" => return execution_scope(repl)?,
        [flag] if flag == "--help" || flag == "-h" => {
            println!("Flux Draft {LANGUAGE_DRAFT} {LANGUAGE_RELEASE}\n\nUsage: {USAGE}\n\nRun without arguments or use repl for the interactive interpreter.\nExecution, checking and formatting accept canonical source; use migrate for legacy source.\ncheck FILE validates without evaluation.\nfmt FILE writes formatted source to stdout; --check verifies it.\nmigrate --from VERSION --to current [--graph] FILE prints validated candidates without editing or running files.\ndoc [NAME] lists native documentation or explains a name (quote symbols).\ninterface FILE lists exports; hir FILE displays checked HIR.\nphases FILE reports compiler and evaluation timings on stderr.\nprofile FILE reports execution resource use on stderr.\nrun-hir FILE explicitly requests checked HIR execution.");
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
        [command, from_flag, from, to_flag, to, rest @ ..]
            if command == "migrate" && from_flag == "--from" && to_flag == "--to" =>
        {
            if to != "current" && to != LANGUAGE_DRAFT {
                return Err(format!(
                    "migration target must be current ({LANGUAGE_DRAFT})"
                ));
            }
            let from = from
                .to_str()
                .ok_or("migration source version must be UTF-8")?;
            match rest {
                [flag, file] if flag == "--graph" => {
                    let graph = migrate_current_graph(file, from)?;
                    let path_text = |path: &Path| {
                        path.to_str().map(str::to_owned).ok_or_else(|| {
                            format!(
                                "cannot represent migration path as UTF-8: {}",
                                path.display()
                            )
                        })
                    };
                    let files = graph
                        .files
                        .iter()
                        .map(|file| {
                            Ok::<_, String>(serde_json::json!({
                                "path": path_text(&file.path)?,
                                "source": file.source,
                            }))
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let output = serde_json::json!({
                        "root": path_text(&graph.root)?,
                        "from": graph.from,
                        "to": graph.to,
                        "files": files,
                    });
                    println!("{output:#}");
                }
                [file] if file != "--graph" => print!("{}", migrate_current(file, from)?),
                _ => return Err(format!("usage: {USAGE}")),
            }
            return Ok(0);
        }
        [command, flag, version, file] if command == "migrate" && flag == "--to" => {
            let target = version
                .to_str()
                .and_then(MigrationTarget::from_version)
                .ok_or_else(|| {
                    "unsupported migration target; available: 0.40, 0.41, 0.42, 0.45, 0.46, 0.48, 0.52"
                        .to_owned()
                })?;
            let source = migrate_path(file, target).map_err(|error| error.diagnostic())?;
            print!("{source}");
            return Ok(0);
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
            let kind = match export.member.kind {
                MemberKind::Callable(arity) => {
                    let slots = export.member.unary_callback_slots;
                    if slots == 0 {
                        format!("callable/{arity}")
                    } else {
                        let positions = (0..u64::BITS)
                            .filter(|&i| slots & (1 << i) != 0)
                            .map(|i| (i + 1).to_string())
                            .collect::<Vec<_>>()
                            .join(",");
                        format!("callable/{arity} callbacks[{positions}]")
                    }
                }
                MemberKind::Constructor(arity) => format!("constructor/{arity}"),
                MemberKind::Value => "value".into(),
                MemberKind::Record => "record".into(),
                MemberKind::Sum => "sum".into(),
            };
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
    let inputs = &loaded.module_inputs;
    match mode {
        "check" | "hir" | "plan" => {
            let prepared =
                prepare_modules(program, SemanticMode::Script, Policy::TypedOnly, inputs)
                    .map_err(diagnostic)?;
            if mode == "hir" {
                println!(
                    "{:#?}",
                    prepared.hir().expect("strict compilation yields HIR")
                );
            } else if mode == "plan" {
                print!("{}", prepared.numerical_plan());
            }
        }
        "phases" => {
            let mut timing = Timings::default();
            let plan = prepare_modules_timed(
                program,
                SemanticMode::Script,
                Policy::TypedOnly,
                inputs,
                &mut timing,
            )
            .map_err(diagnostic)?;
            let start = Instant::now();
            let measured =
                std::env::var_os("FLUX_MACHINA_METRICS").is_some_and(|value| value == "1");
            let counters = if program.entry.is_none() {
                measured.then(flux_lang::NumericalMetrics::default)
            } else {
                let options = runtime_options()?;
                execution_scope(|| {
                    if measured {
                        let (_, counters) = plan
                            .run_with_host_numerical_metrics(
                                &mut flux_lang::FsInput,
                                &mut io::stdin().lock(),
                                &[],
                                &mut io::stdout(),
                                options,
                            )
                            .map_err(diagnostic)?;
                        Ok(Some(counters))
                    } else {
                        plan.run_with_host_options(
                            &mut flux_lang::FsInput,
                            &mut io::stdin().lock(),
                            &[],
                            &mut io::stdout(),
                            options,
                        )
                        .map_err(diagnostic)?;
                        Ok::<_, String>(None)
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
        }
        _ => {
            if program.entry.is_none() {
                return Err(format!(
                    "{}: no executable action block (start it with ! => or !^ =>, or run flux check)",
                    path.display()
                ));
            }
            let plan = prepare_modules(program, SemanticMode::Script, Policy::TypedOnly, inputs)
                .map_err(diagnostic)?;
            let options = runtime_options()?;
            if mode == "profile" {
                let (output, metrics) = execution_scope(|| {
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
            let output = execution_scope(|| {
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
}
