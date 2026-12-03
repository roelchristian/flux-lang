//! Exercise an actual ordinary action return through the context plan, not
//! a new evaluator, a mocked continuation, or a VM route counter.
use flux_lang::{
    hir_eval, parser,
    semantic::{prepare, Mode, Prepared},
    CancellationToken, Error, HostCapabilities, HostCapability, HostEnvironment, IoLimits,
    OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::{
    cell::RefCell,
    io::{self, Cursor, Read, Write},
    rc::Rc,
};

const PLAN: &str = r#"<< act
<< io
settle_read(result:s^ioerr):!(()^ioerr) := ? (^+ result) (print "used") (print "cleanup")
plan := act.bind &settle_read (io.read "primary")
"#;
const FORCE: &str = "!^ =>\n    value := ^? ! plan\n    ()\n";

#[derive(Clone, Debug, Eq, PartialEq)]
enum Event {
    Open(String),
    Close,
    Write(Vec<u8>),
    Flush,
}
type Trace = Rc<RefCell<Vec<Event>>>;

#[derive(Clone, Copy, Default)]
enum Cut {
    #[default]
    None,
    Missing,
    Read,
    Write,
}

struct Input<'a> {
    trace: Trace,
    token: &'a CancellationToken,
    cut: Cut,
}

impl RuntimeInput for Input<'_> {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.trace.borrow_mut().push(Event::Open(path.to_owned()));
        if matches!(self.cut, Cut::Missing) {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(OpenedInput {
            reader: Box::new(Reader {
                data: Cursor::new(b"value"),
                trace: self.trace.clone(),
                interrupt: matches!(self.cut, Cut::Read).then(|| self.token.clone()),
            }),
            byte_len: Some(5),
        })
    }
}

struct Reader {
    data: Cursor<&'static [u8]>,
    trace: Trace,
    interrupt: Option<CancellationToken>,
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if let Some(token) = self.interrupt.take() {
            token.cancel();
        }
        self.data.read(out)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.trace.borrow_mut().push(Event::Close);
    }
}

struct Output<'a> {
    trace: Trace,
    token: &'a CancellationToken,
    cut: Cut,
}

impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.trace.borrow_mut().push(Event::Write(bytes.to_vec()));
        if matches!(self.cut, Cut::Write) {
            self.token.cancel();
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.trace.borrow_mut().push(Event::Flush);
        Ok(())
    }
}

fn run(
    prepared: &Prepared<'_>,
    grants: HostCapabilities,
    options: RuntimeOptions,
    cut: Cut,
    output_cap: Option<u64>,
    vm: bool,
) -> (Result<u8, Error>, Vec<Event>) {
    let trace = Trace::default();
    let token = CancellationToken::new();
    let host = HostEnvironment {
        files: &mut Input {
            trace: trace.clone(),
            token: &token,
            cut,
        },
        stdin: &mut io::empty(),
        arguments: &[],
        stdout: &mut Output {
            trace: trace.clone(),
            token: &token,
            cut,
        },
        capabilities: grants,
    };
    let result = IoLimits {
        max_input_bytes: None,
        max_output_bytes: output_cap,
    }
    .during(|| {
        hir_eval::with_registrum(vm, || {
            if matches!(cut, Cut::Read | Cut::Write) {
                prepared.run_in_host_cancellation(host, options, &token)
            } else {
                prepared.run_in_host(host, options)
            }
        })
    });
    (result.map(|output| output.status), trace.take())
}

fn printed(text: &[u8]) -> [Event; 3] {
    [
        Event::Write(text.to_vec()),
        Event::Write(b"\n".to_vec()),
        Event::Flush,
    ]
}

#[test]
fn action_cursor_resumes_each_guarded_leaf_once_with_the_current_host_grants() {
    let idle_source = format!("{PLAN}! =>\n    ()\n");
    let idle = parser::parse(&idle_source).unwrap();
    let idle = prepare(&idle, Mode::Script).unwrap();
    let source = format!("{PLAN}{FORCE}");
    let parsed = parser::parse(&source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let read = HostCapabilities::NONE.with(HostCapability::FileRead);
    let console = HostCapabilities::NONE.with(HostCapability::ConsoleOutput);
    let both = read.with(HostCapability::ConsoleOutput);
    let open = Event::Open("primary".into());
    let used = || {
        [open.clone(), Event::Close]
            .into_iter()
            .chain(printed(b"used"))
            .collect::<Vec<_>>()
    };
    let recovered = || {
        [open.clone()]
            .into_iter()
            .chain(printed(b"cleanup"))
            .collect::<Vec<_>>()
    };
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        for vm in [false, true] {
            assert_eq!(
                run(&idle, both, options, Cut::None, None, vm),
                (Ok(0), vec![])
            );
            assert_eq!(
                run(&prepared, both, options, Cut::None, None, vm),
                (Ok(0), used())
            );
            assert_eq!(
                run(&prepared, both, options, Cut::Missing, None, vm),
                (Ok(0), recovered())
            );
            assert_eq!(
                run(&prepared, console, options, Cut::None, None, vm),
                (Ok(0), printed(b"cleanup").to_vec())
            );
            let (denied, trace) = run(&prepared, read, options, Cut::None, None, vm);
            assert_eq!(trace, [open.clone(), Event::Close]);
            let denied = denied.unwrap_err();
            assert!(denied.message.starts_with("R0101:"), "{denied:?}");
            assert!(denied.message.contains("stdout"), "{denied:?}");
            // Neither failure nor grants from the prior run may be cached.
            assert_eq!(
                run(&prepared, both, options, Cut::None, None, vm),
                (Ok(0), used())
            );
        }
    }
}

#[test]
fn action_cursor_never_resumes_after_a_fatal_leaf_but_releases_host_input() {
    let source = format!("{PLAN}{FORCE}");
    let parsed = parser::parse(&source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    let both = HostCapabilities::NONE
        .with(HostCapability::FileRead)
        .with(HostCapability::ConsoleOutput);
    let open = Event::Open("primary".into());
    for optimize in [false, true] {
        let options = RuntimeOptions {
            optimize,
            ..RuntimeOptions::default()
        };
        for (cut, cap, message, expected) in [
            (
                Cut::Read,
                None,
                "R0001: execution cancelled",
                vec![open.clone(), Event::Close],
            ),
            (
                Cut::Write,
                None,
                "R0001: execution cancelled",
                vec![open.clone(), Event::Close, Event::Write(b"used".to_vec())],
            ),
            (
                Cut::None,
                Some(4),
                "R0001: runtime output byte limit exceeded",
                vec![open.clone(), Event::Close],
            ),
        ] {
            let reference = run(&prepared, both, options, cut, cap, false);
            let candidate = run(&prepared, both, options, cut, cap, true);
            assert_eq!(candidate, reference);
            assert_eq!(candidate.1, expected);
            let error = candidate.0.unwrap_err();
            assert_eq!(error.message, message);
            assert_eq!(error.start, source.find("! plan").unwrap());
        }
    }
}
