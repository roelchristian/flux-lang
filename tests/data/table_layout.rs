use super::specialised_arrays::{equivalent, Outcome};

#[test]
fn column_projection_and_chained_selection_preserve_exact_values() {
    equivalent(
        r#"
t := #: .{
    code := ["aa" "bb" "cc" "dd"],
    price := [12.340d -2.0d 0.000d 7.10d]
}
g := ?: [1b 0b 1b 1b] t
r := rev g
s := sect 2n 2n r
!^ =>
    ! print (# t, .price t, .code s, .price s)
    ! print :# s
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
zero := #[ .{} .{} .{} ]
filtered := ?: [0b 1b 1b] zero
s := sect 2n 1n filtered
p := #[ (10z,"aa") (20z,"bb") ]
!^ =>
    ! print (# zero, # filtered, # s, :# s)
    ! print (.1 (rev p), :# (rev p))
"#,
        Outcome::Ok("(3, 2, 1, [{}])\n([20 10], [(20, bb) (10, aa)])\n"),
        &[],
    );
}

#[test]
fn row_order_is_not_erased_by_transposition_eligibility() {
    equivalent(
        r#"
mixed := #[ .{ b := 2z, a := 1z } .{ a := 3z, b := 4z } ]
!^ =>
    ! print mixed
    ! print :# mixed
    ! print .a mixed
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
        r#"!^ =>
    ! print #: .{ a := [1z 2z], b := [3z] }"#,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["record columns have unequal lengths"],
        },
        &[],
    );
    equivalent(
        r#"
tab := #: .{ val := [1z 2z] }
!^ =>
    ! print "before"
    ! print ?: [1b] tab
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
seed := .{{ b := 2z, a := 1z }}
other := .{{ a := 3z, b := 4z }}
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

#[test]
fn projected_sorts_keep_stable_compound_order_and_schema() {
    equivalent(
        r#"
<< "query"
<< "df"
rows := #: .{
    account := ["b" "a" "b" "a" "b" "a"],
    period := [2z 3z 1z 3z 1z 2z],
    marker := [11z 22z 33z 44z 55z 66z]
}
up := >:[.account .period] rows
down := <:[.account .period] rows
deferred := query.run (>:[.account .period] (query.from rows))
alias := df.sort .period rows
!^ =>
    ! print (.marker up, .marker down, .marker deferred, .marker alias)
    ! print (:# up, # up)
"#,
        Outcome::Ok(concat!(
            "([66 22 44 33 55 11], [11 33 55 22 44 66], [66 22 44 33 55 11], [33 55 11 66 22 44])\n",
            "([{account := a; period := 2; marker := 66} {account := a; period := 3; marker := 22} ",
            "{account := a; period := 3; marker := 44} {account := b; period := 1; marker := 33} ",
            "{account := b; period := 1; marker := 55} {account := b; period := 2; marker := 11}], 6)\n",
        )),
        &[],
    );
}

#[test]
fn projected_sorts_rebase_reversed_views_without_retaining_partial_backings() {
    equivalent(
        r#"
rows := #[ (2z,11z) (1z,22z) (2z,33z) (1z,44z) (2z,55z) ]
full := >:[.1] (rev rows)
partial := >:[.1] (sect 2n 3n (rev rows))
!^ =>
    ! print (.2 full, .2 partial)
"#,
        Outcome::Ok("([44 22 55 33 11], [44 22 33])\n"),
        &[],
    );
}

#[test]
fn projected_sort_uses_less_tracked_memory_without_debiting_less_work() {
    use super::script::Script;
    use crate::support::configure_execution;
    let source = r#"
i := .. 1z 512z
rows := #: .{ account := % i 7z, period := % i 5z, marker := i }
sorted := >:[.account .period] rows
!^ =>
    ! print (# sorted)
"#;
    let fixture = Script::new("flux-project-sort", "sort.flx", source);
    let measure = |fixture: &Script, generic| {
        let mut command = fixture.command(Some("phases"));
        configure_execution(&mut command, generic, &[("FLUX_MACHINA_METRICS", "1")]);
        let output = command.output().expect("run projected sort");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        assert_eq!(output.stdout, b"512\n");
        let metric = |key: &str| -> usize {
            stderr
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .find_map(|(label, value)| (label == key).then_some(value))
                .unwrap_or_else(|| panic!("missing {key}: {stderr}"))
                .parse()
                .unwrap()
        };
        (
            metric("work_units"),
            metric("tracked_peak_bytes"),
            metric("tracked_alloc_bytes"),
        )
    };
    let (native_work, native_peak, native_allocated) = measure(&fixture, false);
    let (reference_work, reference_peak, _) = measure(&fixture, true);
    assert_eq!(native_work, reference_work);
    assert!(
        native_peak < reference_peak,
        "native memory {native_peak} should be lower than reference {reference_peak}"
    );
    // Independent bindings intentionally retain two physical sorts while
    // keeping the compact selectors and column view optimization enabled.
    let staged = source.replace(
        "sorted := >:[.account .period] rows",
        "secondary := >:[.period] rows\nsorted := >:[.account] secondary",
    );
    let staged = Script::new("flux-project-sort-staged", "sort.flx", &staged);
    let (staged_work, _, staged_allocated) = measure(&staged, false);
    assert_eq!(staged_work, native_work + 1); // one additional source load
    assert!(
        native_allocated + 512 * size_of::<usize>() * 2 < staged_allocated,
        "the compound scan must avoid at least the two staged index buffers: {native_allocated} vs {staged_allocated}"
    );

    // The speculative bound rejects this run, leaving the ordered path in
    // charge of the location of the exhausted work budget.
    equivalent(
        source,
        Outcome::Fault {
            stdout: "",
            diagnostic: &["R0001", "prototype execution limit exhausted", "sorted :="],
        },
        &[("FLUX_MAX_WORK", "10000")],
    );
}

#[test]
fn compact_compound_ordering_stays_stable_for_signed_zero_in_both_directions() {
    equivalent(
        r#"
rows := #: .{
    x := [0r -0r 0r -0r 0r -0r 0r -0r -1r 1r -2r 2r 3r -3r 4r -4r],
    y := [1z 1z 0z 0z 1z 1z 0z 0z 0z 0z 0z 0z 0z 0z 0z 0z],
    id := .. 1z 16z
}
up := >:[.x .y] rows
down := <:[.x .y] rows
!^ =>
    ! print (.id up, .id down)
"#,
        Outcome::Ok("([16 14 11 9 3 4 7 8 1 2 5 6 10 12 13 15], [15 13 12 10 1 2 5 6 3 4 7 8 9 11 14 16])\n"),
        &[],
    );
}

#[test]
fn computed_sort_keys_keep_failure_precedence_between_sort_stages() {
    equivalent(
        r#"
rows := #: .{ x := .. 1z 24z, y := rev (.. 1z 24z) }
bad_outer => (?! ?0)
bad_inner => / 1z 0z
!^ =>
    ! print "before"
    ! print (>: &bad_outer (>: &bad_inner (>:[.x .y] rows)))
"#,
        Outcome::Fault {
            stdout: "before\n",
            diagnostic: &["R0001", "/ 1z 0z", "division by zero"],
        },
        &[],
    );
}
