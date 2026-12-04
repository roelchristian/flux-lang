use super::{constructio::watch, with_registrum};
use crate::{
    diagnostic::Category,
    hir_eval::cancellation::during_poll_countdown,
    parser::parse,
    semantic::{prepare, Mode},
    CancellationToken, FsInput, RuntimeOptions,
};
use std::io;

const SCRIPT: &str =
    include_str!("../../../../tests/fixtures/effects/exceptions/verified_control.flx");

#[test]
fn exact_control_edges_execute_with_no_reference_reentry() {
    let parsed = parse(SCRIPT).unwrap();
    let ready = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm, work| {
            let mut output = Vec::new();
            let options = RuntimeOptions {
                optimize,
                resources: crate::ResourcePolicy {
                    max_work: work,
                    ..Default::default()
                },
            };
            let result = with_registrum(vm, || {
                watch::during(|| {
                    ready.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut io::empty(),
                        &[],
                        &mut output,
                        options,
                        true,
                    )
                })
            });
            (result, output)
        };
        let cap = RuntimeOptions::default().resources.max_work;
        let (reference, output) = run(false, cap);
        let (candidate, observed) = run(true, cap);
        let (_, _, metrics) = reference.unwrap();
        let (_, vm, candidate_metrics) = candidate.unwrap();
        assert_eq!(output, b"(10, 42)\n");
        assert_eq!(observed, output);
        let work = metrics.unwrap().work_units;
        assert_eq!(candidate_metrics.unwrap().work_units, work);
        assert_eq!(vm.vm_match_dispatched, 1);
        assert_eq!(vm.vm_recover_dispatched, 1);
        assert_eq!(vm.vm_recover_success, 1);
        assert_eq!(vm.vm_boundary_caught, 2);
        assert_eq!(vm.vm_boundary_success, 2);
        assert_eq!(vm.vm_raise, 1);
        assert_eq!(vm.vm_propagate, 1);

        for cap in 1..work {
            let (reference, output) = run(false, cap);
            let (candidate, observed) = run(true, cap);
            assert_eq!(
                reference.unwrap_err(),
                candidate.unwrap_err(),
                "work cap {cap}"
            );
            assert_eq!(observed, output);
        }
    }
}

#[test]
fn verified_boundaries_preserve_fatal_operand_and_cancellation() {
    let formatted = SCRIPT.replace(
        "    ! print (calculate 0z, calculate 40z)",
        "    ! print \"before\"\n    ! print calculate -1z",
    );
    let parsed = parse(&formatted).unwrap();
    let ready = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm, cutoff| {
            let mut output = Vec::new();
            let token = CancellationToken::new();
            let result = with_registrum(vm, || {
                watch::during(|| {
                    let mut invoke = || {
                        ready.run_with_host_cancellation(
                            &mut FsInput,
                            &mut io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                ..Default::default()
                            },
                            &token,
                        )
                    };
                    match cutoff {
                        Some(cutoff) => during_poll_countdown(cutoff, invoke),
                        None => invoke(),
                    }
                })
            });
            (result.unwrap_err(), output)
        };
        let (reference, output) = run(false, None);
        assert_eq!(
            reference.structured().unwrap().category,
            Category::RuntimeDomain
        );
        assert_eq!(reference.start, formatted.find("(// 2z").unwrap());
        assert_eq!(output, b"before\n");
        assert_eq!(run(true, None), (reference.clone(), output));
        let mut reached = false;
        for cutoff in 0..256 {
            let old = run(false, Some(cutoff));
            assert_eq!(run(true, Some(cutoff)), old, "controlled poll {cutoff}");
            if old.0 == reference {
                reached = true;
                break;
            }
            assert_eq!(old.0.message, "R0001: execution cancelled");
        }
        assert!(reached);
    }
}

#[test]
fn caught_escape_abandons_partial_builders_and_keeps_the_original_provenance() {
    use crate::{diagnostic::Related, hir::Span};

    let source = include_str!("../../../../tests/fixtures/effects/exceptions/escaped_control.flx");
    let parsed = parse(source).unwrap();
    let ready = prepare(&parsed, Mode::Script).unwrap();
    let location = |fragment: &str| {
        let start = source.find(fragment).unwrap();
        Span::new(start, start + fragment.len())
    };
    for optimize in [false, true] {
        let run = |vm| {
            let mut output = Vec::new();
            let error = with_registrum(vm, || {
                watch::during(|| {
                    ready.run_with_host_options(
                        &mut FsInput,
                        &mut io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..Default::default()
                        },
                    )
                })
            })
            .unwrap_err();
            (error, output)
        };
        let (reference, output) = run(false);
        assert_eq!(output, b"ok 1\n");
        let diagnostic = reference.structured().unwrap();
        assert_eq!(diagnostic.category, Category::RuntimeOperational);
        assert_eq!(diagnostic.primary, location("(^: stopped 7z)"));
        assert!(diagnostic.message.ends_with("issue: stopped 7"));
        assert_eq!(
            diagnostic.related,
            [location("^? nested"), location("^? exposed 0z")].map(|span| Related {
                span,
                label: "propagated here".into(),
            })
        );
        assert_eq!(run(true), (reference, output));
    }
}
