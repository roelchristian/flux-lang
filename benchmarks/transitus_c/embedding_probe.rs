//! T.C.01: prepared and independently admitted embedding routes in one binary.

use flux_lang::{
    hir::{ExecutionIr, HirProgram},
    hir_eval::{run_admitted_in_host, run_admitted_in_host_phase_detail},
    parser,
    semantic::{prepare_timed, Mode, Prepared, Timings},
    ExecutionBackend, HostCapabilities, HostCapability, HostEnvironment, OpenedInput, RuntimeInput,
    RuntimeOptions,
};
use serde_json::{json, Value};
use std::{error::Error, fs, io, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const SCHEMA: &str = "flux-transitus-c-embedding-v1";
const MAX_CALLS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Prepare,
    Reuse,
    Clone,
    Readmit,
}

impl Route {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "prepare" => Ok(Self::Prepare),
            "reuse" => Ok(Self::Reuse),
            "clone" => Ok(Self::Clone),
            "readmit" => Ok(Self::Readmit),
            _ => Err("expected prepare, reuse, clone or readmit embedding route".into()),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Prepare => "prepare",
            Self::Reuse => "reuse",
            Self::Clone => "clone",
            Self::Readmit => "readmit",
        }
    }
}

struct NoFileInput;

impl RuntimeInput for NoFileInput {
    fn open(&mut self, _: &str) -> io::Result<OpenedInput> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

fn frontend(program: &parser::Program, parse_ns: u128) -> Result<(Prepared<'_>, Value)> {
    let since = Instant::now();
    let mut timing = Timings::default();
    let checked = prepare_timed(program, Mode::Script, &mut timing)?;
    let report = json!({
        "parse_ns": parse_ns,
        "prepare_ns": since.elapsed().as_nanos(),
        "resolve_ns": timing.resolution.as_nanos(),
        "infer_ns": timing.inference.as_nanos(),
        "elaborate_ns": timing.elaboration.as_nanos(),
    });
    Ok((checked, report))
}

fn graph(program: &HirProgram) -> Value {
    json!({
        "expression_nodes": program.arena.len(),
        "definition_groups": program.groups.len(),
        "definitions": program.groups.iter().map(Vec::len).sum::<usize>(),
        "constructors": program.constructors.len(),
    })
}

struct Run<'a> {
    backend: ExecutionBackend,
    options: RuntimeOptions,
    detail: bool,
    status: u8,
    expected: &'a [u8],
}

impl Run<'_> {
    fn execute(&self, ir: ExecutionIr<'_>) -> Result<Value> {
        // Fresh services, captures, arguments and scoped grants each time.
        // The probe observes only authored console output; it never grants
        // ambient file/clock/process permissions to the fixture.
        let (mut files, mut stdin, mut printed) = (NoFileInput, io::empty(), Vec::new());
        let host = HostEnvironment {
            files: &mut files,
            stdin: &mut stdin,
            arguments: &[],
            stdout: &mut printed,
            capabilities: HostCapabilities::NONE.with(HostCapability::ConsoleOutput),
        };
        let started = Instant::now();
        let (output, detail) = self.backend.during(|| {
            if self.detail {
                run_admitted_in_host_phase_detail(ir, host, self.options, None)
                    .map(|(output, report)| (output, Some(report)))
            } else {
                run_admitted_in_host(ir, host, self.options, None).map(|output| (output, None))
            }
        })?;
        let eval_ns = started.elapsed().as_nanos();
        if output.status != self.status || printed != self.expected || !output.stdout.is_empty() {
            return Err(format!(
                "embedding golden mismatch: expected status {} and {} stdout bytes, got status {} and {} stdout bytes",
                self.status,
                self.expected.len(),
                output.status,
                printed.len(),
            )
            .into());
        }
        // The observation and its JSON conversion are outside the measured
        // interval; measured plain arms never request internal phase clocks.
        let detail = detail
            .map(|report| {
                let detail = report.detail.ok_or("missing requested embedding detail")?;
                Ok::<_, Box<dyn Error>>(json!({
                    "executable_admission_ns": report.executable_admission.map(|x| x.as_nanos()),
                    "runtime_startup_ns": report.runtime_startup.as_nanos(),
                    "root_execution_ns": report.root_execution.as_nanos(),
                    "retained_executable_plans": detail.retained_executable_plans,
                    "executable_cache_hits": detail.executable_cache_hits,
                    "executable_cache_misses": detail.executable_cache_misses,
                    "executable_lowering_attempts": detail.executable_lowering_attempts,
                    "executable_verification_attempts": detail.executable_verification_attempts,
                    "executable_lowering_ns": detail.executable_lowering.as_nanos(),
                    "executable_verification_ns": detail.executable_verification.as_nanos(),
                }))
            })
            .transpose()?;
        Ok(json!({
            "eval_ns": eval_ns,
            "status": output.status,
            "checked_stdout_bytes": printed.len(),
            "detail": detail,
        }))
    }
}

fn prepare_once(source: &str) -> Result<(parser::Program, u128)> {
    let started = Instant::now();
    let syntax = parser::parse(source)?;
    Ok((syntax, started.elapsed().as_nanos()))
}

fn batch(source: &str, route: Route, count: usize, run: &Run<'_>) -> Result<Value> {
    let mut samples = Vec::with_capacity(count);
    let mut graph_before = Value::Null;
    let mut graph_after = Value::Null;
    let mut initial_preparation = Value::Null;
    // A seed execution makes the clone and readmission controls operate
    // on an actually warm donor, rather than an already-cold graph.
    let mut seed = Value::Null;
    if route == Route::Prepare {
        for index in 0..count {
            let (parsed, parse_ns) = prepare_once(source)?;
            let (prepared, prep) = frontend(&parsed, parse_ns)?;
            if index == 0 {
                graph_before = graph(prepared.hir());
            }
            samples.push(json!({
                "call": index + 1,
                "state": "cold_prepared",
                "frontend": prep,
                "execution": run.execute(prepared.execution_ir())?,
            }));
            graph_after = graph(prepared.hir());
        }
    } else {
        let (parsed, parse_ns) = prepare_once(source)?;
        let (prepared, prep) = frontend(&parsed, parse_ns)?;
        initial_preparation = prep;
        graph_before = graph(prepared.hir());
        if route != Route::Reuse {
            seed = run.execute(prepared.execution_ir())?;
        }
        for index in 0..count {
            let (state, execution, clone_ns, raw_admission_ns) = match route {
                Route::Reuse => (
                    if index == 0 {
                        "cold_prepared"
                    } else {
                        "warm_prepared"
                    },
                    run.execute(prepared.execution_ir())?,
                    None,
                    None,
                ),
                Route::Clone => {
                    let start = Instant::now();
                    let copy = prepared.hir().clone();
                    let clone_ns = start.elapsed().as_nanos();
                    let start = Instant::now();
                    let admitted = ExecutionIr::admit(&copy)?;
                    let raw_ns = start.elapsed().as_nanos();
                    (
                        "cold_clone",
                        run.execute(admitted)?,
                        Some(clone_ns),
                        Some(raw_ns),
                    )
                }
                Route::Readmit => {
                    let start = Instant::now();
                    let admitted = ExecutionIr::admit(prepared.hir())?;
                    let raw_ns = start.elapsed().as_nanos();
                    (
                        "cold_readmission",
                        run.execute(admitted)?,
                        None,
                        Some(raw_ns),
                    )
                }
                Route::Prepare => unreachable!(),
            };
            samples.push(json!({
                "call": index + 1,
                "state": state,
                "clone_ns": clone_ns,
                "raw_hir_admission_ns": raw_admission_ns,
                "execution": execution,
            }));
        }
        graph_after = graph(prepared.hir());
    }
    if graph_before != graph_after {
        return Err("embedding graph shape changed within batch".into());
    }
    Ok(json!({
        "initial_frontend": initial_preparation,
        "admitted_graph_shape": graph_after,
        "graph_retained_across_calls": route != Route::Prepare,
        "seed_execution_excluded": seed,
        "calls": samples,
    }))
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.as_slice() == ["--version"] {
        println!(
            "{SCHEMA} {} {}",
            flux_lang::LANGUAGE_DRAFT,
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }
    let [backend, policy, route, mode, calls, source, expected_file, status] = args.as_slice()
    else {
        return Err("usage: transitus-c-embedding (hir|vm) (0|1) (prepare|reuse|clone|readmit) (plain|detail) CALLS SOURCE EXPECTED_STDOUT EXPECTED_STATUS".into());
    };
    let execution_backend = match backend.as_str() {
        "hir" => ExecutionBackend::Hir,
        "vm" => ExecutionBackend::Vm,
        _ => return Err("expected explicit hir or vm".into()),
    };
    let optimize = match policy.as_str() {
        "0" => false,
        "1" => true,
        _ => return Err("expected optimization policy 0 or 1".into()),
    };
    let route = Route::parse(route)?;
    let detail = match mode.as_str() {
        "plain" => false,
        "detail" => true,
        _ => return Err("expected plain or detail".into()),
    };
    let count = calls.parse()?;
    if !(2..=MAX_CALLS).contains(&count) {
        return Err("embedding batch requires 2 through 128 calls".into());
    }
    let source = fs::read_to_string(source)?;
    let expected = fs::read(expected_file)?;
    let run = Run {
        backend: execution_backend,
        options: RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        },
        detail,
        status: status.parse()?,
        expected: &expected,
    };
    let batch = batch(&source, route, count, &run)?;
    println!(
        "{}",
        json!({
            "schema": SCHEMA,
            "release": "T.C.01",
            "backend": backend,
            "optimize": optimize,
            "route": route.name(),
            "mode": mode,
            "batch_size": count,
            "batch": batch,
        })
    );
    Ok(())
}
