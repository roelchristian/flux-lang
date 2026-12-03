use super::scalar_vm::with_registrum;
use crate::{
    eval::Output,
    hir::{executable::FunctionId, ExprId},
    hir_eval::{cancellation::during_poll_countdown, ExecutionMetrics},
    semantic::{prepare, Mode, Prepared},
    CancellationToken, Error, HostCapabilities, HostEnvironment, RuntimeOptions,
};
use std::cell::RefCell;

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
        "/benchmarks/initium/main.flx"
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
fn unsupported_or_non_scalar_program_declines_entire_startup() {
    for (source, has_full_image) in [
        // A full scalar image can carry a function-valued global, but the
        // initial claimed prefix must not run if a later global might escape.
        ("early := 7z\nplus(a,b:z):z := + a b\nspecialized := @ &plus early\n!^ =>\n    ! print @ specialized 5z\n", true),
        // Early type-directed callable installation is outside the full
        // scalar image. Preserve reference startup for the entire program.
        (r#"box[~a] ::
    | boxed ~a
inc(x:z):z := + x 1z
sample : box[z] := @: &inc (boxed 6z)
functor box ::
    map := &mapper
mapper(f: ~a -> ~b, item: box[~a]): box[~b] := ?= item =>
    boxed x : boxed (@ f x)
!^ =>
    ! print sample
"#, false),
        // No full image: neither the scalar prefix nor the sequence initializer
        // can be selectively run through the VM startup schedule.
        ("early := 7z\nlater := [early 8z]\n!^ =>\n    ! print later\n", false),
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
            assert!(transitions.is_empty(), "unexpected partial claim: {transitions:?}");
        });
    }
}
