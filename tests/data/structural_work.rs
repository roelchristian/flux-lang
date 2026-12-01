//! Variable-width data consumes deterministic logical work, independent of
//! host hash probing, sorting internals or the representation selected.
use super::{
    script::Script,
    specialised_arrays::{equivalent, equivalent_policies, Outcome},
};

#[test]
fn text_equality_and_unicode_conversion_spend_bytes_not_only_calls() {
    let input = "A".repeat(65_536);
    let source = format!(
        "<< \"str\"\na := \"{input}\"\nb := \"{input}\"\n!^ =>\n    ! print \"entered\"\n    ! print (== a b)\n    ! print # (str.lower a)\n"
    );
    equivalent_policies(
        &source,
        &[
            (Outcome::Ok("entered\n1b\n65536\n"), &[]),
            (
                Outcome::fault(
                    "entered\n",
                    &["R0001", "execution limit exhausted", "== a b"],
                ),
                &[("FLUX_MAX_WORK", "256")],
            ),
        ],
    );
    equivalent(
        &source,
        Outcome::Fault {
            stdout: "entered\n1b\n",
            diagnostic: &["R0001", "execution limit exhausted", "str.lower a"],
        },
        &[("FLUX_MAX_WORK", "1700")],
    );
}

#[test]
fn dictionary_key_probes_have_equal_logical_cost_in_both_modes() {
    let side = |reverse: bool| -> String {
        let entries = (0..30).map(|i| {
            if reverse {
                let i = 29 - i;
                format!(".{{unit := \"u\", key := {i}z}} : {i}z, ")
            } else {
                format!(".{{key := {i}z, unit := \"u\"}} : {i}z, ")
            }
        });
        entries.collect()
    };
    let source = format!(
        "a := #{{{}}}\nb := #{{{}}}\n!^ =>\n    ! print \"before\"\n    ! print (== a b)\n",
        side(false),
        side(true)
    );
    let script = Script::new("flux-metered-record-keys", "keys.flx", &source);
    let phases = |generic| -> usize {
        let mut command = script.command(Some("phases"));
        crate::support::configure_execution(
            &mut command,
            generic,
            &[("FLUX_MACHINA_METRICS", "1")],
        );
        let report = command.output().unwrap();
        assert!(
            report.status.success(),
            "{}",
            String::from_utf8_lossy(&report.stderr)
        );
        assert_eq!(report.stdout, b"before\n1b\n");
        String::from_utf8(report.stderr)
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("work_units\t"))
            .unwrap()
            .parse()
            .unwrap()
    };
    let work = phases(false);
    assert_eq!(work, phases(true));
    assert!(work > 1500, "metered work only {work}");
    equivalent(
        &source,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "execution limit exhausted", "== a b"],
        },
        &[("FLUX_MAX_WORK", "1500")],
    );
}

#[test]
fn sort_preflight_occurs_after_checked_callback_evaluation() {
    let sorted = r#"
key(x:z):z := x
!^ =>
    ! print "entered"
    ! print # (>: &key (.. 1z 128z))
"#;
    equivalent(sorted, Outcome::Ok("entered\n128\n"), &[]);
    equivalent(
        sorted,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["R0001", "execution limit exhausted", ">: &key"],
        },
        &[("FLUX_MAX_WORK", "650")],
    );
    let failed = sorted.replace(":= x", ":= // 1z (- x 1z)");
    equivalent(
        &failed,
        Outcome::Fault {
            stdout: "entered\n",
            diagnostic: &["R0001", "division by zero", "// 1z"],
        },
        &[("FLUX_MAX_WORK", "650")],
    );
}

#[test]
fn wide_comparisons_have_a_borrowed_width_cost_before_ratio_work() {
    let wide = "9".repeat(10_000);
    let source = format!(
        "a := {wide}z\n!^ =>\n    ! print \"before\"\n    ! print (< a a)\n    ! print (== a a)\n"
    );
    equivalent_policies(
        &source,
        &[
            (Outcome::Ok("before\n0b\n1b\n"), &[]),
            (
                Outcome::fault("before\n", &["R0001", "execution limit exhausted", "< a a"]),
                &[("FLUX_MAX_WORK", "64")],
            ),
        ],
    );
    equivalent(
        &source,
        Outcome::Fault {
            stdout: "before\n0b\n",
            diagnostic: &["R0001", "execution limit exhausted", "== a a"],
        },
        &[("FLUX_MAX_WORK", "250")],
    );
}
