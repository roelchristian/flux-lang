//! Callback-free host actions retain their identity through ordinary VM
//! values. Observe consumed input and acquired services as well as output.
use super::constructio::watch;
use crate::{
    hir_eval::cancellation::during_poll_countdown,
    parser,
    semantic::{prepare, Mode, Prepared},
    CancellationToken, ExecutionBackend, HostCapabilities, HostCapability, HostEnvironment,
    IoLimits, OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::{cell::RefCell, io, rc::Rc};

const READLINE: &str =
    include_str!("../../../../tests/fixtures/consummatio/native-host-readline.flx");
const ORDERED: &str = include_str!("../../../../benchmarks/qualification/transitus/ordered.flx");
const FILES: &str = "<< io\n<< clock\n<< sys\nkeep(value:~a):~a := value\nread := keep (io.read \"injected.txt\")\nexists := keep (io.exists \"Cargo.toml\")\nwall := keep clock.now\ntick := keep clock.monotonic\narguments := keep sys.args\n!^ =>\n    ! print \"constructed\"\n    present := ^? ! exists\n    first := ^? ! read\n    again := ^? ! read\n    a := ^? ! wall\n    b := ^? ! tick\n    c := ^? ! wall\n    args := ! arguments\n    ! print (present,first,again,a,b,c,args)\n";
const INERT: &str = "<< io\n<< clock\n<< sys\nkeep(value:~a):~a := value\nread := keep (io.read \"must-not-open\")\nexists := keep (io.exists \"must-not-check\")\nline := keep io.readln\nwall := keep clock.now\ntick := keep clock.monotonic\narguments := keep sys.args\n! =>\n    ()\n";

#[derive(Default)]
struct Services {
    events: Rc<RefCell<Vec<String>>>,
    wall: u8,
    tick: u8,
}

impl RuntimeInput for Services {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.events.borrow_mut().push(format!("open:{path}"));
        let events = Rc::clone(&self.events);
        let path = path.to_owned();
        Ok(OpenedInput::scoped(
            io::Cursor::new(b"injected"),
            Some(8),
            move || events.borrow_mut().push(format!("release:{path}")),
        ))
    }

    fn wall_clock_ns(&mut self) -> io::Result<i128> {
        self.wall += 1;
        self.events.borrow_mut().push("wall".into());
        Ok(-10_000 + i128::from(self.wall))
    }

    fn monotonic_clock_ns(&mut self) -> io::Result<i128> {
        self.tick += 1;
        self.events.borrow_mut().push("tick".into());
        Ok(100 * i128::from(self.tick))
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Observation {
    result: Result<u8, crate::Error>,
    output: Vec<u8>,
    consumed: u64,
    events: Vec<String>,
    cancelled: bool,
}

#[derive(Clone, Copy)]
struct Settings {
    optimize: bool,
    grants: HostCapabilities,
    work: usize,
    poll: Option<usize>,
    input_limit: Option<u64>,
    readmit: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            optimize: false,
            grants: HostCapabilities::ALL,
            work: usize::MAX,
            poll: None,
            input_limit: None,
            readmit: false,
        }
    }
}

fn observe(
    prepared: &Prepared<'_>,
    backend: ExecutionBackend,
    bytes: &[u8],
    settings: Settings,
) -> Observation {
    let mut services = Services::default();
    let mut stdin = io::Cursor::new(bytes);
    let mut output = Vec::new();
    let token = CancellationToken::new();
    let arguments = ["--literal".to_owned(), "two words".to_owned()];
    let host = HostEnvironment {
        files: &mut services,
        stdin: &mut stdin,
        arguments: &arguments,
        stdout: &mut output,
        capabilities: settings.grants,
    };
    let options = RuntimeOptions {
        optimize: settings.optimize,
        resources: crate::ResourcePolicy {
            max_work: settings.work,
            ..Default::default()
        },
    };
    let execute = || match (settings.readmit, settings.poll.is_some()) {
        (false, false) => prepared.run_in_host(host, options),
        (false, true) => prepared.run_in_host_cancellation(host, options, &token),
        (true, false) => crate::hir_eval::run_in_host(prepared.hir(), host, options),
        (true, true) => {
            crate::hir_eval::run_in_host_cancellation(prepared.hir(), host, options, &token)
        }
    };
    let result = IoLimits {
        max_input_bytes: settings.input_limit,
        max_output_bytes: None,
    }
    .during(|| {
        watch::during(|| {
            backend.during(|| match settings.poll {
                None => execute(),
                Some(count) => during_poll_countdown(count, execute),
            })
        })
    });
    let events = services.events.borrow().clone();
    Observation {
        result: result.map(|exit| exit.status),
        output,
        consumed: stdin.position(),
        events,
        cancelled: token.is_cancelled(),
    }
}

fn assert_cutoffs(prepared: &Prepared<'_>, source: &str, bytes: &[u8], optimize: bool) {
    let settings = Settings {
        optimize,
        ..Default::default()
    };
    let expected = observe(prepared, ExecutionBackend::Hir, bytes, settings);
    assert_eq!(
        observe(prepared, ExecutionBackend::Vm, bytes, settings),
        expected
    );
    for cancellation in [false, true] {
        let mut complete = false;
        for cutoff in 0..1024 {
            let settings = if cancellation {
                Settings {
                    poll: Some(cutoff),
                    ..settings
                }
            } else {
                Settings {
                    work: cutoff + 1,
                    ..settings
                }
            };
            let reference = observe(prepared, ExecutionBackend::Hir, bytes, settings);
            assert_eq!(
                observe(prepared, ExecutionBackend::Vm, bytes, settings),
                reference,
                "optimize={optimize}, cancellation={cancellation}, cutoff={cutoff}: {source}"
            );
            if reference == expected {
                complete = true;
                break;
            }
        }
        assert!(complete, "keep the exhaustive sweep bounded: {source}");
    }
}

#[test]
fn retained_and_returned_readline_preserve_crlf_eof_encoding_and_every_checkpoint() {
    for (source, bytes, expected) in [
        (
            READLINE,
            b"alpha\r\n\nlast\r".as_slice(),
            b"(ok ?1 alpha, ok ?1 , ok ?1 last\r, ok ?0)\n".as_slice(),
        ),
        (
            READLINE,
            b"".as_slice(),
            b"(ok ?0, ok ?0, ok ?0, ok ?0)\n".as_slice(),
        ),
        (
            READLINE,
            b"\xff\r\nz\n".as_slice(),
            b"(err encoding stdin, ok ?1 z, ok ?0, ok ?0)\n".as_slice(),
        ),
        (
            ORDERED,
            b"first\r\nsecond\n".as_slice(),
            b"(first, ?1 second)\n(empty, exact, false prefix, two true, other)\n".as_slice(),
        ),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let settings = Settings {
                optimize,
                ..Default::default()
            };
            let reference = observe(&prepared, ExecutionBackend::Hir, bytes, settings);
            assert_eq!(reference.result, Ok(0));
            assert_eq!(reference.output, expected);
            assert_eq!(reference.consumed, bytes.len() as u64);
            assert_cutoffs(&prepared, source, bytes, optimize);
            // A rejected UTF-8 line still consumes its complete wire bytes;
            // overflow must preserve the exact cursor and force diagnostic.
            for limit in 0..=bytes.len() + 1 {
                let settings = Settings {
                    input_limit: Some(limit as u64),
                    ..settings
                };
                assert_eq!(
                    observe(&prepared, ExecutionBackend::Vm, bytes, settings),
                    observe(&prepared, ExecutionBackend::Hir, bytes, settings),
                    "input limit={limit}: {source}"
                );
            }
        }
    }
}

#[test]
fn native_host_construction_is_inert_and_forces_use_injected_services_once() {
    for source in [INERT, FILES] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let settings = Settings {
                optimize,
                ..Default::default()
            };
            let reference = observe(&prepared, ExecutionBackend::Hir, b"untouched", settings);
            if source == INERT {
                assert_eq!(reference.result, Ok(0));
                assert!(reference.output.is_empty());
                assert!(reference.events.is_empty());
                assert_eq!(reference.consumed, 0);
                for grants in [HostCapabilities::NONE, HostCapabilities::ALL] {
                    let settings = Settings { grants, ..settings };
                    assert_eq!(
                        observe(&prepared, ExecutionBackend::Vm, b"untouched", settings),
                        reference
                    );
                }
            } else {
                assert_eq!(reference.result, Ok(0));
                assert_eq!(reference.output, b"constructed\n(1b, injected, injected, -9999, 100, -9998, [--literal two words])\n");
                assert_eq!(
                    reference.events,
                    [
                        "open:injected.txt",
                        "release:injected.txt",
                        "open:injected.txt",
                        "release:injected.txt",
                        "wall",
                        "tick",
                        "wall"
                    ]
                );
                assert_eq!(reference.consumed, 0);
                assert_cutoffs(&prepared, source, b"untouched", optimize);
            }
        }
    }
}

#[test]
fn retained_host_forces_recheck_current_grants_after_prepared_and_readmitted_runs() {
    for (source, capability, marker, text) in [
        ("<< io\nkeep(x:~a):~a := x\nsaved := keep io.readln\n!^ =>\n    value := ^? ! saved\n    ()\n", HostCapability::ConsoleInput, "! saved", b"line\n".as_slice()),
        ("<< io\nkeep(x:~a):~a := x\nsaved := keep (io.read \"injected.txt\")\n!^ =>\n    value := ^? ! saved\n    ()\n", HostCapability::FileRead, "! saved", b"untouched".as_slice()),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let allow = HostCapabilities::NONE.with(capability);
        for optimize in [false, true] {
            for readmit in [false, true] {
                for grants in [HostCapabilities::NONE, allow, HostCapabilities::NONE] {
                    let settings = Settings { optimize, readmit, grants, ..Default::default() };
                    let reference = observe(&prepared, ExecutionBackend::Hir, text, settings);
                    assert_eq!(observe(&prepared, ExecutionBackend::Vm, text, settings), reference);
                    assert!(reference.output.is_empty());
                    if grants == allow {
                        assert_eq!(reference.result, Ok(0));
                    } else {
                        let error = reference.result.unwrap_err();
                        assert!(error.message.contains("denied"));
                        assert_eq!(error.start, source.find(marker).unwrap());
                        assert_eq!(reference.consumed, 0);
                        assert!(reference.events.is_empty());
                    }
                }
            }
        }
    }
}

#[test]
fn successful_host_runs_have_exact_work_io_and_zero_reference_execution() {
    for (source, bytes, input_bytes) in [
        (READLINE, b"one\r\ntwo\n".as_slice(), 9),
        (FILES, b"".as_slice(), 16),
    ] {
        let syntax = parser::parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        for optimize in [false, true] {
            let mut baseline = None;
            for backend in [ExecutionBackend::Hir, ExecutionBackend::Vm] {
                let options = RuntimeOptions {
                    optimize,
                    ..Default::default()
                };
                let mut output = Vec::new();
                let (_, execution, numerical) = backend
                    .during(|| {
                        prepared.run_with_host_execution_metrics(
                            &mut Services::default(),
                            &mut io::Cursor::new(bytes),
                            &["--literal".into(), "two words".into()],
                            &mut output,
                            options,
                            true,
                        )
                    })
                    .unwrap();
                let work = numerical.unwrap().work_units;
                let mut profiled_output = Vec::new();
                let (_, resources) = backend
                    .during(|| {
                        prepared.run_with_host_resource_metrics(
                            &mut Services::default(),
                            &mut io::Cursor::new(bytes),
                            &["--literal".into(), "two words".into()],
                            &mut profiled_output,
                            options,
                        )
                    })
                    .unwrap();
                assert_eq!(resources.work_units, work);
                assert_eq!(resources.input_bytes, input_bytes);
                assert_eq!(resources.output_bytes, output.len() as u64);
                assert_eq!(profiled_output, output);
                if backend == ExecutionBackend::Hir {
                    baseline = Some((work, output));
                } else {
                    assert_eq!(Some((work, output)), baseline);
                    assert!(execution.scalar_vm_instructions > 0);
                    assert!(execution.vm_native_host_constructor_calls > 0);
                    assert!(execution.vm_host_leaf_entered > 0);
                    assert_eq!(
                        execution.vm_host_leaf_entered,
                        execution.vm_host_leaf_returned
                    );
                    assert_eq!(execution.hir_dispatches, 0);
                    assert_eq!(execution.hir_fallback_dispatches, 0);
                    assert_eq!(execution.hir_root_action_entries, 0);
                    assert_eq!(execution.vm_unsupported_routes, 0);
                }
            }
        }
    }
}

#[test]
fn generic_host_constructors_do_not_expand_the_legacy_preview_root_domain() {
    let source = "<< io\n<< act\ninc(x:z):z := + x 1z\n!^ =>\n    pending := io.exists \"must-not-check\"\n    unused := act.map &inc (act.pure 1z)\n    ! print \"constructed\"\n";
    let syntax = parser::parse(source).unwrap();
    let prepared = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        for backend in [ExecutionBackend::Preview, ExecutionBackend::Vm] {
            let mut output = Vec::new();
            let (_, metrics, _) = backend
                .during(|| {
                    prepared.run_with_host_execution_metrics(
                        &mut Services::default(),
                        &mut io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..Default::default()
                        },
                        false,
                    )
                })
                .unwrap();
            assert_eq!(output, b"constructed\n");
            if backend == ExecutionBackend::Preview {
                assert!(metrics.hir_root_action_entries > 0);
            } else {
                assert_eq!(metrics.hir_root_action_entries, 0);
                assert_eq!(metrics.hir_dispatches, 0);
                assert_eq!(metrics.hir_fallback_dispatches, 0);
                assert!(metrics.scalar_vm_instructions > 0);
            }
        }
    }
}
