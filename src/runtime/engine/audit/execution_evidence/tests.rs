use super::*;
use crate::{
    hir::{ExecutionIr, ExprId},
    hir_eval::engine::audit::Request,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend, HostCapabilities, HostCapability, HostEnvironment,
    OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::{
    io,
    sync::atomic::{AtomicUsize, Ordering},
};

const READS: &str = "<< io\nread(path:s) := ! =>\n    ! io.read path\nfirst := read \"first\"\nsecond := read \"second\"\n";
const REPLAY: &str =
    "!^ =>\n    a := ^? ! first\n    b := ^? ! second\n    c := ^? ! first\n    ! print (a,b,c)\n";
const RECOVER: &str = "!^ =>\n    ! print \"before\"\n    a := ^= (! first) =>\n        _ : \"recovered\"\n    ! print a\n    b := ^? ! second\n    ! print b\n";
const EMPTY: &str = "! =>\n    ()\n";

#[derive(Default)]
struct Inputs {
    opens: Vec<String>,
    interrupt: Option<CancellationToken>,
}

impl RuntimeInput for Inputs {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.opens.push(path.to_owned());
        if let Some(token) = &self.interrupt {
            token.cancel();
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(OpenedInput {
            reader: Box::new(io::Cursor::new(path.as_bytes().to_vec())),
            byte_len: Some(path.len() as u64),
        })
    }
}

fn audited(run: impl FnOnce()) -> Vec<Value> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "flux-execution-evidence-{}-{}.jsonl",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    Request::during_strict_test(path.clone(), || ExecutionBackend::Vm.during(run));
    let contents = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_file(path);
    contents
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn assert_origin(row: &Value, name: &str) {
    for field in [
        "source_api",
        "path_api",
        "prepared_api",
        "admitted_api",
        "hir_api",
    ] {
        assert_eq!(row["paths"][field], usize::from(field == name), "{row}");
    }
    assert_eq!(row["backend"], "vm", "{row}");
    for field in [
        "hir_eval_entries",
        "hir_fallback_entries",
        "hir_root_action_entries",
        "reference_eval_entries",
        "reference_reentries_refused",
        "unsupported_entries",
    ] {
        assert_eq!(row[field], 0, "{field}: {row}");
    }
}

#[test]
fn canonical_embedding_reports_exact_outer_ingress_guard_and_cancellation_events() {
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..Default::default()
        };
        let rows = audited(|| {
            let direct =
                crate::run_source_with_options("!^ =>\n    ! print (+ 20z 22z)\n", options)
                    .unwrap();
            assert_eq!(direct.stdout, "42\n");
            let active_source = format!("{READS}{REPLAY}");
            let active_syntax = parser::parse(&active_source).unwrap();
            let active = prepare(&active_syntax, Mode::Script).unwrap();
            let passive_syntax = parser::parse(&format!("{READS}{EMPTY}")).unwrap();
            let passive = prepare(&passive_syntax, Mode::Script).unwrap();
            let mut input = Inputs::default();
            let mut stdout = Vec::new();
            macro_rules! host {
                ($grants:expr) => {
                    HostEnvironment {
                        files: &mut input,
                        stdin: &mut io::empty(),
                        arguments: &[],
                        stdout: &mut stdout,
                        capabilities: $grants,
                    }
                };
            }
            passive
                .run_in_host(host!(HostCapabilities::NONE), options)
                .unwrap();
            let denied = active
                .run_in_host(host!(HostCapabilities::NONE), options)
                .unwrap_err();
            assert!(denied.message.contains("denied first"));
            assert!(input.opens.is_empty());
            assert!(stdout.is_empty());
            let grants = HostCapabilities::NONE
                .with(HostCapability::FileRead)
                .with(HostCapability::ConsoleOutput);
            crate::hir_eval::run_admitted_in_host(
                ExecutionIr::admit(active.hir()).unwrap(),
                host!(grants),
                options,
                None,
            )
            .unwrap();
            assert_eq!(input.opens, ["first", "second", "first"]);
            assert_eq!(stdout, b"(first, second, first)\n");
            input.opens.clear();
            stdout.clear();
            let token = CancellationToken::new();
            input.interrupt = Some(token.clone());
            let cancel_source = format!("{READS}{RECOVER}");
            let cancel_syntax = parser::parse(&cancel_source).unwrap();
            let cancel = prepare(&cancel_syntax, Mode::Script).unwrap();
            let error = cancel
                .run_in_host_cancellation(host!(grants), options, &token)
                .unwrap_err();
            assert_eq!(error.message, "R0001: execution cancelled");
            assert_eq!(error.start, cancel_source.find("! io.read").unwrap());
            assert_eq!(input.opens, ["first"]);
            assert_eq!(stdout, b"before\n");
        });
        assert_eq!(rows.len(), 5);
        for (row, (api, guards, denied, cancelled, forces)) in rows.iter().zip([
            ("source_api", 1, 0, 0, 1),
            ("prepared_api", 0, 0, 0, 0),
            ("prepared_api", 1, 1, 0, 1),
            ("admitted_api", 4, 0, 0, 4),
            ("prepared_api", 2, 0, 1, 2),
        ]) {
            assert_origin(row, api);
            assert_eq!(row["paths"]["authority_guard"], guards, "{row}");
            assert_eq!(row["paths"]["authority_denied"], denied, "{row}");
            assert_eq!(row["paths"]["cancel"], cancelled, "{row}");
            assert_eq!(row["paths"]["host_force"], forces, "{row}");
        }
    }
}

#[test]
fn failed_frontends_and_admissions_leave_no_row_or_origin_for_the_next_execution() {
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..Default::default()
        };
        let syntax = parser::parse(EMPTY).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let rows = audited(|| {
            assert!(crate::run_source_with_options(";", options).is_err());
            assert!(crate::run_source_with_options("missing_name", options).is_err());
            crate::check_source(EMPTY).unwrap();
            ExecutionIr::admit(prepared.hir()).unwrap();
            prepared.executable_ir_summary().unwrap();
            let mut forged = prepared.hir().clone();
            forged.entry = Some(ExprId(usize::MAX));
            assert!(ExecutionIr::admit(&forged).is_err());
            let mut input = Inputs::default();
            let mut output = Vec::new();
            macro_rules! host {
                () => {
                    HostEnvironment {
                        files: &mut input,
                        stdin: &mut io::empty(),
                        arguments: &[],
                        stdout: &mut output,
                        capabilities: HostCapabilities::NONE,
                    }
                };
            }
            assert!(crate::hir_eval::run_in_host(&forged, host!(), options).is_err());
            let cancelled = CancellationToken::new();
            cancelled.cancel();
            assert!(prepared
                .run_in_host_cancellation(host!(), options, &cancelled)
                .is_err());
            let unrelated = CancellationToken::new();
            unrelated.cancel(); // Never supplied or observed by this execution.
            prepared.run_in_host(host!(), options).unwrap();
            crate::hir_eval::run_admitted_in_host(prepared.execution_ir(), host!(), options, None)
                .unwrap();
            crate::hir_eval::run_in_host(prepared.hir(), host!(), options).unwrap();
            let uncancelled = CancellationToken::new();
            prepared
                .run_in_host_cancellation(host!(), options, &uncancelled)
                .unwrap();
            crate::run_source_with_options(EMPTY, options).unwrap();
        });
        assert_eq!(rows.len(), 5);
        for (row, api) in rows.iter().zip([
            "prepared_api",
            "admitted_api",
            "hir_api",
            "prepared_api",
            "source_api",
        ]) {
            assert_origin(row, api);
            assert_eq!(row["paths"]["authority_guard"], 0);
            assert_eq!(row["paths"]["cancel"], 0);
        }
    }
}

#[test]
fn pending_ingress_is_consumed_once_and_unwinds_without_restoring_a_previous_api() {
    assert_eq!(take_execution_api(), None);
    {
        let _source = execution_api_scope(ExecutionApi::Source);
        {
            let _prepared = execution_api_scope(ExecutionApi::Prepared);
            let _admitted = execution_api_scope(ExecutionApi::Admitted);
            assert_eq!(take_execution_api(), Some(ExecutionApi::Source));
        }
        assert_eq!(take_execution_api(), None);
        {
            let _nested = execution_api_scope(ExecutionApi::Admitted);
            assert_eq!(take_execution_api(), Some(ExecutionApi::Admitted));
        }
        assert_eq!(take_execution_api(), None);
    }
    let result = std::panic::catch_unwind(|| {
        let _source = execution_api_scope(ExecutionApi::Source);
        panic!("intentional frontend unwind");
    });
    assert!(result.is_err());
    let _prepared = execution_api_scope(ExecutionApi::Prepared);
    assert_eq!(take_execution_api(), Some(ExecutionApi::Prepared));
}

#[test]
fn host_reentry_is_independent_even_when_the_nested_execution_has_no_audit() {
    const CHILD: &str = "<< io\n!^ =>\n    value := ^? ! io.read \"child\"\n    ()\n";
    struct Reentrant {
        options: RuntimeOptions,
    }
    impl RuntimeInput for Reentrant {
        fn open(&mut self, _: &str) -> io::Result<OpenedInput> {
            let syntax = parser::parse(CHILD).unwrap();
            let prepared = prepare(&syntax, Mode::Script).unwrap();
            for audited in [true, false] {
                let token = CancellationToken::new();
                let mut child = Inputs {
                    interrupt: Some(token.clone()),
                    ..Default::default()
                };
                let mut execute = || {
                    crate::hir_eval::run_admitted_in_host(
                        prepared.execution_ir(),
                        HostEnvironment {
                            files: &mut child,
                            stdin: &mut io::empty(),
                            arguments: &[],
                            stdout: &mut Vec::new(),
                            capabilities: HostCapabilities::ALL,
                        },
                        self.options,
                        Some(&token),
                    )
                };
                let error = if audited {
                    execute()
                } else {
                    Request::during_disabled_test(execute)
                }
                .unwrap_err();
                assert_eq!(error.message, "R0001: execution cancelled");
            }
            let nested =
                crate::run_source_with_options("!^ =>\n    ! print \"nested\"\n", self.options)
                    .unwrap();
            assert_eq!(nested.stdout, "nested\n");
            Ok(OpenedInput {
                reader: Box::new(io::Cursor::new(b"outer")),
                byte_len: Some(5),
            })
        }
    }
    let source = "<< io\n!^ =>\n    ! print \"before\"\n    value := ^? ! io.read \"outer\"\n    ! print value\n";
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..Default::default()
        };
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let mut output = Vec::new();
        let rows = audited(|| {
            prepared
                .run_in_host_cancellation(
                    HostEnvironment {
                        files: &mut Reentrant { options },
                        stdin: &mut io::empty(),
                        arguments: &[],
                        stdout: &mut output,
                        capabilities: HostCapabilities::ALL,
                    },
                    options,
                    &CancellationToken::new(),
                )
                .unwrap();
        });
        assert_eq!(output, b"before\nouter\n");
        assert_eq!(rows.len(), 3);
        for (row, api, guards, cancelled) in [
            (&rows[0], "admitted_api", 1, 1),
            (&rows[1], "source_api", 1, 0),
            (&rows[2], "prepared_api", 3, 0),
        ] {
            assert_origin(row, api);
            assert_eq!(row["paths"]["authority_guard"], guards, "{row}");
            assert_eq!(row["paths"]["cancel"], cancelled, "{row}");
        }
    }
}

#[test]
fn static_unsupported_receipt_cannot_claim_execution_ingress_or_runtime_events() {
    let source = concat!(
        include_str!(
            "../../../../../tests/fixtures/consummatio/unowned-generic-dense-division.flx"
        ),
        "!^ =>\n    ! print \"before\"\n    ! print (ratio ())\n",
    );
    for optimize in [false, true] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let mut output = Vec::new();
        let rows = audited(|| {
            let error = prepared
                .run_in_host(
                    HostEnvironment {
                        files: &mut Inputs::default(),
                        stdin: &mut io::empty(),
                        arguments: &[],
                        stdout: &mut output,
                        capabilities: HostCapabilities::ALL,
                    },
                    RuntimeOptions {
                        optimize,
                        ..Default::default()
                    },
                )
                .unwrap_err();
            assert!(error.message.contains("VM backend cannot own"));
        });
        assert!(output.is_empty());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["backend"], "none");
        assert_eq!(rows[0]["unsupported_entries"], 1);
        for field in [
            "source_api",
            "path_api",
            "prepared_api",
            "admitted_api",
            "hir_api",
            "authority_guard",
            "authority_denied",
            "cancel",
        ] {
            assert_eq!(rows[0]["paths"][field], 0, "{field}: {}", rows[0]);
        }
    }
}

#[test]
fn actual_startup_poll_records_cancellation_before_eval_without_borrowing_caller_evidence() {
    let syntax = parser::parse(EMPTY).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let caller = ExecutionEvidence::new(Some(ExecutionApi::Admitted));
        caller.begin();
        let _caller = ExecutionScope::enter(Some(&caller));
        let token = CancellationToken::new();
        let rows = audited(|| {
            let error = crate::hir_eval::cancellation::during_poll_countdown(0, || {
                prepared.run_in_host_cancellation(
                    HostEnvironment {
                        files: &mut Inputs::default(),
                        stdin: &mut io::empty(),
                        arguments: &[],
                        stdout: &mut Vec::new(),
                        capabilities: HostCapabilities::NONE,
                    },
                    RuntimeOptions {
                        optimize,
                        ..Default::default()
                    },
                    &token,
                )
            })
            .unwrap_err();
            assert_eq!(error.message, "R0001: execution cancelled");
        });
        assert!(token.is_cancelled());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["backend"], "none");
        assert_eq!(rows[0]["paths"]["cancel"], 1);
        assert_eq!(rows[0]["unsupported_entries"], 0);
        for field in [
            "source_api",
            "path_api",
            "prepared_api",
            "admitted_api",
            "hir_api",
            "authority_guard",
            "authority_denied",
        ] {
            assert_eq!(rows[0]["paths"][field], 0, "{field}: {}", rows[0]);
        }
        assert_eq!(caller.0.cancelled.get(), 0);
        assert_eq!(caller.0.guards.get(), 0);
    }
}

#[test]
fn audit_evidence_does_not_change_tracked_resources_or_ordered_effects() {
    let source = "!^ =>\n    ! print (+ 20z 22z)\n";
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let profile = || {
            let mut output = Vec::new();
            let (result, resources) = ExecutionBackend::Vm
                .during(|| {
                    prepared.run_with_host_resource_metrics(
                        &mut Inputs::default(),
                        &mut io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..Default::default()
                        },
                    )
                })
                .unwrap();
            assert_eq!(result.status, 0);
            assert_eq!(output, b"42\n");
            resources
        };
        Request::during_disabled_test(profile); // Warm the immutable executable cache.
        let baseline = Request::during_disabled_test(profile);
        let mut observed = None;
        let rows = audited(|| observed = Some(profile()));
        assert_eq!(observed.unwrap(), baseline);
        assert_eq!(rows.len(), 1);
        assert_origin(&rows[0], "prepared_api");
        assert_eq!(rows[0]["paths"]["authority_guard"], 1);
        assert_eq!(rows[0]["paths"]["cancel"], 0);
    }
}
