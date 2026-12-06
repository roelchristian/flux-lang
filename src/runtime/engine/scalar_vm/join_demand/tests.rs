//! Keyed join semantic, custody and resource regressions.
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, ExecutionBackend, FsInput, RuntimeOptions,
};

const VARIANTS: &str = include_str!("../../../../../tests/fixtures/consummatio/join-variants.flx");
const FORMS: &str =
    include_str!("../../../../../tests/fixtures/consummatio/join-callable-forms.flx");
const RECORDS: &str =
    include_str!("../../../../../tests/fixtures/consummatio/join-record-equivalence.flx");
const DECLARED_RECORDS: &str =
    include_str!("../../../../../tests/fixtures/consummatio/join-record-declarations.flx");
const KEY_FAULT: &str =
    include_str!("../../../../../tests/fixtures/consummatio/join-key-failure.flx");
const FACTORY_FAULT: &str =
    include_str!("../../../../../tests/fixtures/consummatio/join-factory-failure.flx");
const LIMIT: &str = include_str!("../../../../../tests/fixtures/consummatio/join-output-limit.flx");
const SHAPE_FAULT: &str =
    include_str!("../../../../../tests/fixtures/consummatio/join-shape-failure.flx");
const ASOF: &str = include_str!("../../../../../tests/fixtures/consummatio/asof-joins.flx");

#[test]
fn keyed_joins_own_all_modes_with_authored_and_native_selectors() {
    for (source, golden, joins) in [
        (
            VARIANTS,
            include_str!("../../../../../tests/fixtures/consummatio/join-variants.stdout"),
            6,
        ),
        (
            FORMS,
            include_str!("../../../../../tests/fixtures/consummatio/join-callable-forms.stdout"),
            2,
        ),
        (
            RECORDS,
            include_str!(
                "../../../../../tests/fixtures/consummatio/join-record-equivalence.stdout"
            ),
            1,
        ),
        (
            DECLARED_RECORDS,
            include_str!(
                "../../../../../tests/fixtures/consummatio/join-record-declarations.stdout"
            ),
            1,
        ),
        (
            ASOF,
            include_str!("../../../../../tests/fixtures/consummatio/asof-joins.stdout"),
            4,
        ),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let run = |backend: ExecutionBackend| {
                let mut output = Vec::new();
                let (result, metrics, logical) = backend
                    .during(|| {
                        prepared.run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            true,
                        )
                    })
                    .unwrap_or_else(|error| panic!("{backend:?}: {error}; {source}"));
                assert_eq!(result.status, 0);
                assert_eq!(output, golden.as_bytes());
                (metrics, logical.unwrap().work_units)
            };
            let (_, work) = run(ExecutionBackend::Hir);
            let (vm, actual) = run(ExecutionBackend::Vm);
            assert_eq!(actual, work);
            assert_eq!(vm.vm_join_owned, joins);
            assert_eq!(vm.vm_join_owned, vm.vm_join_publications);
            assert_eq!(vm.vm_join_callback_entries, vm.vm_join_callback_returns);
            assert!(vm.vm_join_callback_entries > 0);
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);
        }
    }
}

#[test]
fn keyed_joins_preserve_every_work_and_controlled_cancellation_boundary() {
    for source in [
        VARIANTS,
        FORMS,
        RECORDS,
        DECLARED_RECORDS,
        KEY_FAULT,
        FACTORY_FAULT,
        LIMIT,
        SHAPE_FAULT,
        ASOF,
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let work_run = |backend: ExecutionBackend, cutoff| {
                let mut output = Vec::new();
                let mut options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                options.resources.max_work = cutoff;
                let result = backend
                    .during(|| {
                        prepared.run_with_host_options(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            options,
                        )
                    })
                    .map(|result| result.status);
                (result, output)
            };
            let expected = work_run(ExecutionBackend::Hir, 1_000_000);
            assert_eq!(
                work_run(ExecutionBackend::Vm, 1_000_000),
                expected,
                "{source}"
            );
            if [KEY_FAULT, FACTORY_FAULT, LIMIT, SHAPE_FAULT].contains(&source) {
                assert_eq!(expected.1, b"before\n");
                assert!(expected.0.as_ref().unwrap_err().message.contains(
                    if source == SHAPE_FAULT {
                        "array result frame"
                    } else {
                        "division by zero"
                    }
                ));
            }
            let mut reached = false;
            for cutoff in 1..=4096 {
                let reference = work_run(ExecutionBackend::Hir, cutoff);
                assert_eq!(
                    work_run(ExecutionBackend::Vm, cutoff),
                    reference,
                    "optimize={optimize}, work={cutoff}; {source}"
                );
                if reference == expected {
                    reached = true;
                    break;
                }
            }
            assert!(reached);
            let poll_run = |backend: ExecutionBackend, cutoff| {
                let mut output = Vec::new();
                let token = CancellationToken::new();
                let mut run = || {
                    backend.during(|| {
                        prepared
                            .run_with_host_cancellation(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                RuntimeOptions {
                                    optimize,
                                    ..RuntimeOptions::default()
                                },
                                &token,
                            )
                            .map(|result| result.status)
                    })
                };
                let result = match cutoff {
                    Some(n) => during_poll_countdown(n, run),
                    None => run(),
                };
                (result, output)
            };
            let expected = poll_run(ExecutionBackend::Hir, None);
            assert_eq!(poll_run(ExecutionBackend::Vm, None), expected, "{source}");
            let mut reached = false;
            for cutoff in 0..4096 {
                let reference = poll_run(ExecutionBackend::Hir, Some(cutoff));
                assert_eq!(
                    poll_run(ExecutionBackend::Vm, Some(cutoff)),
                    reference,
                    "optimize={optimize}, poll={cutoff}; {source}"
                );
                if reference == expected {
                    reached = true;
                    break;
                }
                assert_eq!(
                    reference.0.as_ref().unwrap_err().message,
                    "R0001: execution cancelled"
                );
            }
            assert!(reached);
        }
    }
}

#[test]
fn general_equijoin_demands_right_keys_first_even_with_an_empty_other_side() {
    for operation in ["*=", "*?", "df.right", "df.full", "df.semi", "df.anti"] {
        for (left, right, expected) in [
            ("#[]", "#[.{key := 2z}]", Some("// 2z 0z")),
            ("#[.{key := 1z}]", "#[]", Some("// 1z 0z")),
            ("#[]", "#[]", None),
        ] {
            let source = format!("<< df\nleftkey(row:.{{key:z}}):z := // 1z 0z\nrightkey(row:.{{key:z}}):z := // 2z 0z\nleft:#.{{key:z}} := {left}\nright:#.{{key:z}} := {right}\n!^ =>\n    ! print ({operation} &leftkey &rightkey left right)\n");
            let syntax = parser::parse(&source).unwrap();
            let prepared = prepare(&syntax, Mode::Script).unwrap();
            for optimize in [false, true] {
                let run = |backend: ExecutionBackend| {
                    let mut output = Vec::new();
                    let result = backend
                        .during(|| {
                            prepared.run_with_host_options(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                RuntimeOptions {
                                    optimize,
                                    ..RuntimeOptions::default()
                                },
                            )
                        })
                        .map(|result| result.status);
                    (result, output)
                };
                let reference = run(ExecutionBackend::Hir);
                assert_eq!(run(ExecutionBackend::Vm), reference, "{source}");
                if let Some(origin) = expected {
                    assert_eq!(reference.0.unwrap_err().start, source.find(origin).unwrap());
                } else {
                    assert_eq!(reference.0, Ok(0));
                }
            }
        }
    }
}

#[test]
fn general_equijoin_output_admission_precedes_later_left_key_failures() {
    for operation in ["*=", "*?", "df.full", "df.right"] {
        let source = format!(
            "<< df\n{}",
            LIMIT.replace("*= &leftkey", &format!("{operation} &leftkey"))
        );
        let syntax = parser::parse(&source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            for max_elements in 3..=6 {
                let run = |backend: ExecutionBackend| {
                    let mut output = Vec::new();
                    let mut options = RuntimeOptions {
                        optimize,
                        ..RuntimeOptions::default()
                    };
                    options.resources.max_elements = max_elements;
                    let error = backend
                        .during(|| {
                            prepared.run_with_host_options(
                                &mut FsInput,
                                &mut std::io::empty(),
                                &[],
                                &mut output,
                                options,
                            )
                        })
                        .unwrap_err();
                    assert_eq!(output, b"before\n");
                    error
                };
                let reference = run(ExecutionBackend::Hir);
                assert_eq!(run(ExecutionBackend::Vm), reference);
                assert!(
                    reference
                        .message
                        .contains(if max_elements == 3 && operation != "df.right" {
                            "join output row limit exceeded"
                        } else {
                            "division by zero"
                        }),
                    "{reference:?}"
                );
            }
        }
    }
}

#[test]
fn general_equijoin_accounts_cursor_storage_and_preserves_key_allowance_failures() {
    // A returned text key retains its payload while canonical key storage is
    // admitted. Tight limits distinguish the pre-callback allowance from an
    // incorrectly recomputed allowance after row/key construction.
    let source = include_str!("../../../../../tests/fixtures/consummatio/join-key-storage.flx");
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |backend: ExecutionBackend, max_memory| {
            let mut output = Vec::new();
            let mut options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            options.resources.max_memory = max_memory;
            let result = backend
                .during(|| {
                    prepared.run_with_host_options(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        options,
                    )
                })
                .map(|result| result.status);
            (result, output)
        };
        let expected = run(ExecutionBackend::Hir, 1_000_000);
        assert_eq!(expected.0, Ok(0));
        assert_eq!(run(ExecutionBackend::Vm, 1_000_000), expected);
        let mut first_hir = None;
        let mut first_vm = None;
        let mut differing_limits = 0;
        let mut key_limit_observed = false;
        for max_memory in (1024..=24_576).step_by(64) {
            let hir = run(ExecutionBackend::Hir, max_memory);
            let vm = run(ExecutionBackend::Vm, max_memory);
            if hir.0.is_ok() {
                first_hir.get_or_insert(max_memory);
                assert_eq!(hir, expected);
            }
            if vm.0.is_ok() {
                first_vm.get_or_insert(max_memory);
                assert_eq!(vm, expected);
            }
            for result in [&hir.0, &vm.0] {
                if let Err(error) = result {
                    key_limit_observed |= error.message.contains("join key exceeds");
                    assert!(
                        error.message.contains("memory limit")
                            || error.message.contains("join key exceeds"),
                        "{error:?}"
                    );
                }
            }
            differing_limits += usize::from(hir != vm);
        }
        assert!(first_hir.is_some() && first_vm.is_some());
        eprintln!("join cursor state={} bytes, optimize={optimize}, first successful HIR limit={first_hir:?}, VM limit={first_vm:?}, differing tight-memory outcomes={differing_limits}; VM additionally tracks cursor/native continuation storage",
            std::mem::size_of::<crate::hir_eval::joins::JoinCursor>());
        assert!(
            key_limit_observed,
            "exercise the canonical per-key allowance boundary"
        );
    }
}
