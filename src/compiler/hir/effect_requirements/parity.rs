//! Exercise the force-time host boundary independently of its HIR summary.
use super::*;
use crate::{
    hir_eval, parser,
    semantic::{prepare, Mode},
    HostCapabilities, HostEnvironment, OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::io::{self, Cursor};

const IMPORTS: &str = r#"<<"io"
<<"fs"
<<"sys"
<<"csv"
<<"arrow"
<<"parquet"
<<"clock"
<<"act"
row ::
    item : z
"#;

#[derive(Default)]
struct Probe {
    opened: Vec<String>,
    clocks: Vec<&'static str>,
}

impl RuntimeInput for Probe {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.opened.push(path.to_owned());
        let bytes = if path.ends_with(".csv") {
            &b"item\n17\n"[..]
        } else {
            &b"not an Arrow or Parquet file"[..]
        };
        Ok(OpenedInput {
            reader: Box::new(Cursor::new(bytes)),
            byte_len: Some(bytes.len() as u64),
        })
    }

    fn wall_clock_ns(&mut self) -> io::Result<i128> {
        self.clocks.push("wall");
        Ok(-17)
    }

    fn monotonic_clock_ns(&mut self) -> io::Result<i128> {
        self.clocks.push("monotonic");
        Ok(23)
    }
}

fn checked(extra: &str, entry: &str) -> HirProgram {
    let source = format!("{IMPORTS}{extra}\n{entry}");
    let parsed = parser::parse(&source).unwrap_or_else(|error| panic!("{error}: {source}"));
    prepare(&parsed, Mode::Script)
        .unwrap_or_else(|error| panic!("{error}: {source}"))
        .hir()
        .clone()
}

fn run(
    program: &HirProgram,
    grants: HostCapabilities,
    optimize: bool,
) -> (Result<u8, Error>, Probe, u64, Vec<u8>) {
    let mut provider = Probe::default();
    let mut stdin = Cursor::new(b"line\n");
    let mut stdout = Vec::new();
    let result = hir_eval::run_in_host(
        program,
        HostEnvironment {
            files: &mut provider,
            stdin: &mut stdin,
            arguments: &[],
            stdout: &mut stdout,
            capabilities: grants,
        },
        RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        },
    )
    .map(|output| output.status);
    (result, provider, stdin.position(), stdout)
}

fn assert_denial(error: Error, capability: HostCapability, outcome: &str) {
    let diagnostic = capability.diagnostic();
    if outcome.is_empty() {
        assert!(error.message.contains(&diagnostic), "{error:?}");
        return;
    }
    assert!(error.message.contains(outcome), "{error:?}");
    assert!(
        error
            .structured()
            .unwrap()
            .related
            .iter()
            .any(|note| note.label == diagnostic),
        "{error:?}"
    );
}

#[test]
fn direct_leaf_summaries_correspond_to_runtime_denials() {
    use HostCapability::*;
    let rows = "empty : #row := #[]\n";
    for (extra, statement, capability, outcome) in [
        (
            "",
            "v := ^? ! io.read \"sample.txt\"",
            FileRead,
            "ioerr: denied sample.txt",
        ),
        (
            "",
            "v := ^? ! fs.exists \"sample.txt\"",
            FileRead,
            "ioerr: denied sample.txt",
        ),
        (
            "",
            "v := ^? ! fs.ls \"sample-dir\"",
            FileRead,
            "ioerr: denied sample-dir",
        ),
        (
            "",
            "v : #row := ^? ! csv.read \"sample.csv\"",
            FileRead,
            "csverr: fileerr denied sample.csv",
        ),
        (
            "",
            "v : #row := ^? ! arrow.read \"sample.arrow\"",
            FileRead,
            "dataerr: dataio denied sample.arrow",
        ),
        (
            "",
            "v : #row := ^? ! parquet.read \"sample.parquet\"",
            FileRead,
            "dataerr: dataio denied sample.parquet",
        ),
        (
            "",
            "^? ! io.write \"never-written.txt\" \"body\"",
            FileWrite,
            "ioerr: denied never-written.txt",
        ),
        (
            "",
            "^? ! fs.mkdir \"never-created-dir\"",
            FileWrite,
            "ioerr: denied never-created-dir",
        ),
        (
            rows,
            "^? ! csv.write \"never-written.csv\" empty",
            FileWrite,
            "csverr: fileerr denied never-written.csv",
        ),
        (
            rows,
            "^? ! arrow.write \"never-written.arrow\" empty",
            FileWrite,
            "dataerr: dataio denied never-written.arrow",
        ),
        (
            rows,
            "^? ! parquet.write \"never-written.parquet\" empty",
            FileWrite,
            "dataerr: dataio denied never-written.parquet",
        ),
        (
            "",
            "^? ! io.println \"hidden\"",
            ConsoleOutput,
            "ioerr: denied stdout",
        ),
        (
            "",
            "v := ^? ! io.readln",
            ConsoleInput,
            "ioerr: denied stdin",
        ),
        (
            "",
            "v := ^? ! sys.env \"FLUX_EFFECT_PARITY_TEST\"",
            Environment,
            "ioerr: denied FLUX_EFFECT_PARITY_TEST",
        ),
        ("", "v := ! sys.args", Arguments, ""),
        ("", "v := ! sys.pid", ProcessId, ""),
        ("", "v := ^? ! clock.now", Clock, "ioerr: denied clock.now"),
        (
            "",
            "v := ^? ! clock.monotonic",
            Clock,
            "ioerr: denied clock.monotonic",
        ),
    ] {
        let program = checked(extra, &format!("!^ =>\n    {statement}\n    ()\n"));
        let summary = checked_entry_effects(&program).unwrap();
        // The top-level empty table is not yet known to the prototype as
        // pure, but its ordinary load is not an effect of the entry.
        assert_eq!(
            summary.force,
            EffectRequirements::one(capability),
            "{statement}"
        );
        for optimize in [false, true] {
            let (result, probe, consumed, output) = run(&program, HostCapabilities::NONE, optimize);
            assert_denial(result.unwrap_err(), capability, outcome);
            assert!(probe.opened.is_empty() && probe.clocks.is_empty());
            assert_eq!(consumed, 0);
            assert!(output.is_empty());
        }
    }
}

#[test]
fn granting_only_a_leaf_capability_reaches_the_exact_provider() {
    use HostCapability::*;
    for optimize in [false, true] {
        let program = checked(
            "",
            "!^ =>\n    data : #row := ^? ! csv.read \"sample.csv\"\n    ()\n",
        );
        let (result, probe, consumed, output) =
            run(&program, HostCapabilities::NONE.with(FileRead), optimize);
        assert_eq!(result.unwrap(), 0);
        assert_eq!(probe.opened, ["sample.csv"]);
        assert!(probe.clocks.is_empty() && output.is_empty());
        assert_eq!(consumed, 0);

        let clocks = checked(
            "",
            "!^ =>\n    a := ^? ! clock.now\n    b := ^? ! clock.monotonic\n    ()\n",
        );
        let (result, probe, consumed, output) =
            run(&clocks, HostCapabilities::NONE.with(Clock), optimize);
        assert_eq!(result.unwrap(), 0);
        assert_eq!(probe.clocks, ["wall", "monotonic"]);
        assert!(probe.opened.is_empty() && output.is_empty());
        assert_eq!(consumed, 0);

        let line = checked("", "!^ =>\n    line := ^? ! io.readln\n    ()\n");
        let (result, probe, consumed, output) =
            run(&line, HostCapabilities::NONE.with(ConsoleInput), optimize);
        assert_eq!(result.unwrap(), 0);
        assert!(probe.opened.is_empty() && probe.clocks.is_empty() && output.is_empty());
        assert_eq!(consumed, 5);
    }
}

#[test]
fn opaque_arrow_fold_still_checks_read_before_opening_or_invoking() {
    let declarations = r#"
explode(acc:n, batch:#row):(n,b) := (// acc 0n, 0b)
"#;
    let program = checked(
        declarations,
        "!^ =>\n    v := ^? ! arrow.fold_until \"sample.arrow\" 1n &explode\n    ()\n",
    );
    assert_eq!(
        checked_entry_effects(&program).unwrap().force,
        EffectRequirements::Unknown
    );
    for backend in [
        crate::ExecutionBackend::Default,
        crate::ExecutionBackend::Vm,
    ] {
        backend.during(|| {
            for optimize in [false, true] {
                let (result, probe, _, output) = run(&program, HostCapabilities::NONE, optimize);
                assert_denial(
                    result.unwrap_err(),
                    HostCapability::FileRead,
                    "dataerr: dataio denied sample.arrow",
                );
                assert!(probe.opened.is_empty() && output.is_empty());
                let (result, probe, _, _) = run(
                    &program,
                    HostCapabilities::NONE.with(HostCapability::FileRead),
                    optimize,
                );
                assert_eq!(probe.opened, ["sample.arrow"]);
                assert!(!result.unwrap_err().message.contains("denied"));
            }
        });
    }
}

#[test]
fn one_force_keeps_nested_suspensions_and_unexecuted_top_level_actions_inert() {
    let program = checked(
        "pending := io.write \"never-written\" \"body\"\n",
        r#" ! =>
    nested := ! (act.pure (io.read "deferred.txt"))
    clock := clock.now
    result := ! (act.pure clock)
    ()
"#
        .trim_start(),
    );
    let summary = checked_entry_effects(&program).unwrap();
    assert_eq!(summary.build, EffectRequirements::NONE);
    assert_eq!(summary.force, EffectRequirements::NONE);
    for optimize in [false, true] {
        let (result, probe, consumed, output) = run(&program, HostCapabilities::NONE, optimize);
        assert_eq!(result.unwrap(), 0);
        assert!(probe.opened.is_empty() && probe.clocks.is_empty() && output.is_empty());
        assert_eq!(consumed, 0);
    }
}
