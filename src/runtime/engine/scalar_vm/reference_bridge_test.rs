//! Exercise the actual reference boundary, not unsupported-source refusal.
//! This module and its one-shot tripwire never exist in production builds.
use super::super::audit::Request;
use crate::{
    hir::ExecutionIr, hir_eval, parser, semantic, ExecutionBackend, HostCapabilities,
    HostCapability, HostEnvironment, OpenedInput, RuntimeInput, RuntimeOptions,
};
use serde_json::Value;
use std::{
    cell::Cell,
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

thread_local! {
    static FORCE_AT: Cell<Option<usize>> = const { Cell::new(None) };
}

pub(super) fn take_at(start: usize) -> bool {
    FORCE_AT.get() == Some(start) && FORCE_AT.take().is_some()
}

fn inject_at<T>(start: usize, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) {
            FORCE_AT.set(self.0);
        }
    }
    let _restore = Restore(FORCE_AT.replace(Some(start)));
    run()
}

struct AuditDir(PathBuf);

impl AuditDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "flux-injected-reference-bridge-{}-{n}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => panic!("could not create audit directory: {err}"),
            }
        }
    }
}

impl Drop for AuditDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Clock(usize);

impl RuntimeInput for Clock {
    fn open(&mut self, _: &str) -> io::Result<OpenedInput> {
        panic!("the fixture does not open files");
    }

    fn wall_clock_ns(&mut self) -> io::Result<i128> {
        self.0 += 1;
        Ok(-10_001)
    }
}

#[test]
fn transitus_b14_injected_reference_bridge_refuses_once_without_executing_hir() {
    // Known positive checked fixture: prefix write, controlled clock call,
    // suffix write of its deterministic result.
    let source = include_str!("../../../../tests/fixtures/effects/control/host-clock-now.flx");
    let syntax = parser::parse(source).unwrap();
    let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    let ir = ExecutionIr::admit(checked.hir()).unwrap();
    let force_start = source.find("! clock.now").unwrap();
    let caps = HostCapabilities::NONE
        .with(HostCapability::ConsoleOutput)
        .with(HostCapability::Clock);
    let audit_dir = AuditDir::new();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend| {
            let mut clock = Clock::default();
            let mut output = Vec::new();
            let result = backend.during(|| {
                hir_eval::run_admitted_in_host(
                    ir,
                    HostEnvironment {
                        files: &mut clock,
                        stdin: &mut io::empty(),
                        arguments: &[],
                        stdout: &mut output,
                        capabilities: caps,
                    },
                    RuntimeOptions {
                        optimize,
                        ..RuntimeOptions::default()
                    },
                    None,
                )
            });
            (result.map(|out| out.status), output, clock.0)
        };
        // This exact source executes under both explicit backends when the
        // test hook is absent. It cannot test admission denial by accident.
        #[cfg(not(feature = "vm-only-qualification"))]
        let positive_backends = [ExecutionBackend::Hir, ExecutionBackend::Vm];
        #[cfg(feature = "vm-only-qualification")]
        let positive_backends = [ExecutionBackend::Default, ExecutionBackend::Vm];
        for backend in positive_backends {
            let (result, out, clock_calls) = run(backend);
            assert_eq!(result, Ok(0));
            assert_eq!(out, b"before\nok -10001\n");
            assert_eq!(clock_calls, 1);
        }
        let sidecar = audit_dir.0.join(format!("optimized-{optimize}.jsonl"));
        let (result, out, clock_calls) = Request::during_strict_test(sidecar.clone(), || {
            inject_at(force_start, || run(ExecutionBackend::Vm))
        });
        let error = result.unwrap_err();
        assert_eq!(error.start, force_start);
        assert_eq!(
            error.message,
            "R0002: strict backend audit refused reference evaluator re-entry within an admitted VM region"
        );
        assert_eq!(out, b"before\n", "no duplicate prefix or post-force write");
        assert_eq!(clock_calls, 0, "the attempted HIR force never ran");

        let contents = fs::read_to_string(sidecar).unwrap();
        let mut rows = contents.lines();
        let row: Value = serde_json::from_str(rows.next().unwrap()).unwrap();
        assert!(rows.next().is_none(), "must not restart execution");
        assert_eq!(row["schema"], 2);
        assert_eq!(row["backend"], "vm");
        assert_eq!(row["reference_audit"], "strict");
        assert_eq!(row["image_entries"], 1);
        for name in [
            "hir_eval_entries",
            "hir_fallback_entries",
            "hir_root_action_entries",
            "unsupported_entries",
        ] {
            assert_eq!(row[name], 0, "{name}");
        }
        assert_eq!(row["paths"]["root_action_forced"], 1);
        assert_eq!(row["paths"]["host_leaf_entered"], 1);
        assert_eq!(row["paths"]["host_leaf_returned"], 1);
        assert_eq!(row["reference_eval_entries"], 1, "one attempted entry");
        assert_eq!(row["reference_reentries_refused"], 1);
        let trace = &row["reference_trace"];
        assert_eq!(trace["version"], 1);
        assert_eq!(trace["recorded"], 1);
        assert_eq!(trace["dropped"], 0);
        assert_eq!(trace["complete"], true);
        assert_eq!(trace["allocation_failed"], false);
        let entries = trace["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry["number"], 1);
        assert!(entry["parent"].is_null());
        assert_eq!(entry["owner"], "vm");
        assert_eq!(entry["stage"], "root_force");
        assert_eq!(entry["family"], "call");
        assert_eq!(entry["refused"], true);
        assert_eq!(entry["hir_dispatches"], 0);
        assert!(entry["delegate"].is_null());
        assert_eq!(entry["start"], force_start);
        assert_eq!(entry["end"], error.structured().unwrap().primary.end);
        assert_eq!(entry["machine"]["expr_id"], entry["expr_id"]);
        assert_eq!(entry["machine"]["instruction"], "force");
        assert!(entry["machine"]["pc"].is_u64());
        assert!(entry["machine"]["function"].is_u64());
    }
}
