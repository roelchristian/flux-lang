use super::fixture::{rejects, Fixture};

#[test]
fn sequence_patterns_exact_prefix_and_nested_patterns() {
    Fixture::new(
        r#"
strip(xs:[~a]):[~a] := ?= xs =>
    [] : []
    [_ | tail] : tail
present(xs) := ?= xs =>
    [] : 0b
    [_ | _] : 1b
classify(xs:[b]):z := ?= xs =>
    [] : 0z
    [0b] : 1z
    [0b | _] : 2z
    [1b | _] : 3z
sample(xs:[(?z,b)]):z := ?= xs =>
    [(?1 x,1b) (_,0b) | rest] : + x (:z # rest)
    _ : 0z
!^ =>
    ! print (strip [7z], strip ["a" "b"], classify [], classify [0b], classify [0b 1b], classify [1b])
    ! print sample [(?1 9z,1b) (?0,0b) (?1 42z,0b)]
    ! print (present ["x"], present [1z 2z])
"#,
    )
    .accepts("", "([], [b], 0, 1, 2, 3)\n10\n(1b, 1b)\n");
}

#[test]
fn sequence_patterns_scrutinee_is_evaluated_once_and_tail_binders_are_lexical() {
    Fixture::new(
        r#"
<< "io"
tail(x:z):z := x
pick(xs:[z]):[z] := ?= xs =>
    [] : []
    [_ | tail] : tail
!^ =>
    first := ?= [^? ! io.readln] =>
        [] : "unexpected empty sequence"
        [?1 line | _] : line
        _ : "unexpected absence"
    second := ^? ! io.readln
    ! print (first, second, pick [tail 1z 2z 3z], tail 4z)
"#,
    )
    .accepts("one\ntwo\n", "(one, ?1 two, [2 3], 4)\n");
}

#[test]
fn sequence_patterns_eager_check_uses_known_length_and_rest() {
    Fixture::new(
        r#"
safe(u:()):z :=
    value := read ()
    read(v:()):z := ?= [1z 2z] =>
        [_ | tail] : ?= tail =>
            [] : value
            [x | _] : x
        [] : value
    value
!^ =>
    ! print safe ()
"#,
    )
    .accepts("", "2\n");
    rejects(
        r#"
unsafe(u:()):z :=
    value := read ()
    read(v:()):z := ?= [1z] =>
        [] : 0z
        [_ | tail] : ?= tail =>
            [] : value
            [x | _] : x
    value
"#,
        &["before its initializer has finished"],
    );
}

#[test]
fn sequence_patterns_constrain_unknown_payloads_of_nominal_sums() {
    Fixture::new(
        r#"
packet[~a] ::
    | frame ~a
front(p:packet[[~a]]):?~a := ?= p =>
    frame [] : ?0
    frame [x | _] : ?1 x
!^ =>
    ! print (front (frame [7z]), front (frame ["m" "n"]))
"#,
    )
    .accepts("", "(?1 7, ?1 m)\n");
}

#[test]
fn sequence_patterns_detect_length_and_payload_coverage() {
    rejects(
        "f(xs:[z]):z := (?= xs =>\n    [] : 0z\n    [_] : 1z\n)",
        &["nonexhaustive"],
    );
    rejects(
        "f(xs:[b]):z := (?= xs =>\n    [] : 0z\n    [0b | _] : 1z\n)",
        &["nonexhaustive"],
    );
    rejects(
        "f(xs:[z]):z := (?= xs =>\n    [] : 0z\n    [_ | _] : 1z\n    [_] : 2z\n)",
        &["unreachable match pattern"],
    );
    rejects(
        "f(xs:[b]):z := (?= xs =>\n    [] : 0z\n    [0b | _] : 1z\n    [1b | _] : 2z\n    [_ | _] : 3z\n)",
        &["unreachable match pattern"],
    );
}

#[test]
fn sequence_patterns_reject_bad_rests_wrong_subjects_and_excessive_width() {
    for (pattern, diagnosis) in [
        ("[ | xs]", "nonempty prefix"),
        ("[_ | 1b]", "binder or wildcard"),
        ("[_ | _ _]", "expected `]`"),
        ("[x | x]", "duplicate match binder"),
        ("[(x,_) | x]", "duplicate match binder"),
    ] {
        rejects(
            &format!("f(xs:[(b,b)]):z := (?= xs =>\n    {pattern} : 0z\n    _ : 1z\n)"),
            &[diagnosis],
        );
    }
    rejects(
        "f(x:z):z := (?= x =>\n    [] : 0z\n    _ : 1z\n)",
        &["E0200"],
    );
    let prefix = "_ ".repeat(65);
    rejects(
        &format!("f(xs:[z]):z := (?= xs =>\n    [{prefix}] : 0z\n    _ : 1z\n)"),
        &["sequence match pattern prefix limit exceeded"],
    );
}

#[test]
fn sequence_patterns_failed_arms_do_not_materialize_tails() {
    for (flag, expected) in [("0b", Some("7\n")), ("1b", None)] {
        let fixture = Fixture::new(&format!(
            r#"
choose(xs:[z],flag:b):z := ?= (xs,flag) =>
    ([_ | rest],1b) : :z # rest
    _ : 7z
!^ =>
    ! print choose (.. 1z 6000z) {flag}
"#
        ));
        for optimize in ["0", "1"] {
            let output = crate::support::flux()
                .current_dir(fixture.path())
                .args(["run-hir", "main.flx"])
                .env("FLUX_MAX_WORK", "9000")
                .env("FLUX_OPTIMIZE", optimize)
                .output()
                .unwrap();
            if let Some(expected) = expected {
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
            } else {
                assert!(!output.status.success());
                assert!(output.stdout.is_empty());
                assert!(
                    String::from_utf8_lossy(&output.stderr).contains("execution limit exhausted")
                );
            }
        }
    }
}

#[test]
fn sequence_patterns_match_a_finite_reference_partition() {
    let mut source = String::from(
        r#"
classify(xs:[b]):z := ?= xs =>
    [1b 1b | _] : 4z
    [1b 0b | _] : 3z
    [0b | _] : 2z
    [1b] : 1z
    [] : 0z
!^ =>
"#,
    );
    let mut expected = String::new();
    for len in 0..=5 {
        for bits in 0..(1 << len) {
            let input = (0..len).map(|i| (bits & (1 << i)) != 0).collect::<Vec<_>>();
            let answer = match input.as_slice() {
                [] => "0\n",
                [true] => "1\n",
                [false, ..] => "2\n",
                [true, false, ..] => "3\n",
                [true, true, ..] => "4\n",
            };
            expected.push_str(answer);
            let elements = input
                .iter()
                .map(|&b| if b { "1b" } else { "0b" })
                .collect::<Vec<_>>()
                .join(" ");
            source.push_str(&format!("    ! print classify [{elements}]\n"));
        }
    }
    Fixture::new(&source).accepts("", &expected);
}

#[test]
fn sequence_patterns_preserve_formatting_and_bound_expanded_depth() {
    let prefix = "_ ".repeat(63);
    let source = format!(
        "ends(xs:[b]):b := ?= xs =>\n   [{prefix}1b|_] : 1b\n   _ : 0b\n!^ =>\n   ! print ends []\n"
    );
    let formatted = flux_lang::format_source(&source).unwrap();
    assert_eq!(formatted, flux_lang::format_source(&formatted).unwrap());
    Fixture::new(&formatted).accepts("", "0b\n");
    rejects(
        &format!(
            "f(xs:[[[z]]]):z := (?= xs =>\n    [{prefix} [{prefix} [_ _]]] : 0z\n    _ : 1z\n)"
        ),
        &["match coverage is too complex"],
    );
}

#[test]
fn sequence_patterns_compose_with_checked_generic_and_open_record_layouts() {
    Fixture::new(
        r#"
bucket[~a] ::
    items : [~a]
nominal(x:bucket[~a]):?~a := ?= x =>
    .{items := []} : ?0
    .{items := [first | _]} : ?1 first
structural(x:.{items:[~a], | ~r}):?~a := ?= x =>
    .{items := []} : ?0
    .{items := [first | _]} : ?1 first
!^ =>
    ! print (nominal bucket {items := [9z]}, structural .{flag := 0b, items := ["x" "y"]})
"#,
    )
    .accepts("", "(?1 9, ?1 x)\n");
    rejects(
        "f(xs:array[z]):z := (?= xs =>\n    [_] : 0z\n    _ : 1z\n)",
        &["E0200"],
    );
}

#[test]
fn admitted_sequence_pattern_tails_preserve_work_and_can_share_one_lease() {
    fn fixture(second_tail: &str) -> Fixture {
        Fixture::new(&format!(
            r#"
items := .. 1z 6000z
tail(xs:[z],enabled:b):[z] := ?= (xs,enabled) =>
    ([_ | rest],1b) : rest
    _ : []
!^ =>
    first := tail items 1b
    second := tail items {second_tail}
    ! print (+ (# first) (# second))
"#
        ))
    }
    fn measure(fixture: &Fixture, expected: &str, optimize: &str) -> (usize, usize) {
        let output = crate::support::flux()
            .current_dir(fixture.path())
            .args(["phases", "main.flx"])
            .env("FLUX_MACHINA_METRICS", "1")
            .env("FLUX_OPTIMIZE", optimize)
            .output()
            .unwrap();
        let metrics = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{metrics}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
        let metric = |key: &str| {
            metrics
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .find(|(name, _)| *name == key)
                .unwrap()
                .1
                .parse::<usize>()
                .unwrap()
        };
        (metric("tracked_peak_bytes"), metric("work_units"))
    }
    let one = fixture("0b");
    let both = fixture("1b");
    let (single, _) = measure(&one, "5999\n", "0");
    let (double, reference_work) = measure(&both, "11998\n", "0");
    let (shared, optimized_work) = measure(&both, "11998\n", "1");
    assert_eq!(optimized_work, reference_work);
    assert!(shared < single, "sharing should avoid both copies");
    assert!(
        double.saturating_sub(single) >= 5_999,
        "held tails should overlap: {single}, {double}"
    );
    let limit = single + (double - single) / 2;
    let run = |fixture: &Fixture, optimize: &str| {
        crate::support::flux()
            .current_dir(fixture.path())
            .args(["run-hir", "main.flx"])
            .env("FLUX_MAX_MEMORY", limit.to_string())
            .env("FLUX_OPTIMIZE", optimize)
            .output()
            .unwrap()
    };
    let success = run(&one, "0");
    assert!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    let rejected = run(&both, "0");
    assert!(!rejected.status.success());
    assert!(rejected.stdout.is_empty());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("tracked runtime memory limit"));
    let success = run(&both, "1");
    assert!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    assert_eq!(success.stdout, b"11998\n");
}

#[test]
fn sequence_pattern_tails_keep_logical_order_in_escaping_closures_and_actions() {
    let fixture = Fixture::new(
        r#"
pick(xs:[z]):[z] := ?= xs =>
    [_ | rest] : rest
    _ : []
keep(xs:[z]):(()->[z],!(()^ioerr)) := ?= xs =>
    [_ _ | rest] : (\u -> rest, (!^ =>
        ! print rest
    ))
    _ : (\u -> [], (!^ =>
        ! print "empty"
    ))
!^ =>
    saved := keep [1z 2z 3z 4z 5z 6z]
    ! print "constructed"
    data := @ (.1 saved) ()
    ! print pick data
    ! (.2 saved)
"#,
    );
    for optimize in ["0", "1"] {
        for mode in [None, Some("run-hir")] {
            let output = crate::support::flux()
                .current_dir(fixture.path())
                .args(mode)
                .arg("main.flx")
                .env("FLUX_OPTIMIZE", optimize)
                .output()
                .unwrap();
            assert!(
                output.status.success() && output.stderr.is_empty(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.stdout, b"constructed\n[4 5 6]\n[3 4 5 6]\n");
        }
    }
}
