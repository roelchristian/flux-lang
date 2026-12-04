use super::specialised_arrays::{equivalent_canonical as equivalent, Outcome};

#[test]
fn matrix_power_agrees_with_written_ascending_order_contractions() {
    equivalent(
        include_str!("../../tests/fixtures/numerical/ordered-power.flx"),
        Outcome::Ok("ok ((1b, [2.00 0.000 1.0 1], 1b), (1b, 0), (1b, 1b, 1b))\n"),
        &[],
    );
}

#[test]
fn matrix_power_preserves_shape_and_distinguishes_typed_and_fatal_failures() {
    equivalent(
        r#"
<< lin
wide := form [2n 2n] [1e308r 1e308r 0r 1e308r]
bad := form [2n] [0r 1r]
!^ =>
    ! print (lin.pow wide 2n, lin.pow bad 0n)
"#,
        Outcome::Ok("(err nonfinite, err badshape)\n"),
        &[],
    );
    equivalent(
        r#"
<< lin
a := form [2n 2n] [8z 0z 0z 1z]
!^ =>
    ! print "before"
    ! print lin.pow a 2n
"#,
        Outcome::fault("before\n", &["R0001:", "exact numeric resource bit limit"]),
        &[("FLUX_MAX_EXACT_BITS", "6")],
    );
}

#[test]
fn matrix_power_uses_checked_exact_widening_and_preserves_empty_square() {
    equivalent(
        r#"
<< lin
a := form [2n 2n] [1267650600228229401496703205376z 0z 0z 1z]
emptyz: [z] := []
emptyr: [r] := []
ze := form [0n 0n] emptyz
re := form [0n 0n] emptyr
proved := ^ =>
    b := ^? lin.pow a 2n
    ze0 := ^? lin.pow ze 0n
    ze7 := ^? lin.pow ze 7n
    re0 := ^? lin.pow re 0n
    re7 := ^? lin.pow re 7n
    (= (?! (.: [1n 1n] b)) 1606938044258990275541962092341162602522202993782792835301376z,
     == (dim ze0) (dim ze7), == (dim re0) [0n 0n], == (dim re7) [0n 0n])

!^ =>
    ! print proved
"#,
        Outcome::Ok("ok (1b, 1b, 1b, 1b)\n"),
        &[],
    );
}

#[test]
fn cancellation_between_host_output_and_power_stays_fatal() {
    use flux_lang::{
        parser, semantic::prepare, semantic::Mode, CancellationToken, FsInput, RuntimeOptions,
    };
    use std::io::{self, Write};

    struct Cancel {
        bytes: Vec<u8>,
        token: CancellationToken,
    }
    impl Write for Cancel {
        fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(chunk);
            // Trigger only after the entire marker has been emitted.
            if self.bytes.ends_with(b"before\n") {
                self.token.cancel();
            }
            Ok(chunk.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let source = r#"
<< lin
a := :r lin.eye 4n
!^ =>
    ! print "before"
    ! print lin.pow a 9n
    ! print "after"
"#;
    let syntax = parser::parse(source).unwrap();
    let program = prepare(&syntax, Mode::Script).unwrap();
    for optimize in [false, true] {
        let token = CancellationToken::new();
        let mut output = Cancel {
            bytes: Vec::new(),
            token: token.clone(),
        };
        let error = program
            .run_with_host_cancellation(
                &mut FsInput,
                &mut io::empty(),
                &[],
                &mut output,
                RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                },
                &token,
            )
            .unwrap_err();
        assert!(error.message.contains("execution cancelled"));
        assert_eq!(output.bytes, b"before\n");
    }
}

#[test]
fn exact_power_checks_its_scratch_before_insufficient_work() {
    let source = r#"
<< lin
a := lin.eye 16n
!^ =>
    ! print "before"
    ! print lin.pow a 2n
"#;
    equivalent(
        source,
        Outcome::fault(
            "before\n",
            &[
                "test.flx:6:",
                "R0001:",
                "tracked runtime memory limit exceeded",
            ],
        ),
        &[("FLUX_MAX_WORK", "400"), ("FLUX_MAX_MEMORY", "18000")],
    );
    equivalent(
        source,
        Outcome::fault(
            "before\n",
            &[
                "test.flx:6:",
                "R0001:",
                "prototype execution limit exhausted",
            ],
        ),
        &[("FLUX_MAX_WORK", "400"), ("FLUX_MAX_MEMORY", "100000")],
    );
}
