use super::{run_script, script};

fn accepts(source: &str, expected: &str) {
    let program = script("typed-runtime-regression", source);
    for (command, stdout) in [
        (&["check"][..], ""),
        (&["run-hir"][..], expected),
        (&[][..], expected),
    ] {
        let result = run_script(&program, command);
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{command:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&result.stdout),
            stdout,
            "{command:?}"
        );
    }
}

#[test]
fn wide_collection_counts_clamp_without_host_integer_overflow() {
    accepts(
        r#"
wide:n := 18446744073709551616n
!^ =>
    ! print ([: wide [1z 2z])
    ! print (:] wide "xy")
    ! print (sect 1n wide [3z 4z])
    ! print (.: wide [3z 4z])
"#,
        "[1 2]\n\n[3 4]\n?0\n",
    );
}

#[test]
fn pipeline_executes_an_effectful_stage_once_even_when_its_value_is_reused() {
    accepts(
        r#"
mark := (! =>
    (^ =>
        ^? ! print "once"
        4z
    )
)
!^ =>
    value := (| =>
        ^? ! mark
        + $ $
        @ (\y -> * y 2z) $
    )
    ! print value
"#,
        "once\n16\n",
    );
}

#[test]
fn empty_aggregation_uses_inferred_schema_without_running_a_helper() {
    accepts(
        r#"
<< "df"
datum :: { station:s }
helper(k:s) := .{ station := k, value := / 1q 0q }
summary(k:s,t:#datum) := helper k
data:#datum := #[]
!^ =>
    grouped := df.agg &.station &summary data
    ! print (.station grouped, .value grouped)
"#,
        "([], [])\n",
    );
}

#[test]
fn typed_csv_export_distinguishes_absence_from_present_empty_text() {
    let program = script(
        "typed-csv-blank",
        r#"
<< "csv"
row :: { text:?s }
absent:#row := #[row { text := ?0 }]
blank:#row := #[row { text := ?1 "" }]
!^ =>
    ! csv.write "absent.csv" absent
    ! csv.write "blank.csv" blank
"#,
    );
    for mode in [&[][..], &["run-hir"][..]] {
        let result = run_script(&program, mode);
        assert!(!result.status.success(), "{mode:?}: {result:?}");
        let diagnostic = String::from_utf8_lossy(&result.stderr);
        assert!(
            diagnostic.contains("present optional cell encodes as blank and would be read as ?0"),
            "{mode:?}: {diagnostic}"
        );
        let absent = program.join("absent.csv");
        assert_eq!(std::fs::read(&absent).unwrap(), b"text\r\n\r\n");
        assert!(!program.join("blank.csv").exists());
        std::fs::remove_file(absent).unwrap();
    }
}
