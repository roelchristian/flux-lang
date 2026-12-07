use super::scalar_vm::with_registrum;
use crate::{
    eval::Output,
    hir::{executable::FunctionId, ExprId},
    hir_eval::{cancellation::during_poll_countdown, ExecutionMetrics},
    semantic::{prepare, Mode, Prepared},
    CancellationToken, Error, ExecutionBackend, HostCapabilities, HostEnvironment, RuntimeOptions,
};
use std::cell::{Cell, RefCell};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Transition {
    Callable(usize),
    Enter(usize, ExprId, FunctionId),
    Return(usize, ExprId, FunctionId),
    Publish(usize, ExprId, FunctionId),
}

thread_local! {
    static TRANSITIONS: RefCell<Option<Vec<Transition>>> = const { RefCell::new(None) };
}

pub(super) fn record(transition: Transition) {
    TRANSITIONS.with_borrow_mut(|trace| {
        if let Some(trace) = trace {
            trace.push(transition);
        }
    });
}

thread_local! {
    // Observe only the test-selected slot. The test retains neither runtime
    // array storage nor a reservation, and does no formatting in the driver.
    static DENSE_PUBLICATION_SLOT: Cell<Option<usize>> = const { Cell::new(None) };
    static DENSE_PUBLICATION: Cell<Option<[i128; 4]>> = const { Cell::new(None) };
}

pub(super) fn capture_dense_publication(
    slot: usize,
    value: &crate::hir_eval::V,
) -> Option<[i128; 4]> {
    use crate::hir_eval::{Domain, V};

    if DENSE_PUBLICATION_SLOT.get() != Some(slot) {
        return None;
    }
    let V::Dense(array) = value else {
        return None;
    };
    if array.shape() != [2, 2] {
        return None;
    }
    let mut cells = [0; 4];
    for (dest, cell) in cells.iter_mut().zip(array.iter()) {
        let V::Exact(value) = cell else {
            return None;
        };
        if value.domain != Domain::Integer || value.denominator() != 1 {
            return None;
        }
        *dest = value.numerator();
    }
    Some(cells)
}

pub(super) fn record_dense_publication(cells: Option<[i128; 4]>) {
    if cells.is_some() {
        DENSE_PUBLICATION.set(cells);
    }
}

fn watch_dense_publication<T>(slot: usize, run: impl FnOnce() -> T) -> (T, Option<[i128; 4]>) {
    struct Restore(Option<usize>, Option<[i128; 4]>);
    impl Drop for Restore {
        fn drop(&mut self) {
            DENSE_PUBLICATION_SLOT.set(self.0);
            DENSE_PUBLICATION.set(self.1);
        }
    }
    let _restore = Restore(
        DENSE_PUBLICATION_SLOT.replace(Some(slot)),
        DENSE_PUBLICATION.take(),
    );
    let result = run();
    (result, DENSE_PUBLICATION.take())
}

fn trace<T>(run: impl FnOnce() -> T) -> (T, Vec<Transition>) {
    struct Restore(Option<Vec<Transition>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TRANSITIONS.replace(self.0.take());
        }
    }
    let _restore = Restore(TRANSITIONS.replace(Some(Vec::new())));
    (run(), TRANSITIONS.take().unwrap())
}

fn program<T>(source: &str, run: impl FnOnce(Prepared<'_>) -> T) -> T {
    let parsed = crate::parser::parse(source).unwrap();
    run(prepare(&parsed, Mode::Script).unwrap())
}

type RunMeasurement = (Vec<u8>, Result<(u8, ExecutionMetrics, usize), Error>);

fn measured(checked: &Prepared<'_>, vm: bool, options: RuntimeOptions) -> RunMeasurement {
    with_registrum(vm, || {
        let mut output = Vec::new();
        let result = checked
            .run_with_host_execution_metrics(
                &mut crate::FsInput,
                &mut std::io::empty(),
                &[],
                &mut output,
                options,
                true,
            )
            .map(|(exit, metrics, numerical)| {
                (exit.status, metrics, numerical.unwrap().work_units)
            });
        (output, result)
    })
}

fn embedded(
    checked: &Prepared<'_>,
    vm: bool,
    options: RuntimeOptions,
    token: Option<&CancellationToken>,
) -> (Vec<u8>, Result<Output, Error>) {
    with_registrum(vm, || {
        let mut stdout = Vec::new();
        let result = crate::hir_eval::run_admitted_in_host(
            checked.execution_ir(),
            HostEnvironment {
                files: &mut crate::FsInput,
                stdin: &mut std::io::empty(),
                arguments: &[],
                stdout: &mut stdout,
                capabilities: HostCapabilities::ALL,
            },
            options,
            token,
        );
        (stdout, result)
    })
}

fn initializer(slot: usize, body: ExprId, function: FunctionId) -> [Transition; 3] {
    [
        Transition::Enter(slot, body, function),
        Transition::Return(slot, body, function),
        Transition::Publish(slot, body, function),
    ]
}

const SCC: &str = "result := even base
base := 4n
even(x:n):b := ? (= x 0) 1b (odd (- x 1))
odd(x:n):b := ? (= x 0) 0b (even (- x 1))
";

#[test]
fn forward_scc_uses_verified_schedule_without_reference_entry() {
    program(SCC, |ready| {
        let check = ready.execution_ir();
        let locate = |text| {
            let span = SCC.find(text).unwrap();
            let node = check
                .program()
                .groups
                .iter()
                .flatten()
                .find(|def| check.program().node(def.body).span.start == span)
                .unwrap();
            let function = check
                .program()
                .groups
                .iter()
                .flatten()
                .position(|def| def.body == node.body)
                .unwrap();
            (node.body, FunctionId(function as u32))
        };
        let (base_body, base_fn) = locate("4n");
        let (result_body, result_fn) = locate("even base");
        // The authored order puts result first; the installed SCC is between
        // its dependency and the dependent value in the root lexical plan.
        let base = initializer(0, base_body, base_fn);
        let result = initializer(3, result_body, result_fn);
        let expected = [
            &base[..],
            &[Transition::Callable(1), Transition::Callable(2)],
            &result[..],
        ]
        .concat();
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let ((vm_out, vm), transitions) = trace(|| measured(&ready, true, options));
            let ((hir_out, hir), reference) = trace(|| measured(&ready, false, options));
            let (status, metrics, work) = vm.unwrap();
            let (hir_status, _, hir_work) = hir.unwrap();
            assert_eq!((status, work, vm_out), (hir_status, hir_work, hir_out));
            assert_eq!(status, 0);
            assert_eq!(transitions, expected);
            assert!(reference.is_empty());
            assert_eq!(metrics.vm_startup_callable_installs, 2);
            assert_eq!(metrics.vm_startup_initializer_entries, 2);
            assert_eq!(metrics.vm_startup_initializer_returns, 2);
            assert_eq!(metrics.vm_startup_initializer_publications, 2);
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_fallback_dispatches, 0);
            assert_eq!(metrics.hir_root_action_entries, 0);
            let ((_, exit), trace) = trace(|| embedded(&ready, true, options, None));
            assert_eq!(exit.unwrap().status, 0);
            assert_eq!(trace, expected);
        }
    });
}

#[test]
fn imported_initializers_publish_to_linked_lexical_slots() {
    let loaded = crate::modules::load(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/startup/main.flx"
    ))
    .unwrap();
    let ready = loaded.prepare(Mode::Script).unwrap();
    let options = RuntimeOptions::default();
    let ((out, vm), transitions) = trace(|| measured(&ready, true, options));
    let (reference_out, reference) = measured(&ready, false, options);
    let (status, metrics, work) = vm.unwrap();
    assert_eq!((status, out.as_slice()), (0, b"42\n".as_slice()));
    assert_eq!(out, reference_out);
    assert_eq!(work, reference.unwrap().2);
    assert_eq!(metrics.vm_startup_initializer_publications, 2);
    assert_eq!(metrics.vm_startup_callable_installs, 1);
    // The entry's print action is still reference-owned.
    assert_eq!(metrics.hir_root_action_entries, 1);
    let [Transition::Enter(initial_slot, first, first_fn), ..] = transitions.as_slice() else {
        panic!("missing initial lexical publication: {transitions:?}");
    };
    let [check, Transition::Publish(last_slot, second, second_fn)] = &transitions[5..] else {
        panic!("missing dependent lexical publication: {transitions:?}");
    };
    assert_eq!((*initial_slot, *last_slot), (0, 2));
    assert_ne!(first, second);
    assert_ne!(first_fn, second_fn);
    assert_eq!(*check, Transition::Return(*last_slot, *second, *second_fn));
    assert_eq!(
        transitions,
        [
            &initializer(0, *first, *first_fn)[..],
            &[Transition::Callable(1)],
            &initializer(2, *second, *second_fn)[..]
        ]
        .concat()
    );
}

#[test]
fn ordered_faults_do_not_publish_or_replay_failed_initializers() {
    let source = "ready := 3q
first := / ready 0q
second := / 2q 0q
!^ =>
    ! print 5z
";
    program(source, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let ((out, vm), transitions) = trace(|| measured(&ready, true, options));
            let (hir_out, hir) = measured(&ready, false, options);
            assert_eq!(vm, hir);
            assert_eq!(out, hir_out);
            assert!(out.is_empty());
            let fault = vm.unwrap_err();
            assert_eq!(fault.start, source.find('/').unwrap());
            assert!(fault.message.contains("zero"), "{fault:?}");
            assert!(
                matches!(
                    transitions.as_slice(),
                    [
                        Transition::Enter(0, ..),
                        Transition::Return(0, ..),
                        Transition::Publish(0, ..),
                        Transition::Enter(1, ..)
                    ]
                ),
                "{transitions:?}"
            );
        }
    });
}

#[test]
fn precise_work_exact_failure_and_cancellation_stay_in_authored_order() {
    let source = "baseline := 3z\nfinal_value := * (* 8z 8z) baseline\n";
    program(source, |ready| {
        let base = RuntimeOptions {
            optimize: false,
            ..RuntimeOptions::default()
        };
        let (_, expected) = measured(&ready, false, base);
        let work = expected.unwrap().2;
        for cap in 1..=work {
            let mut options = base;
            options.resources.max_work = cap;
            let normalize = |vm| {
                let (out, result) = measured(&ready, vm, options);
                (out, result.map(|(status, _, work)| (status, work)))
            };
            assert_eq!(normalize(true), normalize(false), "work cap {cap}");
        }
        let mut bits = base;
        bits.resources.max_exact_bits = 6;
        assert_eq!(
            measured(&ready, true, bits).1.unwrap_err(),
            measured(&ready, false, bits).1.unwrap_err()
        );
        let mut cancelled_inside = false;
        let mut cancelled_after = false;
        for cutoff in 0..=work + 4 {
            let run = |vm| {
                let token = CancellationToken::new();
                during_poll_countdown(cutoff, || embedded(&ready, vm, base, Some(&token)))
            };
            let ((vm_out, vm), observed) = trace(|| run(true));
            let (hir_out, hir) = run(false);
            assert_eq!(vm_out, hir_out);
            assert!(vm_out.is_empty());
            assert_eq!(
                vm.as_ref().map(|out| out.status),
                hir.as_ref().map(|out| out.status),
                "cancel cutoff {cutoff}"
            );
            if vm.is_err() {
                cancelled_inside |= matches!(observed.last(), Some(Transition::Enter(..)));
                cancelled_after |= matches!(observed.last(), Some(Transition::Publish(1, ..)));
            }
        }
        assert!(cancelled_inside);
        assert!(cancelled_after);
    });
}

#[test]
fn unsupported_program_declines_entire_startup() {
    for (source, has_full_image) in [
        // Early type-directed callable installation is outside the full
        // scalar image. Preserve reference startup for the entire program.
        (
            r#"box[~a] ::
    | boxed ~a
inc(x:z):z := + x 1z
sample : box[z] := @: &inc (boxed 6z)
functor box ::
    map := &mapper
mapper(f: ~a -> ~b, item: box[~a]): box[~b] := ?= item =>
    boxed x : boxed (@ f x)
!^ =>
    ! print sample
"#,
            false,
        ),
        // An unowned native callback kernel must decline the complete
        // startup schedule, including its independently lowerable prefix.
        (
            "early := 7z\nlater := =: &| [1z -2z]\n!^ =>\n    ! print (# later)\n",
            false,
        ),
    ] {
        program(source, |ready| {
            assert_eq!(
                crate::hir::executable::ExecutableModule::admit(ready.execution_ir())
                    .unwrap()
                    .is_some(),
                has_full_image,
            );
            let options = RuntimeOptions::default();
            let ((out, vm), transitions) = trace(|| measured(&ready, true, options));
            let (reference_out, reference) = measured(&ready, false, options);
            assert_eq!(out, reference_out);
            assert_eq!(vm.unwrap().0, reference.unwrap().0);
            assert!(
                transitions.is_empty(),
                "unexpected partial claim: {transitions:?}"
            );
        });
    }
}

#[test]
fn verified_function_valued_initializers_publish_the_complete_startup_schedule() {
    let source = "early := 7z\nplus(a,b:z):z := + a b\nspecialized := @ &plus early\n!^ =>\n    ! print @ specialized 5z\n";
    program(source, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let ((out, vm), transitions) = trace(|| measured(&ready, true, options));
            let (reference_out, reference) = measured(&ready, false, options);
            assert_eq!(out, reference_out);
            assert_eq!(vm.unwrap().0, reference.unwrap().0);
            let published: Vec<_> = transitions
                .iter()
                .filter_map(|event| match event {
                    Transition::Publish(slot, ..) => Some(*slot),
                    _ => None,
                })
                .collect();
            assert_eq!(published, [0, 2]);
            assert!(transitions
                .iter()
                .any(|event| matches!(event, Transition::Callable(1))));
        }
    });
}

const DATA: &str = r#"
cells := [1z 2z]
matrix := form [1n 2n] cells
table := #: .{id := cells}
base := 4n
increment: n -> n := (\x -> + x base)
delayed := !^ =>
    ! print "only when forced"
"#;

#[test]
fn initium_ii_publishes_closed_aggregates_and_inert_environments() {
    program(DATA, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let ((out, strict), transitions) =
                trace(|| crate::ExecutionBackend::Vm.during(|| measured(&ready, true, options)));
            let (hir_out, hir) = measured(&ready, false, options);
            let (_, metrics, work) = strict.unwrap();
            assert_eq!((out, work), (hir_out, hir.unwrap().2));
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_root_action_entries, 0);
            assert_eq!(metrics.vm_startup_initializer_publications, 6);
            assert_eq!(metrics.vm_startup_initializer_entries, 6);
            assert_eq!(metrics.vm_startup_initializer_returns, 6);
            assert_eq!(transitions.len(), 18);
            for (slot, steps) in transitions.chunks_exact(3).enumerate() {
                let Transition::Enter(owned_slot, body, function) = steps[0] else {
                    panic!("missing startup entry: {steps:?}");
                };
                assert_eq!(slot, owned_slot);
                assert_eq!(steps, initializer(slot, body, function));
            }
        }
    });
    let consumed = format!(
        r#"{DATA}
!^ =>
    ! print (@ increment 2n)
    ! print (dim matrix)
    ! print (:# table)
    ! delayed
"#
    );
    program(&consumed, |ready| {
        let options = RuntimeOptions::default();
        let (vm_out, vm) = measured(&ready, true, options);
        let (hir_out, hir) = measured(&ready, false, options);
        assert_eq!(
            vm_out,
            b"6\n[1 2]\n[{id := 1} {id := 2}]\nonly when forced\n"
        );
        assert_eq!(vm_out, hir_out);
        assert_eq!(vm.unwrap().2, hir.unwrap().2);
    });
}

#[test]
fn initium_ii_owns_three_query_bindings_without_changing_the_preview_root() {
    let loaded = crate::modules::load(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/benchmarks/nucleus_ii/ready-in-query.flx"
    ))
    .unwrap();
    let ready = loaded.prepare(Mode::Script).unwrap();
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        let ((output, vm), events) = trace(|| measured(&ready, true, options));
        let (hir_output, hir) = measured(&ready, false, options);
        let (_, report, work) = vm.unwrap();
        eprintln!(
            "query: optimized={optimize}, startup_entries={}, HIR_dispatches={}, work={work}",
            report.vm_startup_initializer_entries, report.hir_dispatches
        );
        assert_eq!(output, b"before\n[{id := 1}]\nafter\n");
        assert_eq!(output, hir_output);
        assert_eq!(hir.unwrap().0, 0);
        assert_eq!(report.vm_startup_initializer_entries, 3);
        assert_eq!(report.vm_startup_initializer_returns, 3);
        assert_eq!(report.vm_startup_initializer_publications, 3);
        assert_eq!(report.hir_root_action_entries, 1);
        let expected = ready
            .hir()
            .groups
            .iter()
            .flatten()
            .filter(|def| def.formals.is_empty())
            .map(|def| def.body)
            .collect::<Vec<_>>();
        let published = events
            .iter()
            .filter_map(|event| match event {
                Transition::Publish(_, body, _) => Some(*body),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(published, expected);
        let (strict_output, strict) =
            crate::ExecutionBackend::Vm.during(|| measured(&ready, true, options));
        let (status, strict, strict_work) = strict.unwrap();
        assert_eq!((status, strict_output, strict_work), (0, output, work));
        assert_eq!(strict.vm_startup_initializer_publications, 3);
        assert_eq!(strict.hir_dispatches, 0);
        assert_eq!(strict.hir_fallback_dispatches, 0);
        assert_eq!(strict.hir_root_action_entries, 0);
    }
}

#[test]
fn initium_ii_preserves_work_polling_and_first_failure_before_publication() {
    let source = "first := [1z 2z]\nnext := form [1n 2n] first\nthird := #: .{id := first}\n";
    program(source, |ready| {
        let base = RuntimeOptions {
            optimize: false,
            ..RuntimeOptions::default()
        };
        let units = measured(&ready, false, base).1.unwrap().2;
        assert_eq!(measured(&ready, true, base).1.unwrap().2, units);
        for work in 1..=units {
            let mut options = base;
            options.resources.max_work = work;
            let normalize = |vm| {
                measured(&ready, vm, options)
                    .1
                    .map(|(status, _, consumed)| (status, consumed))
            };
            assert_eq!(normalize(true), normalize(false), "work {work}");
        }
        let mut limits = base;
        limits.resources.max_elements = 1;
        assert_eq!(
            measured(&ready, true, limits)
                .1
                .map(|(status, _, work)| (status, work)),
            measured(&ready, false, limits)
                .1
                .map(|(status, _, work)| (status, work)),
        );
        let mut limits = base;
        limits.resources.max_rank = 1;
        assert_eq!(
            measured(&ready, true, limits)
                .1
                .map(|(status, _, work)| (status, work)),
            measured(&ready, false, limits)
                .1
                .map(|(status, _, work)| (status, work)),
        );
        for cutoff in 0..=units + 2 {
            let run = |vm| {
                let token = CancellationToken::new();
                during_poll_countdown(cutoff, || embedded(&ready, vm, base, Some(&token)))
            };
            let (vm_out, vm) = run(true);
            let (hir_out, hir) = run(false);
            assert_eq!(vm_out, hir_out);
            assert_eq!(
                vm.map(|out| out.status),
                hir.map(|out| out.status),
                "poll {cutoff}"
            );
        }
    });
    let fault = "first := [1z 2z]\nnext := form [4n 4n] [(// 1z 0z)]\nthird := [9z]\n";
    program(fault, |ready| {
        let options = RuntimeOptions::default();
        let ((out, vm), events) = trace(|| measured(&ready, true, options));
        let (hir_out, hir) = measured(&ready, false, options);
        assert_eq!(out, hir_out);
        assert_eq!(vm, hir);
        let err = vm.unwrap_err();
        assert!(err.message.contains("division by zero"), "{err:?}");
        assert!(matches!(
            events.as_slice(),
            [
                Transition::Enter(0, ..),
                Transition::Return(0, ..),
                Transition::Publish(0, ..),
                Transition::Enter(1, ..)
            ]
        ));
    });
}

const EAGER_MATMUL: &str = include_str!("../../../../benchmarks/initium_ii/eager-matmul.flx");

#[test]
fn initium_eager_matmul_strict_publishes_exact_cells_and_does_not_change_preview() {
    program(EAGER_MATMUL, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run =
                |backend: ExecutionBackend| backend.during(|| measured(&ready, false, options));
            let ((output, report), cells) =
                watch_dense_publication(2, || run(ExecutionBackend::Vm));
            let (status, vm, work) = report.unwrap();
            let (hir_out, hir) = run(ExecutionBackend::Hir);
            assert!(output.is_empty());
            assert_eq!(output, hir_out);
            assert_eq!((status, work), (0, hir.unwrap().2));
            assert_eq!(cells, Some([19, 22, 43, 50]));
            assert_eq!(vm.vm_startup_initializer_entries, 3);
            assert_eq!(vm.vm_startup_initializer_returns, 3);
            assert_eq!(vm.vm_startup_initializer_publications, 3);
            assert_eq!(vm.nucleus_array_calls, 3);
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);

            let ((preview_out, preview), cells) =
                watch_dense_publication(2, || run(ExecutionBackend::Preview));
            assert!(preview_out.is_empty());
            let (status, metrics, preview_work) = preview.unwrap();
            assert_eq!((status, preview_work), (0, work));
            assert_eq!(cells, None);
            assert_eq!(metrics.vm_startup_initializer_publications, 0);
        }
    });
}

#[test]
fn initium_eager_matmul_preserves_authored_failures_work_caps_and_cancellation() {
    let bad_inner = EAGER_MATMUL.replace("[2n 2n] [5z 6z 7z 8z]", "[3n 1n] [5z 6z 7z]");
    let bad_form = EAGER_MATMUL.replace("[1z 2z 3z 4z]", "[1z 2z]");
    for (source, entered, failing) in [
        (&bad_inner, 3, "*/: a b"),
        (&bad_form, 1, "#* [2n 2n] [1z 2z]"),
    ] {
        program(source, |ready| {
            for optimize in [false, true] {
                let options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                let run =
                    |backend: ExecutionBackend| backend.during(|| measured(&ready, false, options));
                let reference = run(ExecutionBackend::Hir);
                let ((output, result), transitions) = trace(|| run(ExecutionBackend::Vm));
                assert_eq!((&output, &result), (&reference.0, &reference.1));
                let failure = result.unwrap_err();
                assert_eq!(failure.start, source.find(failing).unwrap());
                if entered == 3 {
                    assert!(failure.message.contains("arr.mul inner dimensions differ"));
                }
                assert_eq!(transitions.len(), 3 * (entered - 1) + 1);
                assert!(matches!(transitions.last(), Some(Transition::Enter(..))));
            }
        });
    }

    program(EAGER_MATMUL, |ready| {
        for optimize in [false, true] {
            let base = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run = |backend: ExecutionBackend, options| {
                backend.during(|| {
                    let (output, run) = measured(&ready, false, options);
                    (output, run.map(|(status, _, work)| (status, work)))
                })
            };
            let expected = run(ExecutionBackend::Hir, base).1.unwrap();
            for cap in 1..=expected.1 {
                let mut options = base;
                options.resources.max_work = cap;
                assert_eq!(
                    run(ExecutionBackend::Vm, options),
                    run(ExecutionBackend::Hir, options),
                    "work {cap}"
                );
            }
            let mut options = base;
            options.resources.max_elements = 3;
            let hir = run(ExecutionBackend::Hir, options);
            assert!(hir.1.is_err());
            assert_eq!(run(ExecutionBackend::Vm, options), hir);
        }

        let options = RuntimeOptions {
            optimize: false,
            ..RuntimeOptions::default()
        };
        let run = |backend: ExecutionBackend, cutoff| {
            backend.during(|| {
                let token = CancellationToken::new();
                during_poll_countdown(cutoff, || {
                    let (output, value) = embedded(&ready, false, options, Some(&token));
                    (output, value.map(|out| out.status))
                })
            })
        };
        let mut cancelled_product = false;
        let mut completed = false;
        for cutoff in 0..256 {
            let ((output, result), transitions) = trace(|| run(ExecutionBackend::Vm, cutoff));
            assert_eq!(
                (output, result.clone()),
                run(ExecutionBackend::Hir, cutoff),
                "poll {cutoff}"
            );
            cancelled_product |=
                result.is_err() && matches!(transitions.last(), Some(Transition::Enter(2, ..)));
            if result == Ok(0) {
                completed = true;
                break;
            }
        }
        assert!(cancelled_product && completed);
    });
}

#[test]
fn initium_eager_matmul_composes_with_existing_ravel_and_late_structure_reads() {
    const STRUCTURE: &str =
        include_str!("../../../../benchmarks/qualification/transitus/structure.flx");
    let ravel = format!("<< arr\n{EAGER_MATMUL}!^ =>\n    ! print (arr.ravel product)\n");
    for (source, expected_stdout, shaped) in [
        (ravel.as_str(), b"[19 22 43 50]\n".as_slice(), false),
        (STRUCTURE, b"[2 2]\n[19 22 43 50]\n".as_slice(), true),
    ] {
        program(source, |ready| {
            if shaped {
                use crate::core::shape::{Dimension::Exact, Refinement};

                let hir = ready.hir();
                let callable = hir
                    .groups
                    .iter()
                    .flatten()
                    .find(|d| !d.formals.is_empty())
                    .unwrap();
                let contract = hir.shape_contracts(callable.symbol).unwrap();
                assert!(matches!(contract.inputs.as_slice(),
                    [Some(Refinement::Array(dims))] if dims.as_ref() == [Exact(2), Exact(2)]));
                // The checker proves the fixed result from the formal's
                // admitted shape. No dynamic output obligation is emitted.
                assert!(contract.output.is_none());
            }
            for optimize in [false, true] {
                let options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                let (reference, expected) =
                    ExecutionBackend::Hir.during(|| measured(&ready, false, options));
                assert_eq!(reference, expected_stdout);
                let (status, _, work) = expected.unwrap();
                let ((output, vm), transitions) =
                    trace(|| ExecutionBackend::Vm.during(|| measured(&ready, false, options)));
                assert_eq!(output, reference);
                let (actual_status, metrics, actual_work) = vm.unwrap();
                assert_eq!((actual_status, actual_work), (status, work));
                assert_eq!(metrics.vm_startup_initializer_entries, 3);
                assert_eq!(metrics.vm_startup_initializer_returns, 3);
                assert_eq!(metrics.vm_startup_initializer_publications, 3);
                let published: Vec<_> = transitions
                    .iter()
                    .filter_map(|transition| match transition {
                        Transition::Publish(slot, ..) => Some(*slot),
                        _ => None,
                    })
                    .collect();
                assert_eq!(published, [0, 1, 2]);
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_fallback_dispatches, 0);
                assert_eq!(metrics.hir_root_action_entries, 0);
                if shaped {
                    assert_eq!(status, 0);
                    assert_eq!(work, 61);
                    assert_eq!(metrics.vm_shape_calls, 1);
                    assert_eq!(metrics.vm_shape_returns, 0);
                    assert_eq!(metrics.vm_root_action_forced, 1);
                    assert_eq!(metrics.vm_ready_packed_commits, 0);
                    assert_eq!(metrics.vm_ready_packed_replays, 0);
                    assert_eq!(metrics.vm_staged_packed_commits, 0);
                } else {
                    // Preserve the independently enrolled qualified ravel cohort.
                    assert_eq!(metrics.nucleus_array_calls, 4);
                }
            }
        });
    }
}

const RANGE_CAST: &str = include_str!("../../../../benchmarks/initium_ii/eager-range-cast.flx");
const RANGE_SLOTS: &str = include_str!("../../../../benchmarks/initium_ii/eager-range-slots.flx");

#[test]
fn initium_closed_data_publishes_inline_and_split_recipes_without_reference() {
    let scalar = RANGE_CAST.replace("[2n 2n] (.. 1z 4z)", "[] (.. 2z 2z)");
    let empty = RANGE_CAST.replace("[2n 2n] (.. 1z 4z)", "[0n] (.. 2z 1z)");
    for (source, count, expected, inline) in [
        (RANGE_CAST, 1, b"[1 2 3 4]\n".as_slice(), true),
        (RANGE_SLOTS, 7, b"[1 2 3 4]\n".as_slice(), false),
        (scalar.as_str(), 1, b"[2]\n".as_slice(), true),
        (empty.as_str(), 1, b"[]\n".as_slice(), false),
    ] {
        program(source, |ready| {
            for optimize in [false, true] {
                let options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                let run =
                    |backend: ExecutionBackend| backend.during(|| measured(&ready, false, options));
                let (reference, hir) = run(ExecutionBackend::Hir);
                assert_eq!(reference, expected);
                let ((output, vm), transitions) = trace(|| run(ExecutionBackend::Vm));
                assert_eq!(output, reference);
                let (status, vm, work) = vm.unwrap();
                let (hir_status, _, hir_work) = hir.unwrap();
                assert_eq!((status, work), (hir_status, hir_work));
                let published: Vec<_> = transitions
                    .iter()
                    .filter_map(|transition| match transition {
                        Transition::Publish(slot, ..) => Some(*slot),
                        _ => None,
                    })
                    .collect();
                assert_eq!(published, (0..count).collect::<Vec<_>>());
                assert_eq!(vm.vm_startup_initializer_entries, count);
                assert_eq!(vm.vm_startup_initializer_returns, count);
                assert_eq!(vm.vm_startup_initializer_publications, count);
                assert_eq!(vm.vm_startup_numeric_calls, 3);
                assert_eq!(
                    vm.vm_startup_packed_range_forms,
                    usize::from(optimize && inline)
                );
                assert_eq!(vm.hir_dispatches, 0);
                assert_eq!(vm.hir_fallback_dispatches, 0);
                assert_eq!(vm.hir_root_action_entries, 0);
                let (preview_out, preview) = run(ExecutionBackend::Preview);
                assert_eq!(preview_out, output);
                let (_, preview, preview_work) = preview.unwrap();
                assert_eq!(preview_work, work);
                assert_eq!(preview.vm_startup_numeric_calls, 0);
                assert_eq!(preview.vm_startup_packed_range_forms, 0);
                assert_eq!(preview.vm_startup_initializer_publications, 0);
            }
        });
    }
}

#[test]
fn dense_callable_composition_preserves_each_work_cutoff() {
    let source =
        include_str!("../../../../tests/fixtures/consummatio/dense-callable-composition.flx");
    program(source, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..Default::default()
            };
            let run = |backend: ExecutionBackend, options| {
                backend.during(|| {
                    let (out, result) = measured(&ready, false, options);
                    (out, result.map(|(status, _, work)| (status, work)))
                })
            };
            let full = run(ExecutionBackend::Hir, options);
            assert_eq!(
                full.0,
                b"([3 2], [-1 -4 -2 -5 -3 -6], [-1 -4 -2 -5 -3 -6], ?1 -2)\n"
            );
            assert_eq!(run(ExecutionBackend::Vm, options), full);
            for work in 1..=full.1.unwrap().1 {
                let mut limited = options;
                limited.resources.max_work = work;
                assert_eq!(
                    run(ExecutionBackend::Vm, limited),
                    run(ExecutionBackend::Hir, limited),
                    "work={work} optimize={optimize}"
                );
            }
        }
    });
}

#[test]
fn ordinary_range_form_keeps_the_packed_reservation_for_computed_endpoints() {
    let source = "build(size:n):array[n] := form [size] (.. 1n (+ 0n size))\ndata := build 4096n\n!^ =>\n    ! print (# data)\n";
    program(source, |ready| {
        for optimize in [false, true] {
            let mut options = RuntimeOptions {
                optimize,
                ..Default::default()
            };
            options.resources.max_memory = 64 * 1024;
            let run = |backend: ExecutionBackend| {
                backend.during(|| {
                    let (out, result) = measured(&ready, false, options);
                    (out, result.map(|(status, _, work)| (status, work)))
                })
            };
            let expected = run(ExecutionBackend::Hir);
            assert_eq!(run(ExecutionBackend::Vm), expected);
            if optimize {
                assert_eq!(expected.0, b"4096\n");
                assert_eq!(expected.1.unwrap().0, 0);
            } else {
                assert!(expected.0.is_empty());
                assert!(expected.1.unwrap_err().message.contains("memory"));
            }
        }
    });
}

#[test]
fn initium_packed_startup_elides_the_boxed_range_not_its_work_or_lease() {
    let large = RANGE_CAST
        .replace("[2n 2n] (.. 1z 4z)", "[8000n] (.. 1z 8000z)")
        .replace("(arr.ravel a)", "(dim a)");
    program(&large, |ready| {
        let run = |backend: ExecutionBackend, optimize, max_memory| {
            backend.during(|| {
                let mut out = Vec::new();
                let mut options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                options.resources.max_memory = max_memory;
                let result = ready.run_with_host_resource_metrics(
                    &mut crate::FsInput,
                    &mut std::io::empty(),
                    &[],
                    &mut out,
                    options,
                );
                (out, result)
            })
        };
        let max_memory = RuntimeOptions::default().resources.max_memory;
        let (ordinary_out, ordinary) = run(ExecutionBackend::Vm, false, max_memory);
        let (packed_out, packed) = run(ExecutionBackend::Vm, true, max_memory);
        let (hir_out, hir) = run(ExecutionBackend::Hir, true, max_memory);
        assert_eq!(ordinary_out, b"[8000]\n");
        assert_eq!(packed_out, ordinary_out);
        assert_eq!(hir_out, ordinary_out);
        let (_, ordinary) = ordinary.unwrap();
        let (_, packed) = packed.unwrap();
        let (_, hir) = hir.unwrap();
        assert_eq!(packed.work_units, ordinary.work_units);
        assert_eq!(packed.work_units, hir.work_units);
        // The packed initializer retains two 64KB buffers at conversion,
        // rather than a boxed 8000-element range plus the form buffer.
        assert!(packed.tracked_peak_bytes < 256 * 1024);
        assert!(ordinary.tracked_peak_bytes > packed.tracked_peak_bytes);
        for backend in [ExecutionBackend::Vm, ExecutionBackend::Hir] {
            let (output, result) = run(backend, true, 40 * 1024);
            assert!(output.is_empty());
            let fault = result.unwrap_err();
            assert_eq!(fault.start, large.find("(..").unwrap());
            assert!(fault.message.contains("memory"), "{fault:?}");
        }
    });
}

#[test]
fn initium_packed_startup_declines_wide_endpoints() {
    let wide = RANGE_CAST.replace(".. 1z 4z", ".. 9223372036854775808z 9223372036854775811z");
    program(&wide, |ready| {
        let run = |backend: ExecutionBackend| {
            backend.during(|| measured(&ready, false, RuntimeOptions::default()))
        };
        let (out, vm) = run(ExecutionBackend::Vm);
        let (expected, hir) = run(ExecutionBackend::Hir);
        let (status, counters, work) = vm.unwrap();
        let (expected_status, _, expected_work) = hir.unwrap();
        assert_eq!(
            (out, status, work),
            (expected, expected_status, expected_work)
        );
        assert_eq!(counters.vm_startup_numeric_calls, 3);
        assert_eq!(counters.vm_startup_packed_range_forms, 0);
        assert_eq!(counters.hir_dispatches, 0);
    });
}

#[cfg(feature = "backend-audit")]
#[test]
fn initium_packed_startup_retains_the_second_controlled_range_chunk() {
    use super::super::audit::Request;
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    struct AuditDir(PathBuf);
    impl Drop for AuditDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "flux-controlled-range-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&path).unwrap();
    let audit = AuditDir(path);

    let source = |n| {
        RANGE_CAST
            .replace("[2n 2n] (.. 1z 4z)", &format!("[{n}n] (.. 1z {n}z)"))
            .replace("(arr.ravel a)", "(dim a)")
            .replace("!^ =>", "b := <= (-: a) a\n!^ =>")
    };
    let short = source(256);
    let long = source(257);
    let form_span = short.find("(form").unwrap();
    let range_span = long.find("(..").unwrap();
    let cancelled_at = |result: &Result<u8, Error>, start| {
        result
            .as_ref()
            .is_err_and(|err| err.start == start && err.message.contains("execution cancelled"))
    };

    program(&short, |short| {
        program(&long, |long| {
            let run = |ready: &Prepared<'_>, optimize, controlled: bool, cutoff| {
                ExecutionBackend::Vm.during(|| {
                    let token = CancellationToken::new();
                    let invoke = || {
                        embedded(
                            ready,
                            false,
                            RuntimeOptions {
                                optimize,
                                ..RuntimeOptions::default()
                            },
                            controlled.then_some(&token),
                        )
                    };
                    let (out, result) = match cutoff {
                        Some(count) => during_poll_countdown(count, invoke),
                        None => invoke(),
                    };
                    (out, result.map(|exit| exit.status))
                })
            };
            // Both fixtures have the same prefix and operand syntax. At this
            // poll the ordinary 256-element case has advanced to Form; the
            // 257-element case is still at Range, because item 257 checkpoints.
            let cutoff = (0..32)
                .find(|&count| {
                    let short = run(&short, false, true, Some(count));
                    let long = run(&long, false, true, Some(count));
                    cancelled_at(&short.1, form_span) && cancelled_at(&long.1, range_span)
                })
                .expect("the generic range must poll again for item 257");

            let observed = |name, optimize, controlled, cutoff| {
                let sidecar = audit.0.join(name);
                let result = Request::during_strict_test(sidecar.clone(), || {
                    run(&long, optimize, controlled, cutoff)
                });
                let text = fs::read_to_string(sidecar).unwrap();
                let mut rows = text.lines();
                let row: serde_json::Value = serde_json::from_str(rows.next().unwrap()).unwrap();
                assert!(rows.next().is_none(), "execution restarted");
                assert_eq!(row["schema"], 2);
                assert_eq!(row["backend"], "vm");
                assert_eq!(row["reference_audit"], "strict");
                assert_eq!(row["reference_trace"]["complete"], true);
                for field in [
                    "hir_eval_entries",
                    "hir_fallback_entries",
                    "hir_root_action_entries",
                    "reference_eval_entries",
                    "reference_reentries_refused",
                    "unsupported_entries",
                ] {
                    assert_eq!(row[field], 0, "{field}");
                }
                (result, row)
            };
            let (off, off_aux) = observed("cancel-off", false, true, Some(cutoff));
            let (on, on_aux) = observed("cancel-on", true, true, Some(cutoff));
            assert_eq!(on, off);
            assert!(off.0.is_empty() && cancelled_at(&off.1, range_span));
            for row in [&off_aux, &on_aux] {
                assert_eq!(row["startup"]["initializers_entered"], 1);
                assert_eq!(row["startup"]["initializers_published"], 0);
                assert_eq!(row["startup"]["numeric_calls"], 1);
                assert_eq!(row["startup"]["packed_range_forms"], 0);
                assert_eq!(row["startup"]["ready_compare_attempted"], 0);
                assert_eq!(row["startup"]["ready_compare_committed"], 0);
                assert_eq!(row["startup"]["ready_compare_replayed"], 0);
                assert_eq!(row["paths"]["root_action_forced"], 0);
            }

            let (off, off_aux) = observed("complete-off", false, true, None);
            let (on, on_aux) = observed("complete-on", true, true, None);
            assert_eq!(on, off);
            assert_eq!(off, (b"[257]\n".to_vec(), Ok(0)));
            for row in [&off_aux, &on_aux] {
                assert_eq!(row["startup"]["initializers_published"], 2);
                assert_eq!(row["startup"]["numeric_calls"], 5);
                assert_eq!(row["startup"]["packed_range_forms"], 0);
                assert_eq!(row["startup"]["ready_compare_attempted"], 0);
                assert_eq!(row["startup"]["ready_compare_committed"], 0);
                assert_eq!(row["startup"]["ready_compare_replayed"], 0);
            }
            let (positive, row) = observed("uncontrolled-on", true, false, None);
            assert_eq!(positive, off);
            assert_eq!(row["startup"]["packed_range_forms"], 1);
            assert_eq!(row["startup"]["ready_compare_attempted"], 1);
            assert_eq!(row["startup"]["ready_compare_committed"], 1);
            assert_eq!(row["startup"]["ready_compare_replayed"], 0);
        })
    });
}

#[test]
fn initium_closed_data_preserves_authored_failure_and_work_boundaries() {
    for source in [RANGE_CAST, RANGE_SLOTS] {
        program(source, |ready| {
            for optimize in [false, true] {
                let base = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                let run = |backend: ExecutionBackend, options| {
                    let (out, result) = backend.during(|| measured(&ready, false, options));
                    (out, result.map(|(code, _, work)| (code, work)))
                };
                let (_, hir) = run(ExecutionBackend::Hir, base);
                for cap in 1..=hir.unwrap().1 {
                    let mut options = base;
                    options.resources.max_work = cap;
                    assert_eq!(
                        run(ExecutionBackend::Vm, options),
                        run(ExecutionBackend::Hir, options),
                        "work {cap} optimize={optimize}\n{source}"
                    );
                }

                for (elements, exact_bits) in [(3, 1024), (1000, 2)] {
                    let mut options = base;
                    options.resources.max_elements = elements;
                    options.resources.max_exact_bits = exact_bits;
                    let hir = run(ExecutionBackend::Hir, options);
                    assert!(hir.0.is_empty() && hir.1.is_err());
                    assert_eq!(run(ExecutionBackend::Vm, options), hir);
                }
            }
        });
    }
    let wrong = RANGE_CAST.replace("[2n 2n]", "[2n 3n]");
    program(&wrong, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run =
                |backend: ExecutionBackend| backend.during(|| measured(&ready, false, options));
            let hir = run(ExecutionBackend::Hir);
            let (vm, transitions) = trace(|| run(ExecutionBackend::Vm));
            assert_eq!(vm, hir);
            assert!(vm.0.is_empty());
            let failure = vm.1.unwrap_err();
            // Grouping is part of the admitted ArrayForm source span.
            assert_eq!(failure.start, wrong.find("(form").unwrap());
            assert!(matches!(transitions.as_slice(), [Transition::Enter(0, ..)]));
        }
    });
}

#[test]
fn failed_eager_capture_stops_before_callable_publication() {
    let source = include_str!("../../../../tests/fixtures/consummatio/eager-capture-failure.flx");
    program(source, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run =
                |backend: ExecutionBackend| backend.during(|| measured(&ready, false, options));
            let reference = run(ExecutionBackend::Hir);
            let (candidate, transitions) = trace(|| run(ExecutionBackend::Vm));
            assert_eq!(candidate, reference);
            assert!(candidate.0.is_empty());
            let failure = candidate.1.unwrap_err();
            assert_eq!(failure.start, source.find("(?! missing)").unwrap());
            assert!(failure.message.contains("cannot unwrap ?0"));
            assert!(matches!(
                transitions.as_slice(),
                [
                    Transition::Enter(0, ..),
                    Transition::Return(0, ..),
                    Transition::Publish(0, ..),
                    Transition::Enter(1, ..),
                    Transition::Return(1, ..),
                    Transition::Publish(1, ..),
                    Transition::Enter(2, ..),
                ]
            ));
        }
    });
}

#[test]
fn initium_closed_data_does_not_publish_before_refusal_or_cancellation() {
    let declarations = concat!(
        include_str!("../../../../tests/fixtures/consummatio/refused-callback-table-source.flx"),
        "retained := grow empty\n",
    );
    let unsupported = RANGE_CAST.replace("!^ =>", &format!("{declarations}!^ =>"));
    program(&unsupported, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let (hir, reference) =
                ExecutionBackend::Hir.during(|| measured(&ready, false, options));
            assert_eq!(hir, b"[1 2 3 4]\n");
            assert!(reference.is_ok());
            let ((out, vm), partial) =
                trace(|| ExecutionBackend::Vm.during(|| measured(&ready, false, options)));
            assert!(out.is_empty() && partial.is_empty());
            assert!(vm
                .unwrap_err()
                .message
                .contains("VM backend cannot own an eager initializer"));
        }
    });
    program(RANGE_CAST, |ready| {
        let options = RuntimeOptions::default();
        let token = CancellationToken::new();
        token.cancel();
        let run = |backend: ExecutionBackend| {
            backend.during(|| {
                let (out, result) = embedded(&ready, false, options, Some(&token));
                (out, result.map(|exit| exit.status))
            })
        };
        let hir = run(ExecutionBackend::Hir);
        let (vm, partial) = trace(|| run(ExecutionBackend::Vm));
        assert_eq!(vm, hir);
        assert!(vm.0.is_empty() && partial.is_empty());
        assert!(vm.1.unwrap_err().message.contains("execution cancelled"));
    });
}

const REAL_COMPARE: &str = include_str!("../../../../benchmarks/initium_ii/eager-real-compare.flx");

#[test]
fn initium_closed_real_compare_preserves_ordered_charges_and_signed_zero() {
    let scalar = REAL_COMPARE.replace("[3n] (.. -1z 1z)", "[] (.. 0z 0z)");
    let empty = REAL_COMPARE.replace("[3n] (.. -1z 1z)", "[0n] (.. 1z 0z)");
    let broadcast = REAL_COMPARE.replace("<= (-: a) a", "<= (-: a) (:r (form [1n] (.. 0z 0z)))");
    for (source, expected, sites) in [
        (REAL_COMPARE, b"[1 -0 -1]\n[0b 1b 1b]\n".as_slice(), 6),
        (scalar.as_str(), b"[-0]\n[1b]\n".as_slice(), 6),
        (empty.as_str(), b"[]\n[]\n".as_slice(), 6),
        (broadcast.as_str(), b"[1 -0 -1]\n[0b 1b 1b]\n".as_slice(), 9),
    ] {
        program(source, |ready| {
            for optimize in [false, true] {
                let options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                let run =
                    |backend: ExecutionBackend| backend.during(|| measured(&ready, false, options));
                let (hir_output, hir) = run(ExecutionBackend::Hir);
                let ((vm_output, vm), transitions) = trace(|| run(ExecutionBackend::Vm));
                let (status, metrics, work) = vm.unwrap();
                let (hir_status, _, hir_work) = hir.unwrap();
                assert_eq!(
                    (&vm_output, status, work),
                    (&hir_output, hir_status, hir_work)
                );
                assert_eq!(vm_output, expected);
                let publications: Vec<_> = transitions
                    .iter()
                    .filter_map(|transition| match transition {
                        Transition::Publish(slot, ..) => Some(*slot),
                        _ => None,
                    })
                    .collect();
                assert_eq!(publications, [0, 1, 2]);
                assert_eq!(metrics.vm_startup_initializer_entries, 3);
                assert_eq!(metrics.vm_startup_initializer_returns, 3);
                assert_eq!(metrics.vm_startup_initializer_publications, 3);
                assert_eq!(metrics.vm_startup_numeric_calls, sites);
                let eligible = usize::from(optimize && sites == 6);
                assert_eq!(metrics.vm_startup_ready_compare_attempts, eligible);
                assert_eq!(metrics.vm_startup_ready_compare_commits, eligible);
                assert_eq!(metrics.vm_startup_ready_compare_replays, 0);
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_fallback_dispatches, 0);
                assert_eq!(metrics.hir_root_action_entries, 0);
                assert_eq!(metrics.vm_ready_packed_commits, 0);
                assert_eq!(metrics.vm_ready_packed_replays, 0);
                assert_eq!(metrics.vm_staged_packed_commits, 0);
                let (preview_output, preview) = run(ExecutionBackend::Preview);
                let (preview_status, preview, preview_work) = preview.unwrap();
                assert_eq!(
                    (preview_output, preview_status, preview_work),
                    (vm_output, status, work)
                );
                assert_eq!(preview.vm_startup_initializer_publications, 0);
                assert_eq!(preview.vm_startup_numeric_calls, 0);
                assert_eq!(preview.vm_startup_ready_compare_attempts, 0);
                assert_eq!(preview.vm_startup_ready_compare_commits, 0);
            }
        });
    }
}

#[test]
fn initium_ready_comparison_reuses_the_earlier_array_when_headroom_declines() {
    let source = include_str!("../../../../benchmarks/initium_ii/eager-fused-comparison.flx");
    program(source, |ready| {
        let wide = RuntimeOptions::default();
        let mut limited = wide;
        // Insufficient headroom for the conservative ready-plan proof,
        // but adequate for the two authored packed native operations.
        limited.resources.max_memory = 256 * 1024;
        let run = |options| ExecutionBackend::Vm.during(|| measured(&ready, false, options));
        let (packed_out, packed) = run(wide);
        let (ordinary_out, ordinary) = run(limited);
        assert!(packed_out.is_empty() && ordinary_out.is_empty());
        let (packed_status, packed, packed_work) = packed.unwrap();
        let (ordinary_status, ordinary, ordinary_work) = ordinary.unwrap();
        assert_eq!(packed_status, 0);
        assert_eq!(
            (ordinary_status, ordinary_work),
            (packed_status, packed_work)
        );
        assert_eq!(packed.vm_startup_ready_compare_attempts, 1);
        assert_eq!(packed.vm_startup_ready_compare_commits, 1);
        assert_eq!(ordinary.vm_startup_ready_compare_attempts, 1);
        assert_eq!(ordinary.vm_startup_ready_compare_commits, 0);
        for evidence in [packed, ordinary] {
            assert_eq!(evidence.vm_startup_ready_compare_replays, 0);
            assert_eq!(evidence.vm_startup_numeric_calls, 5);
            assert_eq!(evidence.vm_startup_initializer_entries, 2);
            assert_eq!(evidence.vm_startup_initializer_publications, 2);
            assert_eq!(evidence.hir_dispatches, 0);
            assert_eq!(evidence.hir_fallback_dispatches, 0);
            assert_eq!(evidence.hir_root_action_entries, 0);
        }
    });
}

#[test]
fn initium_closed_real_compare_preserves_operand_failure_and_work_boundaries() {
    for (rhs, fault_at, message) in [
        (
            ":r (form [2n] (.. 1z 2z))",
            "<=",
            "incompatible trailing axes for array broadcasting",
        ),
        (
            ":r (form [3n] (.. 1z 2z))",
            "(form [3n] (.. 1z 2z))",
            "array shape does not match the number of elements",
        ),
    ] {
        let source = REAL_COMPARE.replace("<= (-: a) a", &format!("<= (-: a) ({rhs})"));
        program(&source, |ready| {
            for optimize in [false, true] {
                let options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                let run = |backend: ExecutionBackend| {
                    let (out, result) = backend.during(|| measured(&ready, false, options));
                    (out, result.map(|(status, _, work)| (status, work)))
                };
                let ((output, vm), transitions) = trace(|| run(ExecutionBackend::Vm));
                let (hir_output, hir) = run(ExecutionBackend::Hir);
                assert_eq!(output, hir_output);
                assert!(output.is_empty());
                assert_eq!(vm, hir);
                let failure = vm.unwrap_err();
                assert_eq!(failure.start, source.find(fault_at).unwrap());
                assert!(failure.message.contains(message), "{failure:?}");
                assert!(matches!(
                    transitions.as_slice(),
                    [
                        Transition::Enter(0, ..),
                        Transition::Return(0, ..),
                        Transition::Publish(0, ..),
                        Transition::Enter(1, ..),
                        Transition::Return(1, ..),
                        Transition::Publish(1, ..),
                        Transition::Enter(2, ..)
                    ]
                ));
            }
        });
    }
    program(REAL_COMPARE, |ready| {
        for optimize in [false, true] {
            let base = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run = |backend: ExecutionBackend, options| {
                let (out, result) = backend.during(|| measured(&ready, false, options));
                (out, result.map(|(status, _, work)| (status, work)))
            };
            let work = run(ExecutionBackend::Hir, base).1.unwrap().1;
            for cap in 1..=work {
                let mut options = base;
                options.resources.max_work = cap;
                assert_eq!(
                    run(ExecutionBackend::Vm, options),
                    run(ExecutionBackend::Hir, options),
                    "limit {cap}; optimize={optimize}"
                );
            }
        }
    });
}

const REAL_MATRIX_WRAPPER: &str =
    include_str!("../../../../benchmarks/initium_ii/eager-real-matrix-wrapper.flx");

#[test]
fn initium_closed_matrix_wrapper_publishes_ordered_real_cells_without_fallback() {
    program(REAL_MATRIX_WRAPPER, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run =
                |backend: ExecutionBackend| backend.during(|| measured(&ready, false, options));
            let (expected, hir) = run(ExecutionBackend::Hir);
            let ((actual, vm), transitions) = trace(|| run(ExecutionBackend::Vm));
            let (hir_status, _, hir_work) = hir.unwrap();
            let (status, vm, work) = vm.unwrap();
            assert_eq!(actual, expected);
            assert_eq!(actual, b"[2 2]\n[14 32 32 77]\n");
            assert_eq!((status, work), (hir_status, hir_work));
            assert!(matches!(
                transitions.as_slice(),
                [
                    Transition::Callable(0),
                    Transition::Enter(1, ..),
                    Transition::Return(1, ..),
                    Transition::Publish(1, ..),
                    Transition::Enter(2, ..),
                    Transition::Return(2, ..),
                    Transition::Publish(2, ..)
                ]
            ));
            assert_eq!(vm.vm_startup_initializer_publications, 2);
            assert_eq!(vm.vm_startup_numeric_calls, 4);
            assert_eq!(vm.packed_matrix_products, usize::from(optimize));
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);
            let (preview_output, preview) = run(ExecutionBackend::Preview);
            let (preview_status, preview, preview_work) = preview.unwrap();
            assert_eq!(
                (preview_output, preview_status, preview_work),
                (actual, status, work)
            );
            assert_eq!(preview.vm_startup_initializer_publications, 0);
            assert_eq!(preview.vm_startup_numeric_calls, 0);
        }
    });
}

#[test]
fn initium_closed_matrix_wrapper_preserves_source_failure_and_budget_order() {
    for (extent, culprit, diagnostic, published) in [
        ("[6n]", "arr.mul a b", "arr.mul requires rank-two arrays", 1),
        (
            "[6n 2n]",
            "(form",
            "array shape does not match the number of elements",
            0,
        ),
    ] {
        let changed = REAL_MATRIX_WRAPPER.replace("[2n 3n]", extent);
        program(&changed, |ready| {
            for optimize in [false, true] {
                let options = RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                };
                let run = |backend: ExecutionBackend| {
                    let (out, result) = backend.during(|| measured(&ready, false, options));
                    (out, result.map(|(status, _, work)| (status, work)))
                };
                let ((out, vm), transitions) = trace(|| run(ExecutionBackend::Vm));
                let (hir_out, hir) = run(ExecutionBackend::Hir);
                assert_eq!(out, hir_out);
                assert!(out.is_empty());
                assert_eq!(vm, hir);
                let failure = vm.unwrap_err();
                assert_eq!(failure.start, changed.find(culprit).unwrap());
                assert!(failure.message.contains(diagnostic), "{failure:?}");
                assert_eq!(
                    transitions
                        .iter()
                        .filter(|item| matches!(item, Transition::Publish(..)))
                        .count(),
                    published
                );
                assert!(matches!(transitions.last(), Some(Transition::Enter(..))));
            }
        });
    }
    program(REAL_MATRIX_WRAPPER, |ready| {
        for optimize in [false, true] {
            let base = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run = |backend: ExecutionBackend, options| {
                let (out, result) = backend.during(|| measured(&ready, false, options));
                (out, result.map(|(status, _, work)| (status, work)))
            };
            let work = run(ExecutionBackend::Hir, base).1.unwrap().1;
            for cap in 1..=work {
                let mut options = base;
                options.resources.max_work = cap;
                assert_eq!(
                    run(ExecutionBackend::Vm, options),
                    run(ExecutionBackend::Hir, options),
                    "work limit {cap}; optimize={optimize}"
                );
            }
        }
    });
}

const LITERAL_ROWS: &str = include_str!("../../../../benchmarks/initium_ii/eager-literal-rows.flx");

#[test]
fn initium_literal_rows_startup_publishes_rows_and_empty_schema_in_order() {
    const GOLDEN: &[u8] =
        b"[{id := 1; due := 800; paid := 780} {id := 2; due := 500; paid := 540}]\n\
[{id := 2; name := silver} {id := 1; name := gold}]\n[]\n";
    program(LITERAL_ROWS, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run =
                |backend: ExecutionBackend| backend.during(|| measured(&ready, false, options));
            let (reference, hir) = run(ExecutionBackend::Hir);
            assert_eq!(reference, GOLDEN);
            let ((out, vm), transitions) = trace(|| run(ExecutionBackend::Vm));
            assert_eq!(out, reference);
            let (status, vm, work) = vm.unwrap();
            let (hir_status, _, hir_work) = hir.unwrap();
            assert_eq!((status, work), (hir_status, hir_work));
            let published: Vec<_> = transitions
                .iter()
                .filter_map(|transition| match transition {
                    Transition::Publish(slot, ..) => Some(*slot),
                    _ => None,
                })
                .collect();
            assert_eq!(published, [0, 1, 2]);
            assert_eq!(vm.vm_startup_initializer_entries, 3);
            assert_eq!(vm.vm_startup_initializer_returns, 3);
            assert_eq!(vm.vm_startup_initializer_publications, 3);
            assert_eq!(vm.nucleus_relational_calls, 3);
            assert_eq!(vm.vm_native_value_transports, 3);
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);

            let (preview_out, preview) = run(ExecutionBackend::Preview);
            assert_eq!(preview_out, reference);
            let (status, preview, preview_work) = preview.unwrap();
            assert_eq!((status, preview_work), (hir_status, work));
            // Ordinary immutable row transport is now source-verified even
            // in Preview; the whole entry still has its separate root owner.
            assert_eq!(preview.vm_startup_initializer_publications, 3);
        }
    });
}

#[test]
fn initium_literal_rows_startup_preserves_work_and_first_cell_failure() {
    program(LITERAL_ROWS, |ready| {
        for optimize in [false, true] {
            let base = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run = |backend: ExecutionBackend, options| {
                let (output, result) = backend.during(|| measured(&ready, false, options));
                (output, result.map(|(status, _, work)| (status, work)))
            };
            let (_, hir) = run(ExecutionBackend::Hir, base);
            for cap in 1..=hir.unwrap().1 {
                let mut options = base;
                options.resources.max_work = cap;
                assert_eq!(
                    run(ExecutionBackend::Vm, options),
                    run(ExecutionBackend::Hir, options),
                    "work {cap} optimize={optimize}"
                );
            }
            let mut options = base;
            options.resources.max_exact_bits = 8;
            let hir = run(ExecutionBackend::Hir, options);
            assert_eq!(
                hir.1.as_ref().unwrap_err().start,
                LITERAL_ROWS.find("800z").unwrap()
            );
            let (vm, partial) = trace(|| run(ExecutionBackend::Vm, options));
            assert_eq!(vm, hir);
            assert!(vm.0.is_empty());
            assert!(matches!(partial.as_slice(), [Transition::Enter(0, ..)]));
        }
    });
}

#[test]
fn initium_owns_the_complete_reconciliation_schedule() {
    const FULL: &str =
        include_str!("../../../../benchmarks/workloads/composite/reconciliation.flx");
    const GOLDEN: &[u8] =
        include_bytes!("../../../../benchmarks/workloads/composite/expected/reconciliation.stdout");
    program(FULL, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let (hir, reference) =
                ExecutionBackend::Hir.during(|| measured(&ready, false, options));
            let (hir_status, _, hir_work) = reference.unwrap();
            let ((out, vm), transitions) =
                trace(|| ExecutionBackend::Vm.during(|| measured(&ready, false, options)));
            let (vm_status, metrics, vm_work) = vm.unwrap();
            assert_eq!((vm_status, vm_work), (hir_status, hir_work));
            assert_eq!(vm_status, 0);
            assert_eq!(hir, GOLDEN);
            assert_eq!(out, GOLDEN);
            assert_eq!(metrics.hir_dispatches, 0);
            assert_eq!(metrics.hir_fallback_dispatches, 0);
            assert_eq!(metrics.hir_root_action_entries, 0);
            assert_eq!(metrics.vm_unsupported_routes, 0);
            assert_eq!(metrics.vm_inclusive_scan_publications, 1);
            assert_eq!(transitions.len(), 12 * 3);
            for (slot, steps) in transitions.chunks_exact(3).enumerate() {
                let Transition::Enter(_, expr, function) = steps[0] else {
                    panic!("missing verified initializer entry: {steps:?}");
                };
                assert_eq!(steps, initializer(slot, expr, function));
            }
        }
    });
}

type ObservedJoin = Vec<(i128, i128)>;

thread_local! {
    static JOIN_SLOT: Cell<Option<usize>> = const { Cell::new(None) };
    static JOIN_PAIRS: RefCell<Option<ObservedJoin>> = const { RefCell::new(None) };
}

pub(super) fn observe_pair_table(slot: usize, value: &crate::hir_eval::V) {
    use crate::hir_eval::V;
    if JOIN_SLOT.get() != Some(slot) {
        return;
    }
    let V::Table(table) = value else {
        panic!("expected joined table publication");
    };
    // This test retains only small primitive tags, not table backing,
    // temporary rows, or allocation leases.
    assert!(table.len() <= 16);
    let tag = |row: &V| {
        let V::Record(row) = row else {
            panic!("expected a record row")
        };
        let Some(V::Exact(tag)) = row.field("tag") else {
            panic!("expected a row tag")
        };
        tag.numerator()
    };
    let observed = (0..table.len())
        .map(|i| {
            let V::Tuple(row) = table.get(i).unwrap() else {
                panic!("expected paired join row");
            };
            let [left, right] = row.as_ref() else {
                panic!("expected two rows")
            };
            (tag(left), tag(right))
        })
        .collect();
    let _ = JOIN_PAIRS.replace(Some(observed));
}

fn watch_join<T>(slot: usize, run: impl FnOnce() -> T) -> (T, Option<ObservedJoin>) {
    struct Restore(Option<usize>, Option<ObservedJoin>);
    impl Drop for Restore {
        fn drop(&mut self) {
            JOIN_SLOT.set(self.0);
            let _ = JOIN_PAIRS.replace(self.1.take());
        }
    }
    let _restore = Restore(JOIN_SLOT.replace(Some(slot)), JOIN_PAIRS.take());
    let result = run();
    (result, JOIN_PAIRS.take())
}

const KEYED_JOIN: &str =
    include_str!("../../../../benchmarks/initium_ii/eager-keyed-inner-join.flx");

#[test]
fn initium_keyed_inner_join_uses_exact_native_keys_and_stable_pairs() {
    program(KEYED_JOIN, |ready| {
        for optimize in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run =
                |backend: ExecutionBackend| backend.during(|| measured(&ready, false, options));
            let (hir_out, hir) = run(ExecutionBackend::Hir);
            assert_eq!(hir_out, b"joined\n");
            let ((out, vm), observed) = watch_join(2, || run(ExecutionBackend::Vm));
            assert_eq!(out, hir_out);
            let (status, vm, work) = vm.unwrap();
            let (hir_status, _, hir_work) = hir.unwrap();
            assert_eq!((status, work), (hir_status, hir_work));
            assert_eq!(
                observed.unwrap(),
                [(10, 102), (10, 103), (20, 101), (30, 102), (30, 103)],
            );
            assert_eq!(vm.vm_startup_initializer_publications, 3);
            assert_eq!(vm.nucleus_relational_calls, 0);
            assert_eq!(vm.vm_native_value_transports, 2);
            assert_eq!(vm.vm_join_owned, 1);
            assert_eq!(vm.vm_join_publications, 1);
            assert_eq!(vm.hir_dispatches, 0);
            assert_eq!(vm.hir_fallback_dispatches, 0);
            assert_eq!(vm.hir_root_action_entries, 0);
            let (preview_out, preview) = run(ExecutionBackend::Preview);
            assert_eq!(preview_out, hir_out);
            assert_eq!(preview.unwrap().1.vm_startup_initializer_publications, 0);
        }
    });
}

#[test]
fn initium_keyed_inner_join_preserves_work_and_the_output_limit() {
    program(KEYED_JOIN, |ready| {
        for optimize in [false, true] {
            let base = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let run = |backend: ExecutionBackend, options| {
                let (out, value) = backend.during(|| measured(&ready, false, options));
                (out, value.map(|(status, _, work)| (status, work)))
            };
            let work = run(ExecutionBackend::Hir, base).1.unwrap().1;
            for cap in 1..=work {
                let mut options = base;
                options.resources.max_work = cap;
                assert_eq!(
                    run(ExecutionBackend::Vm, options),
                    run(ExecutionBackend::Hir, options)
                );
            }
            let mut options = base;
            options.resources.max_elements = 4;
            let hir = run(ExecutionBackend::Hir, options);
            assert!(hir.0.is_empty());
            assert!(hir
                .1
                .as_ref()
                .unwrap_err()
                .message
                .contains("join output row limit exceeded"));
            let (vm, partial) = trace(|| run(ExecutionBackend::Vm, options));
            assert_eq!(vm, hir);
            assert!(matches!(partial.last(), Some(Transition::Enter(2, ..))));
        }
    });
}
