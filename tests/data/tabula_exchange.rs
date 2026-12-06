use super::script::Script;

#[test]
fn arrow_and_parquet_round_trip_without_clobbering_or_running_at_check_time() {
    for (module, filename) in [
        ("arrow", "observations.arrow"),
        ("parquet", "observations.parquet"),
    ] {
        let source = format!(
            r#"
<< "{module}" : wire
reading :: {{ id:n, site:s, flags:[b], noted:?(?z) }}
observations:#reading := #[reading {{
    id := 1n, site := "fen", flags := [1b 0b], noted := ?0
}} reading {{
    id := 2n, site := "dune", flags := [], noted := ?1 (?0)
}} reading {{
    id := 3n, site := "marsh", flags := [1b], noted := ?1 (?1 9z)
}}]
outbound := wire.write "{filename}" observations
inbound:!(#reading^dataerr) := wire.read "{filename}"
!^ =>
    done := ! outbound
    ! print done
    ! print (^ =>
        cloned := ^? ! inbound
        == observations cloned
    )
    again := ! outbound
    ! print again
"#
        );
        for (mode, backend, generic) in [
            (None, None, false),
            (Some("run-hir"), None, true),
            (None, Some("vm"), false),
            (None, Some("vm"), true),
        ] {
            let fixture = Script::new("flux-tabula-exchange", "main.flx", &source);
            fixture.check_hir();
            assert!(!fixture.path().join(filename).exists());
            let mut command = fixture.command(mode);
            crate::support::configure_execution(&mut command, generic, &[]);
            if let Some(backend) = backend {
                command.env("FLUX_BACKEND", backend);
            }
            let run = command.output().unwrap();
            assert!(
                run.status.success(),
                "{}",
                String::from_utf8_lossy(&run.stderr)
            );
            let output = String::from_utf8_lossy(&run.stdout);
            assert!(
                output.starts_with("ok ()\nok 1b\nerr dataio exists"),
                "{module} {output}",
            );
            let bytes = std::fs::read(fixture.path().join(filename)).unwrap();
            let magic = if module == "arrow" {
                &b"ARROW1"[..]
            } else {
                &b"PAR1"[..]
            };
            assert!(bytes.starts_with(magic));
            assert!(bytes.ends_with(magic));
            assert_eq!(std::fs::read_dir(fixture.path()).unwrap().count(), 2);
        }
    }
}

#[test]
fn exact_values_outside_the_portable_profile_never_leave_a_partial_file() {
    let fixture = Script::new(
        "flux-tabula-exchange-unsupported",
        "main.flx",
        r#"
<< "arrow"
<< "parquet"
wide :: { x:z }
rational :: { x:q }
values:#wide := #[wide { x := 18446744073709551616z }]
other:#rational := #[rational { x := / 1q 3q }]
!^ =>
    a0 := ! arrow.write "too-wide.arrow" values
    p0 := ! parquet.write "unsupported.parquet" other
    ! print a0
    ! print p0
"#,
    );
    fixture.check_hir();
    let run = fixture.run(Some("run-hir"));
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let text = String::from_utf8_lossy(&run.stdout);
    let mut lines = text.lines();
    assert!(lines.next().unwrap().starts_with("err datarange"), "{text}");
    assert!(
        lines.next().unwrap().starts_with("err dataschema"),
        "{text}"
    );
    assert_eq!(std::fs::read_dir(fixture.path()).unwrap().count(), 1);
}

#[test]
fn arrow_fold_consumes_two_admitted_ipc_batches_in_order() {
    use arrow_array::{Int64Array, RecordBatch};
    use arrow_ipc::writer::StreamWriter;
    use arrow_schema::{DataType, Field, Schema};
    use std::sync::Arc;

    let schema = Arc::new(Schema::new(vec![Field::new(
        "level",
        DataType::Int64,
        false,
    )]));
    let mut bytes = Vec::new();
    {
        let mut writer = StreamWriter::try_new(&mut bytes, schema.as_ref()).unwrap();
        for values in [vec![1, 2], vec![3, 4, 5]] {
            let batch =
                RecordBatch::try_new(schema.clone(), vec![Arc::new(Int64Array::from(values))])
                    .unwrap();
            writer.write(&batch).unwrap();
        }
        writer.finish().unwrap();
    }
    let fixture = Script::new(
        "flux-tabula-arrow-fold",
        "main.flx",
        r#"
<< "arrow"
reading :: { level:z }
counted(a:(z,n),t:#reading):(z,n) := (+ .1 a (+/ .level t), + .2 a 1n)
reduce:s->(z,n)->((z,n)->#reading->(z,n))->!((z,n)^dataerr) := &arrow.fold
action := @ (@ (@ reduce "batches.arrow") (0z,0n)) &counted
!^ =>
    values := ! action
    ! print values
"#,
    );
    // Type checking must not attempt to open the stream.
    fixture.check_hir();
    std::fs::write(fixture.path().join("batches.arrow"), bytes).unwrap();
    for (mode, generic) in [(None, false), (Some("run-hir"), true)] {
        let mut command = fixture.command(mode);
        crate::support::configure_execution(&mut command, generic, &[]);
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(result.stdout, b"ok (15, 2)\n");
    }
}
