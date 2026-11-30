use flux_lang::{
    parser,
    semantic::{prepare, Mode, Policy, Prepared},
    CancellationToken, OpenedInput, RuntimeInput, RuntimeOptions,
};
use std::io;

#[derive(Default)]
struct Clock {
    wall_calls: u8,
    monotonic_calls: u8,
    deny_wall: bool,
    negative_tick: bool,
}

impl RuntimeInput for Clock {
    fn open(&mut self, _: &str) -> io::Result<OpenedInput> {
        panic!("clock operations must not open files")
    }

    fn wall_clock_ns(&mut self) -> io::Result<i128> {
        self.wall_calls += 1;
        if self.deny_wall {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(-10_000 + i128::from(self.wall_calls))
        }
    }

    fn monotonic_clock_ns(&mut self) -> io::Result<i128> {
        self.monotonic_calls += 1;
        Ok(if self.negative_tick {
            -1
        } else {
            100 * i128::from(self.monotonic_calls)
        })
    }
}

fn checked(program: &parser::Program) -> Prepared<'_> {
    prepare(program, Mode::Script, Policy::TypedOnly).unwrap()
}

#[test]
fn clock_constructs_without_observing_and_replays_on_each_force() {
    let mut host = Clock::default();
    let mut output = Vec::new();
    checked(
        &parser::parse(
            r#"
<< "clock"
wall := clock.now
tick := clock.monotonic
!^ =>
    ! print "constructed"
"#,
        )
        .unwrap(),
    )
    .run_with_io(&mut host, &mut output)
    .unwrap();
    assert_eq!(output, b"constructed\n");
    assert_eq!((host.wall_calls, host.monotonic_calls), (0, 0));

    output.clear();
    checked(
        &parser::parse(
            r#"
<< "clock"
wall : !(z^ioerr) := clock.now
tick : !(n^ioerr) := clock.monotonic
!^ =>
    a := ^? ! wall
    b := ^? ! tick
    c := ^? ! wall
    d := ^? ! tick
    ! print (a,b,c,d)
"#,
        )
        .unwrap(),
    )
    .run_with_io(&mut host, &mut output)
    .unwrap();
    assert_eq!(output, b"(-9999, 100, -9998, 200)\n");
    assert_eq!((host.wall_calls, host.monotonic_calls), (2, 2));
}

#[test]
fn clock_denial_and_invalid_host_tick_are_typed_failures() {
    let mut host = Clock {
        deny_wall: true,
        negative_tick: true,
        ..Clock::default()
    };
    let mut output = Vec::new();
    checked(
        &parser::parse(
            r#"
<< "clock"
!^ =>
    wall := ! clock.now
    tick := ! clock.monotonic
    ! print (wall,tick)
"#,
        )
        .unwrap(),
    )
    .run_with_io(&mut host, &mut output)
    .unwrap();
    assert_eq!(
        output,
        b"(err denied clock.now, err readerr clock.monotonic)\n"
    );
    assert_eq!((host.wall_calls, host.monotonic_calls), (1, 1));
}

#[test]
fn fatal_cancellation_does_not_observe_the_clock() {
    let mut host = Clock::default();
    let mut output = Vec::new();
    let token = CancellationToken::new();
    token.cancel();
    let err = checked(
        &parser::parse(
            r#"
<< "clock"
!^ =>
    ! print (^? ! clock.now)
"#,
        )
        .unwrap(),
    )
    .run_with_host_cancellation(
        &mut host,
        &mut io::empty(),
        &[],
        &mut output,
        RuntimeOptions::default(),
        &token,
    )
    .unwrap_err();
    assert!(err.message.contains("cancel"), "{err}");
    assert_eq!((host.wall_calls, host.monotonic_calls), (0, 0));
    assert!(output.is_empty());
}

#[test]
fn explicit_clock_authority_denies_before_calling_provider() {
    use flux_lang::{HostCapabilities, HostCapability, HostEnvironment};
    let program = parser::parse(
        r#"
<< "clock"
wall := clock.now
tick := clock.monotonic
!^ =>
    wall_result := ! wall
    tick_result := ! tick
    ! print (wall_result,tick_result)
"#,
    )
    .unwrap();
    let prepared = checked(&program);
    let output_only = HostCapabilities::NONE.with(HostCapability::ConsoleOutput);
    let mut host = Clock::default();
    for (capabilities, expected, call_count) in [
        (
            output_only,
            "(err denied clock.now, err denied clock.monotonic)\n",
            0,
        ),
        (
            output_only.with(HostCapability::Clock),
            "(ok -9999, ok 100)\n",
            1,
        ),
    ] {
        let mut output = Vec::new();
        prepared
            .run_in_host(
                HostEnvironment {
                    files: &mut host,
                    stdin: &mut io::empty(),
                    arguments: &[],
                    stdout: &mut output,
                    capabilities,
                },
                RuntimeOptions::default(),
            )
            .unwrap();
        assert_eq!(output, expected.as_bytes());
        assert_eq!(
            (host.wall_calls, host.monotonic_calls),
            (call_count, call_count)
        );
    }
}

#[test]
fn exact_observation_over_budget_is_not_a_recoverable_clock_failure() {
    let program = parser::parse(
        r#"
<< "clock"
!^ =>
    result := ! clock.now
    ! print result
"#,
    )
    .unwrap();
    let prepared = checked(&program);
    let mut host = Clock::default();
    let mut output = Vec::new();
    let options = RuntimeOptions {
        resources: flux_lang::ResourcePolicy {
            max_exact_bits: 8,
            ..RuntimeOptions::default().resources
        },
        ..RuntimeOptions::default()
    };
    let err = prepared
        .run_with_host_options(&mut host, &mut io::empty(), &[], &mut output, options)
        .unwrap_err();
    assert!(err.message.contains("exact"), "{err}");
    assert_eq!(host.wall_calls, 1);
    assert!(output.is_empty());
}
