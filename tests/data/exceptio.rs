use flux_lang::{
    diagnostic::{Category, Related},
    hir::Span,
    hir_eval::with_registrum,
    parser,
    semantic::{prepare, Mode, Prepared},
    CancellationToken, Error, FsInput, HostCapabilities, HostCapability, HostEnvironment,
    RuntimeOptions,
};
use std::io::{self, Write};

const SCRIPT: &str = include_str!("../../tests/fixtures/effects/continuatio/shared_failure.flx");
const TERMINAL: &str = "^? (escape_path shared)";
const COMMITTED: &[u8] = b"start\n36\n";

fn span(fragment: &str) -> Span {
    let offset = SCRIPT.find(fragment).unwrap();
    Span::new(offset, offset + fragment.len())
}

fn options(optimize: bool) -> RuntimeOptions {
    RuntimeOptions {
        optimize,
        ..RuntimeOptions::default()
    }
}

fn observe(
    prepared: &Prepared<'_>,
    vm: bool,
    options: RuntimeOptions,
) -> (Result<(), Error>, Vec<u8>) {
    let mut output = Vec::new();
    let result = with_registrum(vm, || {
        prepared.run_with_host_options(&mut FsInput, &mut io::empty(), &[], &mut output, options)
    });
    (result.map(|report| assert_eq!(report.status, 0)), output)
}

fn assert_escaped_alias(error: &Error) {
    let diagnostic = error.structured().unwrap();
    assert_eq!(diagnostic.category, Category::RuntimeOperational);
    assert_eq!(diagnostic.primary, span("^: stopped payload"));
    assert!(diagnostic.message.ends_with("stopped 6"), "{diagnostic:?}");
    assert_eq!(
        diagnostic.related,
        [span("^? saved"), span(TERMINAL)].map(|span| Related {
            span,
            label: "propagated here".into(),
        })
    );
}

#[test]
fn exceptio_recovered_alias_does_not_taint_escaped_failure_or_repeat_effects() {
    let fault = parser::parse(SCRIPT).unwrap();
    let fault = prepare(&fault, Mode::Script).unwrap();
    // Only remove the escaping user failure. The first failure and selected
    // recovery arm are still executed, now with a successful measured exit.
    let success = parser::parse(&SCRIPT.replace(TERMINAL, "0z")).unwrap();
    let success = prepare(&success, Mode::Script).unwrap();

    for optimize in [false, true] {
        let options = options(optimize);
        let [reference, candidate] = [false, true].map(|vm| {
            let mut output = Vec::new();
            let (result, execution, cost) = with_registrum(vm, || {
                success.run_with_host_execution_metrics(
                    &mut FsInput,
                    &mut io::empty(),
                    &[],
                    &mut output,
                    options,
                    true,
                )
            })
            .unwrap();
            assert_eq!(result.status, 0);
            assert_eq!(output, b"start\n36\nafter\n");
            assert_eq!(execution.vm_recover_selected, usize::from(vm));
            if vm {
                assert!(execution.scalar_vm_instructions > 0);
            }
            cost.unwrap().work_units
        });
        assert_eq!(candidate, reference);
        let mut fuel_failure_after_recovery = false;
        let mut escaped_alias = false;
        let baseline = observe(&fault, false, options);
        assert_eq!(baseline.1, COMMITTED);
        assert_escaped_alias(&baseline.0.unwrap_err());

        // Stop only when the original terminal raise is observed in both
        // modes, after visiting every smaller policy budget.
        for cap in 1..=reference + 32 {
            let mut limited = options;
            limited.resources.max_work = cap;
            let (result, output) = observe(&fault, false, limited);
            assert_eq!(
                (result.clone(), output.clone()),
                observe(&fault, true, limited),
                "optimize={optimize}, cap={cap}"
            );
            let error = result.unwrap_err();
            let d = error.structured().unwrap();
            if d.category == Category::RuntimeOperational {
                assert_escaped_alias(&error);
                assert_eq!(output, COMMITTED);
                escaped_alias = true;
                break;
            }
            assert_eq!(d.category, Category::RuntimeDomain);
            assert_eq!(d.message, "prototype execution limit exhausted");
            assert!(d.related.is_empty());
            assert!(COMMITTED.starts_with(&output));
            fuel_failure_after_recovery |= output == COMMITTED;
        }
        assert!(escaped_alias && fuel_failure_after_recovery);

        // Fault inside the selected scalar arm: it must replace, not report,
        // the recovered typed failure, and leave no later effect.
        let mut limited = options;
        limited.resources.max_exact_bits = 5;
        for vm in [false, true] {
            let (result, output) = observe(&fault, vm, limited);
            assert_eq!(output, b"start\n");
            let error = result.unwrap_err();
            let d = error.structured().unwrap();
            assert_eq!(d.category, Category::RuntimeDomain);
            assert_eq!(d.primary, span("* payload payload"));
            assert_eq!(d.message, "exact numeric resource bit limit exceeded");
            assert!(d.related.is_empty());
        }
    }
}

#[derive(Default)]
struct InterruptingSink {
    output: Vec<u8>,
    writes: Vec<Vec<u8>>,
    flushes: usize,
    trigger: Option<CancellationToken>,
}

impl Write for InterruptingSink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.writes.push(bytes.to_vec());
        self.output.extend_from_slice(bytes);
        if bytes == b"36" {
            if let Some(token) = self.trigger.take() {
                token.cancel();
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flushes += 1;
        Ok(())
    }
}

#[test]
fn exceptio_cancels_after_recovery_publication_without_replaying_or_poisoning_next_force() {
    let parsed = parser::parse(SCRIPT).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        let options = options(optimize);
        for vm in [false, true] {
            let token = CancellationToken::new();
            let mut sink = InterruptingSink {
                trigger: Some(token.clone()),
                ..Default::default()
            };
            let fault = with_registrum(vm, || {
                prepared.run_in_host_cancellation(
                    HostEnvironment {
                        files: &mut FsInput,
                        stdin: &mut io::empty(),
                        arguments: &[],
                        stdout: &mut sink,
                        capabilities: HostCapabilities::NONE.with(HostCapability::ConsoleOutput),
                    },
                    options,
                    &token,
                )
            })
            .unwrap_err();
            assert!(token.is_cancelled());
            let d = fault.structured().unwrap();
            assert_eq!(d.category, Category::RuntimeDomain);
            assert_eq!(d.primary, span("! print restored"));
            assert_eq!(d.message, "execution cancelled");
            assert!(d.related.is_empty());
            // The writer accepted the second line's payload before the
            // existing post-write poll. No LF, flush, or replay may follow.
            assert_eq!(sink.output, b"start\n36");
            assert_eq!(
                sink.writes,
                [b"start".as_slice(), b"\n", b"36"].map(<[u8]>::to_vec)
            );
            assert_eq!(sink.flushes, 1);

            let (again, output) = observe(&prepared, vm, options);
            assert_eq!(output, COMMITTED);
            assert_escaped_alias(&again.unwrap_err());
        }
    }
}
