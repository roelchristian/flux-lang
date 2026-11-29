use flux_lang::{
    parser,
    semantic::{prepare, Mode, Policy},
    OpenedInput, RuntimeInput,
};
use std::io::{self, Cursor, Write};

struct Input {
    payload: Vec<u8>,
    paths: Vec<String>,
}
impl RuntimeInput for Input {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.paths.push(path.to_owned());
        Ok(OpenedInput {
            reader: Box::new(Cursor::new(self.payload.clone())),
            byte_len: None,
        })
    }
}

#[test]
fn typed_runtime_injects_input_and_preserves_completed_output_on_failure() {
    let source = r#"
<< "io"
err ::
    | finish
    | operational ioerr
unused := io.read "must-not-read"
! =>
    result:()^err := (^ =>
        value := (^= ! io.read "virtual/input" =>
            e : ^: operational e
        )
        (^= ! io.print value =>
            e : ^: operational e
        )
        ^: finish
    )
    result
"#;
    let program = parser::parse(source).unwrap();
    let prepared = prepare(&program, Mode::Script, Policy::TypedOnly).unwrap();
    let mut input = Input {
        payload: b"hello".to_vec(),
        paths: Vec::new(),
    };
    let mut output = Vec::new();
    let failure = prepared
        .run_with_io(&mut input, &mut output)
        .expect_err("execution should fail");
    assert_eq!(input.paths, ["virtual/input"]);
    assert_eq!(output, b"hello\n");
    assert!(failure.message.contains("R0101") && failure.message.contains("finish"));
}

struct ClosedOutput;
impl Write for ClosedOutput {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "output stream closed",
        ))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn output_sink_failure_is_a_typed_io_error() {
    let typed = r#"
<< "io"
err ::
    | sink s
! =>
    (^ =>
        (^= ! io.print "sent" =>
            writeerr path : ^: sink path
            e : ^: sink "unexpected"
        )
        ()
    )
"#;
    let program = parser::parse(typed).unwrap();
    let prepared = prepare(&program, Mode::Script, Policy::TypedOnly).unwrap();
    let error = prepared
        .run_with_output(&mut ClosedOutput)
        .expect_err("execution should fail");
    assert!(error.message.contains("sink stdout"), "{}", error.message);
}

fn checked_host_run(
    source: &str,
    input: &mut dyn RuntimeInput,
    stdin: &mut dyn io::BufRead,
    sink: &mut dyn Write,
    optimize: bool,
    strict: bool,
) -> Result<flux_lang::eval::Output, flux_lang::Error> {
    let program = parser::parse(source).unwrap();
    let prepared = prepare(&program, Mode::Script, Policy::TypedOnly).unwrap();
    let options = flux_lang::RuntimeOptions {
        optimize,
        ..Default::default()
    };
    if strict {
        flux_lang::hir_eval::run_with_host_options(
            prepared.hir().unwrap(),
            input,
            stdin,
            &[],
            sink,
            options,
        )
    } else {
        prepared.run_with_host_options(input, stdin, &[], sink, options)
    }
}

#[test]
fn repeated_text_actions_share_one_input_budget_at_the_exact_eof() {
    use flux_lang::IoLimits;
    let source = r#"
<< "io"
never := io.read "untouched"
read := io.read "sample"
!^ =>
    first := ^? ! read
    ! print first
    second := (^= ! read =>
        _ : "caught"
    )
    ! print second
"#;
    for optimize in [false, true] {
        for strict in [false, true] {
            for cap in [5, 6] {
                let mut input = Input {
                    payload: b"abc".to_vec(),
                    paths: Vec::new(),
                };
                let mut sink = Vec::new();
                let out = IoLimits {
                    max_input_bytes: Some(cap),
                    max_output_bytes: None,
                }
                .during(|| {
                    checked_host_run(
                        source,
                        &mut input,
                        &mut io::empty(),
                        &mut sink,
                        optimize,
                        strict,
                    )
                });
                assert_eq!(input.paths, ["sample", "sample"]);
                if cap == 6 {
                    out.unwrap();
                    assert_eq!(sink, b"abc\nabc\n");
                } else {
                    assert_eq!(sink, b"abc\n");
                    assert_eq!(
                        out.unwrap_err().message,
                        "R0001: runtime input byte limit exceeded"
                    );
                }
            }
        }
    }
}

#[test]
fn stdin_counts_lines_and_malformed_bytes_without_consuming_overflow() {
    use flux_lang::IoLimits;
    let source = r#"
<< "io"
!^ =>
    value := (^= ! io.readln =>
        encoding _ : ?1 "caught"
        _ : ?0
    )
    ! print value
    second := ^? ! io.readln
    ! print second
"#;
    for optimize in [false, true] {
        for strict in [false, true] {
            // Invalid UTF-8 is typed, but the rejected line's original bytes,
            // including CRLF, still consume the entire allowance.
            let mut stdin = Cursor::new([0xff, b'\r', b'\n', b'z', b'\n']);
            let mut sink = Vec::new();
            let error = IoLimits {
                max_input_bytes: Some(3),
                max_output_bytes: None,
            }
            .during(|| {
                checked_host_run(
                    source,
                    &mut flux_lang::FsInput,
                    &mut stdin,
                    &mut sink,
                    optimize,
                    strict,
                )
            })
            .unwrap_err();
            assert_eq!(sink, b"?1 caught\n");
            assert_eq!(stdin.position(), 3);
            assert_eq!(error.message, "R0001: runtime input byte limit exceeded");
        }
    }
}

#[test]
fn an_injected_reader_can_reenter_without_inheriting_the_outer_allowance() {
    use flux_lang::IoLimits;
    use std::io::Read;
    struct Reenter {
        reader: Cursor<Vec<u8>>,
        first: bool,
    }
    impl Read for Reenter {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if std::mem::take(&mut self.first) {
                let mut nested = Input {
                    payload: b"inner action".to_vec(),
                    paths: Vec::new(),
                };
                let mut output = Vec::new();
                checked_host_run(
                    "<< \"io\"\n!^ =>\n    ! print (^? ! io.read \"inner\")\n",
                    &mut nested,
                    &mut io::empty(),
                    &mut output,
                    true,
                    false,
                )
                .unwrap();
                assert_eq!(nested.paths, ["inner"]);
                assert_eq!(output, b"inner action\n");
            }
            self.reader.read(out)
        }
    }
    struct Outer;
    impl RuntimeInput for Outer {
        fn open(&mut self, _: &str) -> io::Result<OpenedInput> {
            Ok(OpenedInput {
                reader: Box::new(Reenter {
                    reader: Cursor::new(b"abc".to_vec()),
                    first: true,
                }),
                byte_len: Some(1), // intentionally not a trustworthy meter
            })
        }
    }
    let mut output = Vec::new();
    IoLimits {
        max_input_bytes: Some(3),
        max_output_bytes: None,
    }
    .during(|| {
        checked_host_run(
            "<< \"io\"\n!^ =>\n    ! print (^? ! io.read \"outer\")\n",
            &mut Outer,
            &mut io::empty(),
            &mut output,
            true,
            false,
        )
    })
    .unwrap();
    assert_eq!(output, b"abc\n");
}

#[test]
fn pure_csv_codecs_do_not_access_host_or_debit_io_budgets() {
    use flux_lang::IoLimits;
    let source = r#"
<< "csv"

obs ::
    value : q
decoded : #obs^csverr := csv.decode "value\n17/6\n"
roundtrip : s^csverr := ^ =>
    rows := ^? decoded
    ^? csv.encode rows
!^ =>
    wire := ^? roundtrip
    asserted := ? (== wire "value\r\n17/6\r\n") 1q (/ 1q 0q)
    ()
"#;

    for optimize in [false, true] {
        for strict in [false, true] {
            let mut input = Input {
                payload: b"must not be read".to_vec(),
                paths: Vec::new(),
            };
            let mut sink = Vec::new();
            IoLimits {
                max_input_bytes: Some(0),
                max_output_bytes: Some(0),
            }
            .during(|| {
                checked_host_run(
                    source,
                    &mut input,
                    &mut io::empty(),
                    &mut sink,
                    optimize,
                    strict,
                )
            })
            .unwrap();
            assert!(input.paths.is_empty());
            assert!(sink.is_empty());
        }
    }
}
