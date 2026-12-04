use super::script::Script;
use arrow_array::{Int64Array, RecordBatch};
use arrow_ipc::writer::StreamWriter;
use arrow_schema::{DataType, Field, Schema};
use std::{fs, sync::Arc};

const SETTLEMENT: &str = include_str!("../../tests/fixtures/effects/settlement.flx");
const AGGREGATION: &str = include_str!("../../examples/modules/abstractiones/aggregation.flx");
const MOVEMENTS: [i64; 8] = [100, -140, 30, 60, -55, 80, -200, 120];

fn wire(batches: &[&[i64]]) -> (Vec<u8>, Vec<usize>) {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "item",
        DataType::Int64,
        false,
    )]));
    let mut writer = StreamWriter::try_new(Vec::new(), schema.as_ref()).unwrap();
    let mut boundaries = Vec::new();
    for values in batches {
        let rows = RecordBatch::try_new(
            schema.clone(),
            vec![Arc::new(Int64Array::from(values.to_vec()))],
        )
        .unwrap();
        writer.write(&rows).unwrap();
        boundaries.push(writer.get_ref().len());
    }
    writer.finish().unwrap();
    (writer.into_inner().unwrap(), boundaries)
}

fn fixture(source: &str) -> Script {
    let fixture = Script::canonical("flux-exteriora", "main.flx", source);
    fixture.write("aggregation.flx", AGGREGATION);
    fixture
}

#[test]
fn ledger_witness_agrees_on_eager_lazy_and_external_batches() {
    let fixture = fixture(SETTLEMENT);
    fixture.check_hir();
    let batches: Vec<_> = MOVEMENTS.chunks(2).collect();
    let (bytes, _) = wire(&batches);
    fs::write(fixture.path().join("ledger.arrow"), bytes).unwrap();
    for (mode, generic) in [(None, false), (Some("run-hir"), true)] {
        let mut command = fixture.command(mode);
        crate::support::configure_execution(&mut command, generic, &[]);
        let out = command.output().unwrap();
        assert!(
            out.status.success(),
            "{:?}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            out.stdout,
            b"constructed\n((4, 50, -40, 100), (4, 50, -40, 100))\nok (4, 50, -40, 100)\n((8, -5, -125, 100), (8, -5, -125, 100))\nok (8, -5, -125, 100)\n"
        );
    }
}

fn with_entry(body: &str) -> String {
    let (declarations, _) = SETTLEMENT.split_once("\n!^ =>").unwrap();
    format!("{declarations}\n!^ =>\n{body}")
}

#[test]
fn external_prefix_stops_without_demanding_a_corrupt_suffix_and_replays() {
    let (mut truncated, boundaries) = wire(&[&MOVEMENTS[..2], &MOVEMENTS[2..4]]);
    let boundary = boundaries[1];
    truncated.truncate(boundary);
    truncated.extend([255, 255]);

    let bounded = fixture(&with_entry(
        r#"    zero := agg.run_arrow ledger "never-opened.arrow" 0n
    within_batch := agg.run_arrow ledger "ledger.arrow" 3n
    ! print "constructed"
    ! print (! zero)
    ! print (! within_batch)
    ! print (! within_batch)
"#,
    ));
    fs::write(bounded.path().join("ledger.arrow"), &truncated).unwrap();
    for generic in [false, true] {
        let allowance = (2 * boundary).to_string();
        let mut command = bounded.command(Some("profile"));
        crate::support::configure_execution(
            &mut command,
            generic,
            &[("FLUX_MAX_INPUT_BYTES", &allowance)],
        );
        let out = command.output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        assert_eq!(
            out.stdout,
            b"constructed\nok (0, 0, 0, 0)\nok (3, -10, -40, 100)\nok (3, -10, -40, 100)\n"
        );
        assert!(
            stderr
                .lines()
                .any(|line| line == format!("input_bytes\t{allowance}")),
            "{stderr}"
        );

        let short = (boundary - 1).to_string();
        let mut command = bounded.command(Some("run-hir"));
        crate::support::configure_execution(
            &mut command,
            generic,
            &[("FLUX_MAX_INPUT_BYTES", &short)],
        );
        let denied = command.output().unwrap();
        assert_eq!(denied.status.code(), Some(1));
        assert_eq!(denied.stdout, b"constructed\nok (0, 0, 0, 0)\n");
        assert!(
            String::from_utf8_lossy(&denied.stderr).contains("runtime input byte limit exceeded")
        );
    }

    let demand = fixture(&with_entry("    ! print (! all)\n"));
    fs::write(demand.path().join("ledger.arrow"), &truncated).unwrap();
    let out = demand.run(Some("run-hir"));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.starts_with("err invaliddata "),
        "{out:?}"
    );
}

#[test]
fn uneven_batches_preserve_order_and_the_codec_row_cap_stays_cumulative() {
    let (declarations, _) = SETTLEMENT.split_once("\nitems :=").unwrap();
    let fixture = fixture(&format!(
        "{declarations}\n!^ =>\n    ! print (! (agg.run_arrow ledger \"ledger.arrow\" 10n))\n"
    ));
    // An uneven partition includes an empty batch and splits the running
    // balance's minimum across batches. All data are admitted in the same order.
    let (bytes, _) = wire(&[&MOVEMENTS[..1], &[], &MOVEMENTS[1..5], &MOVEMENTS[5..]]);
    fs::write(fixture.path().join("ledger.arrow"), bytes).unwrap();
    for generic in [false, true] {
        let mut command = fixture.command(Some("run-hir"));
        crate::support::configure_execution(&mut command, generic, &[("FLUX_MAX_ELEMENTS", "8")]);
        let out = command.output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, b"ok (8, -5, -125, 100)\n");

        let mut command = fixture.command(Some("run-hir"));
        crate::support::configure_execution(&mut command, generic, &[("FLUX_MAX_ELEMENTS", "7")]);
        let cap = command.output().unwrap();
        assert_eq!(cap.status.code(), Some(1));
        assert!(cap.stdout.is_empty());
        assert!(String::from_utf8_lossy(&cap.stderr).contains("Arrow IPC row limit exceeded"));
    }
}
