use super::{constructio::watch, with_registrum};
use crate::{
    hir_eval::cancellation::during_poll_countdown, parser::parse, semantic, FsInput,
    ResourcePolicy, RuntimeOptions,
};

const SCRIPT: &str = include_str!("../../../../benchmarks/qualification/transitus/constructio.flx");

#[test]
fn ordinary_blocks_and_aggregates_execute_strictly_in_vm() {
    let syntax = parse(SCRIPT).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm, resources| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let result = prepared.run_with_host_execution_metrics(
                        &mut FsInput,
                        &mut std::io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            resources,
                        },
                        true,
                    );
                    (result, output)
                })
            })
        };
        let defaults = ResourcePolicy::default();
        let (reference, ref_output) = run(false, defaults);
        let (_, _, expected_resources) = reference.unwrap();
        let (actual, output) = run(true, defaults);
        let (_, counts, actual_resources) = actual.unwrap();
        assert_eq!(
            output,
            b"({parcel := held 10; buckets := #{second : [10 11]; first : [7]}}, 16)\n"
        );
        assert_eq!(output, ref_output);
        assert_eq!(counts.vm_ordinary_blocks, 3);
        assert_eq!(counts.vm_ordinary_bindings, 3);
        assert_eq!(counts.vm_sequence_constructions, 2);
        assert_eq!(counts.vm_record_constructions, 1);
        assert_eq!(counts.vm_dictionary_constructions, 1);
        assert_eq!(counts.vm_variant_constructions, 1);
        let work = expected_resources.unwrap().work_units;
        assert_eq!(actual_resources.unwrap().work_units, work);
        for max_work in 1..work {
            let limit = ResourcePolicy {
                max_work,
                ..defaults
            };
            let (candidate, out) = run(true, limit);
            let (reference, ref_out) = run(false, limit);
            assert_eq!(
                candidate.unwrap_err(),
                reference.unwrap_err(),
                "work {max_work}"
            );
            assert_eq!(out, ref_out);
        }
        for max_depth in 1..8 {
            let limit = ResourcePolicy {
                max_depth,
                ..defaults
            };
            let (candidate, out) = run(true, limit);
            let (reference, ref_out) = run(false, limit);
            assert_eq!(candidate.err(), reference.err(), "depth {max_depth}");
            assert_eq!(out, ref_out);
        }
    }
}

#[test]
fn a_duplicate_vm_key_rejects_before_value_and_preserves_cancellation() {
    let source = SCRIPT
        .replace("\"first\" : [seed]", "\"second\" : [/z 1z 0z]")
        .replace("/z 1z 0z", "% 1z 0z");
    let syntax = parse(&source).unwrap();
    let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
    for optimize in [false, true] {
        let run = |vm, cutoff: Option<usize>| {
            with_registrum(vm, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let mut run = || {
                        prepared.run_with_host_cancellation(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize,
                                resources: ResourcePolicy::default(),
                            },
                            &crate::CancellationToken::new(),
                        )
                    };
                    let failure = match cutoff {
                        Some(polls) => during_poll_countdown(polls, run),
                        None => run(),
                    }
                    .unwrap_err();
                    assert!(output.is_empty());
                    failure
                })
            })
        };
        let reference = run(false, None);
        assert!(
            reference.message.contains("duplicate dictionary key"),
            "{reference}"
        );
        assert_eq!(reference.start, source.rfind("\"second\"").unwrap());
        assert_eq!(run(true, None), reference);
        for cutoff in 0..80 {
            assert_eq!(
                run(true, Some(cutoff)),
                run(false, Some(cutoff)),
                "poll {cutoff}"
            );
        }
    }
}

#[test]
fn ordinary_block_tail_transfers_reclaim_machine_leases() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let source =
                include_str!("../../../../benchmarks/qualification/transitus/constructio-tail.flx");
            let syntax = parse(source).unwrap();
            let prepared = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
            with_registrum(true, || {
                watch::during(|| {
                    let mut output = Vec::new();
                    let (_, counts, _) = prepared
                        .run_with_host_execution_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions::default(),
                            false,
                        )
                        .unwrap();
                    assert_eq!(output, b"(empty_parcel, (), 0)\n");
                    assert_eq!(counts.vm_tail_transfers, 12_000);
                    assert_eq!(counts.vm_ordinary_blocks, 12_003);
                    assert_eq!(counts.vm_variant_constructions, 1);
                    let (_, resource) = prepared
                        .run_with_host_resource_metrics(
                            &mut FsInput,
                            &mut std::io::empty(),
                            &[],
                            &mut Vec::new(),
                            RuntimeOptions::default(),
                        )
                        .unwrap();
                    assert!(resource.peak_frames < 12, "{resource:?}");
                })
            })
        })
        .unwrap()
        .join()
        .unwrap();
}
