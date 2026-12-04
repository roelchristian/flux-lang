//! Private Ferrum driver. Link with an already-built Flux library; not a Flux binary target.
use flux_lang::{
    modules,
    semantic::{Mode, Prepared, Timings},
    OpenedInput, ResourceMetrics, RuntimeInput, RuntimeOptions,
};
use std::{
    env, fs,
    hint::black_box,
    io::{self, Cursor, Write},
    path::Path,
    time::Instant,
};

type Result<T> = std::result::Result<T, String>;
const MAX_ROUNDS: usize = 10_000;
const SCHEMA: &str = "flux-ferrum-phase-probe-v1";
const STATE_FIXTURE: &str = r#"<< io
!^ =>
    first := !^ io.readln
    eof := !^ io.readln
    ! print (?? "missing" first, ?+ eof)
    23n
"#;

#[derive(Clone, Copy)]
struct Sample<'a> {
    stdin: &'a [u8],
    stdout: &'a [u8],
    status: u8,
    optimize: bool,
}

#[derive(Default)]
struct DenyFiles {
    attempts: usize,
}

impl RuntimeInput for DenyFiles {
    fn open(&mut self, _path: &str) -> io::Result<OpenedInput> {
        self.attempts += 1;
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

fn execute(
    prepared: &Prepared<'_>,
    sample: Sample<'_>,
    profile: bool,
) -> Result<(u128, Option<ResourceMetrics>)> {
    let mut input = DenyFiles::default();
    let mut stdin = Cursor::new(sample.stdin);
    // Capture rendering without blocking on a terminal or timing validation.
    let mut stdout = Vec::with_capacity(sample.stdout.len());
    let options = RuntimeOptions {
        optimize: sample.optimize,
        ..Default::default()
    };
    let begin = Instant::now();
    let result = if profile {
        prepared
            .run_with_host_resource_metrics(&mut input, &mut stdin, &[], &mut stdout, options)
            .map(|(out, metrics)| (out, Some(metrics)))
    } else {
        prepared
            .run_with_host_options(&mut input, &mut stdin, &[], &mut stdout, options)
            .map(|out| (out, None))
    };
    let elapsed = begin.elapsed().as_nanos();
    let (out, metrics) = result.map_err(|error| format!("{error:?}"))?;
    if stdout != sample.stdout || out.status != sample.status || !out.stdout.is_empty() {
        return Err(format!(
            "oracle mismatch: expected status {} and stdout {:?}; got status {}, sink {:?}, returned stdout {:?}",
            sample.status,
            String::from_utf8_lossy(sample.stdout),
            out.status,
            String::from_utf8_lossy(&stdout),
            out.stdout
        ));
    }
    if input.attempts != 0 || stdin.position() != sample.stdin.len() as u64 {
        return Err("fixture attempted a file read or did not consume its exact stdin".into());
    }
    if let Some(observation) = metrics.as_ref() {
        if observation.output_bytes != sample.stdout.len() as u64
            || observation.input_bytes != sample.stdin.len() as u64
        {
            return Err("resource profile does not match exact observed input/output".into());
        }
    }
    Ok((elapsed, metrics))
}

fn compile(path: &Path, rounds: usize, warmups: usize, out: &mut dyn Write) -> Result<()> {
    let mut rows = Vec::with_capacity(rounds);
    for index in 0..rounds + warmups {
        let begin = Instant::now();
        let loaded = modules::load(path).map_err(|error| error.diagnostic())?;
        let load = begin.elapsed();
        let mut phases = Timings::default();
        let prepared = loaded
            .prepare_timed(Mode::Script, &mut phases)
            .map_err(|error| loaded.diagnostic(&error))?;
        let total = begin.elapsed();
        // Keep the admitted graph alive through the measurement boundary.
        black_box(&prepared);
        if index >= warmups {
            rows.push((total, load, phases, loaded.sources.files().len()));
        }
    }
    writeln!(out, "{SCHEMA}\tcompile\t{rounds}\t{warmups}").map_err(io_error)?;
    for (i, (total, load, phases, sources)) in rows.into_iter().enumerate() {
        writeln!(
            out,
            "{i}\t{}\t{}\t{}\t{}\t{}\t{sources}",
            total.as_nanos(),
            load.as_nanos(),
            phases.resolution.as_nanos(),
            phases.inference.as_nanos(),
            phases.elaboration.as_nanos()
        )
        .map_err(io_error)?;
    }
    Ok(())
}

fn prepared(
    path: &Path,
    sample: Sample<'_>,
    rounds: usize,
    warmups: usize,
    out: &mut dyn Write,
) -> Result<()> {
    // Source/module loading and independent admission happen exactly once,
    // outside the warmup, trial, resource-ledger and reporting loops.
    let loaded = modules::load(path).map_err(|error| error.diagnostic())?;
    let graph = loaded
        .prepare(Mode::Script)
        .map_err(|error| loaded.diagnostic(&error))?;
    let mut rows = Vec::with_capacity(rounds);
    for index in 0..rounds + warmups {
        let first_is_profile = index % 2 != 0;
        let first = execute(&graph, sample, first_is_profile)?;
        let second = execute(&graph, sample, !first_is_profile)?;
        let (plain, profiled) = if first_is_profile {
            (second, first)
        } else {
            (first, second)
        };
        let metrics = profiled.1.ok_or("profile observation missing")?;
        if index >= warmups {
            rows.push((first_is_profile, plain.0, profiled.0, metrics));
        }
    }
    writeln!(
        out,
        "{SCHEMA}\tprepared\t{rounds}\t{warmups}\t1\t{}\t{}",
        u8::from(sample.optimize),
        sample.status
    )
    .map_err(io_error)?;
    for (i, (first_is_profile, plain, profiled, metrics)) in rows.into_iter().enumerate() {
        let order = if first_is_profile { "BA" } else { "AB" };
        writeln!(
            out,
            "{i}\t{order}\t{plain}\t{profiled}\t{}\t{}\t{}\t{}\t{}",
            metrics.work_units,
            metrics.input_bytes,
            metrics.output_bytes,
            metrics.tracked_peak_bytes,
            metrics.peak_frames
        )
        .map_err(io_error)?;
    }
    Ok(())
}

fn self_test(out: &mut dyn Write) -> Result<()> {
    let loaded = modules::load_virtual("ferrum-state.flx", STATE_FIXTURE)
        .map_err(|error| error.diagnostic())?;
    let graph = loaded
        .prepare(Mode::Script)
        .map_err(|error| loaded.diagnostic(&error))?;
    for i in 0..16 {
        // A stale value or cursor is now observable: every cycle changes
        // input bytes; both runtime paths must re-read and print them.
        let input = format!("sample-{i:02}\n");
        let expected = format!("(sample-{i:02}, 0b)\n");
        let sample = Sample {
            stdin: input.as_bytes(),
            stdout: expected.as_bytes(),
            status: 23,
            optimize: i % 2 == 0,
        };
        execute(&graph, sample, false)?;
        execute(&graph, sample, true)?;
    }
    writeln!(out, "{SCHEMA}\tself-test\t1\t16\t32").map_err(io_error)
}

fn io_error(error: io::Error) -> String {
    error.to_string()
}

fn count(value: &str, min: usize) -> Result<usize> {
    value
        .parse::<usize>()
        .ok()
        .filter(|v| (min..=MAX_ROUNDS).contains(v))
        .ok_or_else(|| format!("expected count {min}..={MAX_ROUNDS}, got {value:?}"))
}

fn driver(args: &[String], mut out: impl Write) -> Result<()> {
    match args {
        [mode, source, rounds, warmups] if mode == "compile" => {
            compile(Path::new(source), count(rounds, 1)?, count(warmups, 0)?, &mut out)
        }
        [mode, source, expected, stdin_path, status, optimize, rounds, warmups]
            if mode == "prepared" =>
        {
            let stdout = fs::read(expected).map_err(io_error)?;
            let stdin = fs::read(stdin_path).map_err(io_error)?;
            let sample = Sample {
                stdin: &stdin,
                stdout: &stdout,
                status: status.parse().map_err(|_| "invalid fixture exit status")?,
                optimize: match optimize.as_str() {
                    "0" => false,
                    "1" => true,
                    _ => return Err("expected optimizer policy 0 or 1".into()),
                },
            };
            prepared(Path::new(source), sample, count(rounds, 1)?, count(warmups, 0)?, &mut out)
        }
        [mode] if mode == "self-test" => self_test(&mut out),
        _ => Err("usage: phase_probe self-test | compile SOURCE ROUNDS WARMUPS | prepared SOURCE STDOUT STDIN STATUS OPTIMIZE ROUNDS WARMUPS".into()),
    }
}

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if let Err(error) = driver(&args, io::stdout().lock()) {
        eprintln!("Ferrum phase probe: {error}");
        std::process::exit(1);
    }
}
