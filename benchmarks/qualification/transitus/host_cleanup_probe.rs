// Standalone host oracle: run with rustc --test against the exact Flux build.
// Registrum opt-in alone does not prove host or cleanup VM execution.
use flux_lang::{
    hir::ExecutionIr, hir_eval, modules, semantic::Mode, CancellationToken, HostCapabilities,
    HostCapability, HostEnvironment, IoLimits, OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::{
    cell::RefCell,
    io::{self, Cursor, Write},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    None,
    Read,
    CleanupWrite,
    CleanupFlush,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Event {
    Open(String),
    Write(Vec<u8>),
    Flush,
}

type Trace = Rc<RefCell<Vec<Event>>>;

struct Input<'a> {
    cut: Cut,
    signal: &'a CancellationToken,
    trace: Trace,
}

impl RuntimeInput for Input<'_> {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.trace.borrow_mut().push(Event::Open(path.to_owned()));
        assert_eq!(path, "use");
        if self.cut == Cut::Read {
            self.signal.cancel();
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(OpenedInput {
            reader: Box::new(Cursor::new(b"payload")),
            byte_len: Some(7),
        })
    }
}

struct Output<'a> {
    cut: Cut,
    signal: &'a CancellationToken,
    trace: Trace,
    bytes: Vec<u8>,
}

impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.trace.borrow_mut().push(Event::Write(bytes.to_vec()));
        self.bytes.extend_from_slice(bytes);
        if self.cut == Cut::CleanupWrite {
            self.signal.cancel();
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.trace.borrow_mut().push(Event::Flush);
        if self.cut == Cut::CleanupFlush {
            self.signal.cancel();
        }
        Ok(())
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Observation {
    result: Result<u8, (usize, String, String)>,
    bytes: Vec<u8>,
    trace: Vec<Event>,
}

#[test]
fn guarded_host_force_and_cleanup_agree_across_existing_routes() {
    let loaded = modules::load("benchmarks/qualification/transitus/host-cleanup.flx").unwrap();
    let prepared = loaded.prepare(Mode::Script).unwrap();
    let remitted = ExecutionIr::admit(prepared.hir()).unwrap();
    let console = HostCapabilities::NONE.with(HostCapability::ConsoleOutput);
    let read = HostCapabilities::NONE.with(HostCapability::FileRead);
    let both = read.with(HostCapability::ConsoleOutput);
    let cleanup = b"cleanup\n".as_slice();
    let open = Event::Open("use".into());
    let cleanup_body = Event::Write(b"cleanup".to_vec());
    let nl = Event::Write(b"\n".to_vec());

    for optimize in [false, true] {
        let run = |admitted, vm, grants, cut, output_cap| {
            let signal = CancellationToken::new();
            let trace = Trace::default();
            let mut input = Input {
                cut,
                signal: &signal,
                trace: trace.clone(),
            };
            let mut stdout = Output {
                cut,
                signal: &signal,
                trace: trace.clone(),
                bytes: Vec::new(),
            };
            let mut stdin = io::empty();
            let host = HostEnvironment {
                files: &mut input,
                stdin: &mut stdin,
                arguments: &[],
                stdout: &mut stdout,
                capabilities: grants,
            };
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let result = IoLimits {
                max_input_bytes: None,
                max_output_bytes: output_cap,
            }
            .during(|| {
                hir_eval::with_registrum(vm, || match (admitted, cut == Cut::None) {
                    (false, true) => prepared.run_in_host(host, options),
                    (false, false) => prepared.run_in_host_cancellation(host, options, &signal),
                    (true, uncancelled) => hir_eval::run_admitted_in_host(
                        remitted,
                        host,
                        options,
                        (!uncancelled).then_some(&signal),
                    ),
                })
            });
            Observation {
                result: result.map(|output| output.status).map_err(|error| {
                    let rendered = loaded.diagnostic(&error);
                    (error.start, error.message, rendered)
                }),
                bytes: stdout.bytes,
                trace: trace.take(),
            }
        };

        // Run the same graph with changing grants. No plan retains an
        // earlier grant, prior failure, successful value or output token.
        for (grants, code, expected, head) in [
            (console, "primary_failed", cleanup, None),
            (both, "", b"cleanup\npayload\n".as_slice(), Some(&open)),
            (read, "cleanup_failed", b"".as_slice(), Some(&open)),
            (HostCapabilities::NONE, "both_failed", b"".as_slice(), None),
            (both, "", b"cleanup\npayload\n".as_slice(), Some(&open)),
        ] {
            let reference = run(false, false, grants, Cut::None, None);
            assert_eq!(reference.bytes, expected);
            assert_eq!(
                reference
                    .trace
                    .iter()
                    .find(|event| matches!(event, Event::Open(_))),
                head
            );
            assert_eq!(
                reference
                    .trace
                    .iter()
                    .filter(|event| *event == &open)
                    .count(),
                usize::from(head.is_some())
            );
            if code.is_empty() {
                assert_eq!(reference.result, Ok(0));
                assert_eq!(
                    reference.trace,
                    [
                        open.clone(),
                        cleanup_body.clone(),
                        nl.clone(),
                        Event::Flush,
                        Event::Write(b"payload".to_vec()),
                        nl.clone(),
                        Event::Flush,
                    ]
                );
            } else {
                let (_, message, rendered) = reference.result.as_ref().unwrap_err();
                assert!(
                    message.starts_with("R0101:") && rendered.contains(code),
                    "{rendered}"
                );
            }
            for admitted in [false, true] {
                assert_eq!(run(admitted, true, grants, Cut::None, None), reference);
                assert_eq!(run(admitted, false, grants, Cut::None, None), reference);
            }
        }

        for (cut, cap, prefix, trace, diagnostic, origin) in [
            (
                Cut::Read,
                None,
                b"".as_slice(),
                vec![open.clone()],
                "execution cancelled",
                "! primary",
            ),
            (
                Cut::CleanupWrite,
                None,
                b"cleanup".as_slice(),
                vec![open.clone(), cleanup_body.clone()],
                "execution cancelled",
                "! cleanup",
            ),
            (
                Cut::CleanupFlush,
                None,
                cleanup,
                vec![open.clone(), cleanup_body.clone(), nl.clone(), Event::Flush],
                "execution cancelled",
                "! cleanup",
            ),
            (
                Cut::None,
                Some(7),
                b"".as_slice(),
                vec![open.clone()],
                "runtime output byte limit exceeded",
                "! cleanup",
            ),
        ] {
            let reference = run(false, false, both, cut, cap);
            assert_eq!(reference.bytes, prefix, "{cut:?}/{cap:?}");
            assert_eq!(reference.trace, trace, "{cut:?}/{cap:?}");
            let (_, message, rendered) = reference.result.as_ref().unwrap_err();
            assert_eq!(message, &format!("R0001: {diagnostic}"));
            assert!(rendered.contains(origin), "{rendered}");
            for admitted in [false, true] {
                assert_eq!(run(admitted, true, both, cut, cap), reference);
                assert_eq!(run(admitted, false, both, cut, cap), reference);
            }
        }
    }
}
