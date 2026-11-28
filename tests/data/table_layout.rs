use super::specialised_arrays::{equivalent, Outcome};

#[test]
fn column_projection_and_chained_selection_preserve_exact_values() {
    equivalent(
        r#"
t := #: .{
    code := ["aa" "bb" "cc" "dd"];
    price := [12.340d -2.0d 0.000d 7.10d];
};
g := ?: [1b 0b 1b 1b] t;
r := rev g;
s := sect 2n 2n r;
!^{
    ! print (# t, .price t, .code s, .price s);
    ! print :# s;
};
"#,
        Outcome::Ok(concat!(
            "(4, [12.340 -2.0 0.000 7.10], [cc aa], [0.000 12.340])\n",
            "[{code := cc; price := 0.000} {code := aa; price := 12.340}]\n",
        )),
        &[],
    );
}

#[test]
fn zero_column_tables_keep_height_and_positional_tables_keep_order() {
    equivalent(
        r#"
zero := #[ .{} .{} .{} ];
filtered := ?: [0b 1b 1b] zero;
s := sect 2n 1n filtered;
p := #[ (10z,"aa") (20z,"bb") ];
!^{
    ! print (# zero, # filtered, # s, :# s);
    ! print (.1 (rev p), :# (rev p));
};
"#,
        Outcome::Ok("(3, 2, 1, [{}])\n([20 10], [(20, bb) (10, aa)])\n"),
        &[],
    );
}

#[test]
fn row_order_is_not_erased_by_transposition_eligibility() {
    equivalent(
        r#"
mixed := #[ .{ b := 2z; a := 1z; } .{ a := 3z; b := 4z; } ];
!^{
    ! print mixed;
    ! print :# mixed;
    ! print .a mixed;
};
"#,
        Outcome::Ok(concat!(
            "#[{b := 2; a := 1} {b := 4; a := 3}]\n",
            "[{b := 2; a := 1} {a := 3; b := 4}]\n",
            "[1 3]\n",
        )),
        &[],
    );
}

#[test]
fn column_length_and_selection_errors_match_the_reference() {
    equivalent(
        r#"!^{ ! print #: .{ a := [1z 2z]; b := [3z]; }; };"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["record columns have unequal lengths"],
        },
        &[],
    );
    equivalent(
        r#"
tab := #: .{ val := [1z 2z]; };
!^{ ! print "before"; ! print ?: [1b] tab; };
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["mask length differs from collection length"],
        },
        &[],
    );
}

#[test]
fn live_row_backings_are_charged_once_per_allocation() {
    use super::script::Script;
    use crate::support::configure_execution;

    fn program(second: &str) -> String {
        format!(
            r#"
seed := .{{ b := 2z; a := 1z; }}
other := .{{ a := 3z; b := 4z; }}
idx := .. 1z 800z
pick(n:z) := ? (= (% n 2z) 0z) seed other
rows := @: &pick idx
mixed := #: rows
mask := > idx 0z
!^ =>
    a := ?: mask mixed
    ! print "between"
    b := {second}
    ! print (+ (# a) (# b))
"#,
        )
    }
    let alias = Script::new("flux-row-backing-aliased", "test.flx", &program("a"));
    let fresh = Script::new(
        "flux-row-backing-fresh",
        "test.flx",
        &program("?: mask mixed"),
    );
    for reference in [false, true] {
        let measure = |fixture: &Script| {
            let mut command = fixture.command(Some("phases"));
            configure_execution(&mut command, reference, &[("FLUX_MACHINA_METRICS", "1")]);
            let output = command.output().expect("measure row-backed table");
            let metrics = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{metrics}");
            assert_eq!(
                output.stdout,
                b"between
1600
"
            );
            metrics
                .lines()
                .find_map(|line| line.strip_prefix("tracked_peak_bytes	"))
                .unwrap()
                .parse::<usize>()
                .unwrap()
        };
        let shared = measure(&alias);
        let separate = measure(&fresh);
        assert!(separate > shared, "separate={separate}; aliased={shared}");
        let memory = (shared + (separate - shared) / 2).to_string();
        for entry in [None, Some("run-hir")] {
            let policy = [("FLUX_MAX_MEMORY", memory.as_str())];
            let mut command = alias.command(entry);
            configure_execution(&mut command, reference, &policy);
            let output = command.output().expect("run aliased backing");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                output.stdout,
                b"between
1600
"
            );

            let mut command = fresh.command(entry);
            configure_execution(&mut command, reference, &policy);
            let output = command.output().expect("run distinct backing");
            assert!(!output.status.success());
            assert_eq!(
                output.stdout,
                b"between
"
            );
            let failure = String::from_utf8_lossy(&output.stderr);
            assert!(
                failure.contains("R0001") && failure.contains("tracked runtime memory"),
                "{failure}"
            );
        }
    }
}
