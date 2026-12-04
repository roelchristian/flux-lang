//! Public CLI-to-embedding policy contracts missing from ordinary semantics.
use crate::support::semantic::{equivalent_cli_with_input, Outcome, Policy};

#[test]
fn console_input_byte_budget_keeps_zero_and_exact_eof_boundaries_across_routes() {
    equivalent_cli_with_input(
        "<< io\n!^ =>\n    line := ^? ! io.readln\n    ! print line\n",
        b"a\n",
        &[
            (Outcome::Ok("?1 a\n"), &[("FLUX_MAX_INPUT_BYTES", "2")]),
            (
                Outcome::fault("", &["R0001", "input byte limit"]),
                &[("FLUX_MAX_INPUT_BYTES", "0")],
            ),
        ],
    );
}

#[test]
fn console_output_byte_budget_preserves_exact_prefix_and_zero_boundary_across_routes() {
    equivalent_cli_with_input(
        "!^ =>\n    ! print \"abc\"\n",
        b"",
        &[
            (Outcome::Ok("abc\n"), &[("FLUX_MAX_OUTPUT_BYTES", "4")]),
            (
                Outcome::fault("", &["R0001", "output byte limit"]),
                &[("FLUX_MAX_OUTPUT_BYTES", "0")],
            ),
            (
                // Publication is atomic for the complete line, including LF.
                Outcome::fault("", &["R0001", "output byte limit"]),
                &[("FLUX_MAX_OUTPUT_BYTES", "3")],
            ),
        ],
    );
    // A previously completed effect survives when the next whole line cannot
    // be admitted; no bytes from that second line reach the host.
    equivalent_cli_with_input(
        "!^ =>\n    ! print \"a\"\n    ! print \"bc\"\n",
        b"",
        &[(
            Outcome::fault("a\n", &["R0001", "output byte limit"]),
            &[("FLUX_MAX_OUTPUT_BYTES", "2")],
        )],
    );
}

#[test]
fn semantic_policy_rejects_unknown_invalid_and_overflowing_settings() {
    for limits in [
        &[("FLUX_MAX_UNKNOWN", "1")][..],
        &[("FLUX_OPTIMIZE", "perhaps")],
        &[("FLUX_MAX_FRAMES", "0")],
        &[("FLUX_MAX_WORK", "0")],
        &[("FLUX_MAX_DEPTH", "65536")],
        &[("FLUX_MAX_INPUT_BYTES", "-1")],
        &[("FLUX_MAX_OUTPUT_BYTES", "18446744073709551616")],
    ] {
        assert!(Policy::from_limits(true, limits).is_err(), "{limits:?}");
    }
}

#[test]
fn semantic_policy_uses_the_last_setting_and_preserves_explicit_optimizer_selection() {
    let policy = Policy::from_limits(
        false,
        &[
            ("FLUX_MAX_WORK", "not a number"),
            ("FLUX_MAX_WORK", "7"),
            ("FLUX_MAX_FRAMES", "0"),
            ("FLUX_MAX_FRAMES", "9"),
            ("FLUX_OPTIMIZE", "1"),
        ],
    )
    .unwrap();
    assert_eq!(policy.options.resources.max_work, 7);
    assert_eq!(policy.frames.get(), 9);
    assert!(policy.options.optimize);
}
