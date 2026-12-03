use flux_lang::{
    hir_eval::with_registrum,
    parser,
    semantic::{prepare, Mode},
    CancellationToken, HostCapabilities, HostCapability, HostEnvironment, OpenedInput,
    RuntimeInput, RuntimeOptions,
};
use std::io::{self, Cursor};

const SUSPENSIONS: &str = r#"<< io
read(path:s) := ! =>
    ! io.read path
first := read "first"
second := read "second"
"#;

const REPLAY: &str = r#"!^ =>
    a := ^? ! first
    b := ^? ! second
    c := ^? ! first
    ! print (a,b,c)
"#;

const RECOVER: &str = r#"!^ =>
    ! print "before"
    a := ^= (! first) =>
        _ : "recovered"
    ! print a
    b := ^? ! second
    ! print b
"#;

#[derive(Default)]
struct Inputs {
    opens: Vec<String>,
    interrupt: Option<CancellationToken>,
}

impl RuntimeInput for Inputs {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        self.opens.push(path.to_owned());
        if let Some(token) = &self.interrupt {
            token.cancel();
            return Err(io::ErrorKind::NotFound.into());
        }
        let bytes = path.as_bytes().to_vec();
        let length = bytes.len() as u64;
        Ok(OpenedInput {
            reader: Box::new(Cursor::new(bytes)),
            byte_len: Some(length),
        })
    }
}

#[test]
fn continuatio_suspend_deny_and_replay_use_only_the_current_host_grant() {
    let source = |entry| format!("{SUSPENSIONS}{entry}");
    let passive = parser::parse(&source("! =>\n    ()\n")).unwrap();
    let active = parser::parse(&source(REPLAY)).unwrap();
    let passive = prepare(&passive, Mode::Script).unwrap();
    let active = prepare(&active, Mode::Script).unwrap();

    for optimize in [false, true] {
        for vm in [false, true] {
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let mut input = Inputs::default();
            let mut stdout = Vec::new();

            with_registrum(vm, || {
                macro_rules! host {
                    ($grant:expr) => {
                        HostEnvironment {
                            files: &mut input,
                            stdin: &mut io::empty(),
                            arguments: &[],
                            stdout: &mut stdout,
                            capabilities: $grant,
                        }
                    };
                }
                passive
                    .run_in_host(host!(HostCapabilities::NONE), options)
                    .unwrap();
                let denied = active
                    .run_in_host(host!(HostCapabilities::NONE), options)
                    .unwrap_err();
                assert!(denied.message.contains("denied first"), "{denied:?}");
                assert!(input.opens.is_empty());
                assert!(stdout.is_empty());

                let grants = HostCapabilities::NONE
                    .with(HostCapability::FileRead)
                    .with(HostCapability::ConsoleOutput);
                active.run_in_host(host!(grants), options).unwrap();
                assert_eq!(input.opens, ["first", "second", "first"]);
                assert_eq!(stdout, b"(first, second, first)\n");
            });
        }
    }
}

#[test]
fn continuatio_cancellation_during_forced_read_never_recovers_or_replays() {
    let source = format!("{SUSPENSIONS}{RECOVER}");
    let parsed = parser::parse(&source).unwrap();
    let prepared = prepare(&parsed, Mode::Script).unwrap();
    for optimize in [false, true] {
        for vm in [false, true] {
            let signal = CancellationToken::new();
            let mut input = Inputs {
                interrupt: Some(signal.clone()),
                ..Inputs::default()
            };
            let mut stdout = Vec::new();
            let options = RuntimeOptions {
                optimize,
                ..RuntimeOptions::default()
            };
            let result = with_registrum(vm, || {
                prepared.run_with_host_cancellation(
                    &mut input,
                    &mut io::empty(),
                    &[],
                    &mut stdout,
                    options,
                    &signal,
                )
            });
            let error = result.unwrap_err();
            assert_eq!(error.message, "R0001: execution cancelled");
            assert_eq!(error.start, source.find("! io.read").unwrap());
            assert_eq!(input.opens, ["first"]);
            assert_eq!(stdout, b"before\n");
        }
    }
}

#[test]
fn continuatio_positive_routes_run_actual_fold_and_selected_arm_bodies() {
    let cases = [
        (
            include_str!("../../benchmarks/continuatio/fold.flx"),
            b"(123456, 77)\n".as_slice(),
            [12, 6, 0, 0],
        ),
        (
            include_str!("../../benchmarks/continuatio/match_scalar.flx"),
            b"(7, 10, 18)\n".as_slice(),
            [0, 0, 3, 0],
        ),
        (
            include_str!("../../benchmarks/continuatio/boundaries.flx"),
            b"(ok 20, ok 11)\n".as_slice(),
            [0, 0, 0, 1],
        ),
    ];
    for (source, stdout, expected_counts) in cases {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        for optimize in [false, true] {
            let [reference, candidate] = [false, true].map(|vm| {
                let mut output = Vec::new();
                let (status, events, costs) = with_registrum(vm, || {
                    prepared.run_with_host_execution_metrics(
                        &mut Inputs::default(),
                        &mut io::empty(),
                        &[],
                        &mut output,
                        RuntimeOptions {
                            optimize,
                            ..RuntimeOptions::default()
                        },
                        true,
                    )
                })
                .unwrap();
                assert_eq!(status.status, 0);
                assert_eq!(output, stdout);
                let counts = [
                    events.vm_fold_callback_resumes,
                    events.vm_fold_callback_vm_returns,
                    events.vm_match_selected,
                    events.vm_recover_selected,
                ];
                assert_eq!(counts, if vm { expected_counts } else { [0; 4] });
                costs.unwrap().work_units
            });
            assert_eq!(candidate, reference);
        }
    }
}

#[test]
fn continuatio_fold_keeps_prepared_frames_live_across_callback_tail_transfers() {
    for (source, cap, authored_call) in [
        (
            include_str!("../../benchmarks/continuatio/fold_tail_root.flx"),
            4,
            "next (+ acc x)",
        ),
        (
            include_str!("../../benchmarks/continuatio/fold_tail_captured.flx"),
            6,
            "next (+ shifted x)",
        ),
    ] {
        let parsed = parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        for vm in [false, true] {
            let mut output = Vec::new();
            let error = flux_lang::FrameLimit::new(cap)
                .unwrap()
                .during(|| {
                    with_registrum(vm, || {
                        prepared.run_with_host_options(
                            &mut Inputs::default(),
                            &mut io::empty(),
                            &[],
                            &mut output,
                            RuntimeOptions {
                                optimize: false,
                                ..RuntimeOptions::default()
                            },
                        )
                    })
                })
                .unwrap_err();
            assert_eq!(output, b"before\n");
            assert_eq!(error.start, source.find(authored_call).unwrap());
            assert!(error.message.contains("live lexical frame limit"));
        }
    }
}
