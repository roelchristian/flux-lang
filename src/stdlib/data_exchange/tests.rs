use super::*;
use crate::{
    csv::OpenedInput,
    hir_eval::repr,
    types::{Prim, Row, Type},
};
use arrow_array::{ArrayRef, Float64Array, Int64Array, StringArray};
use arrow_ipc::writer::StreamWriter;
use std::{io::Cursor, ops::ControlFlow::Continue};

#[derive(Default)]
struct Source(Vec<u8>, Option<u64>);

impl RuntimeInput for Source {
    fn open(&mut self, _path: &str) -> io::Result<OpenedInput> {
        Ok(OpenedInput {
            reader: Box::new(Cursor::new(self.0.clone())),
            byte_len: self.1,
        })
    }
}

fn schema(fields: &[(&str, Type)]) -> Rc<TableSchema> {
    Rc::new(TableSchema::Named(
        fields
            .iter()
            .map(|(name, ty)| (name.to_string(), ty.clone()))
            .collect(),
    ))
}

fn optional(ty: Type) -> Type {
    Type::Optional(Box::new(ty))
}

fn present(value: V) -> V {
    V::Optional(Some(Rc::new(value)))
}

fn int(value: i128) -> V {
    crate::hir_eval::exact_i128(value, crate::hir_eval::Domain::Integer)
}

fn roundtrip(format: Format, schema: &Rc<TableSchema>, rows: Vec<V>) -> Result<V> {
    let V::Table(table) = Table::from_rows(rows.into(), schema.clone()) else {
        unreachable!();
    };
    let mut bytes = Vec::new();
    write(format, &mut bytes, "output", &table)?;
    read(format, &mut Source(bytes, None), "input", schema)
}

fn record(fields: &[(&str, V)]) -> V {
    V::Record(
        fields
            .iter()
            .map(|(name, v)| ((*name).into(), v.clone()))
            .collect(),
    )
}

#[test]
fn portable_round_trip_preserves_order_nested_nulls_and_reals() {
    let integral = Type::Prim(Prim::Z);
    let inner_schema = Type::Record(Row {
        fields: vec![
            ("label".into(), Type::Prim(Prim::S)),
            ("reading".into(), Type::Prim(Prim::R)),
        ],
        tail: None,
    });
    let schema = schema(&[
        ("id", integral.clone()),
        ("measurement", optional(inner_schema)),
        ("flags", Type::Seq(Box::new(optional(Type::Prim(Prim::B))))),
        ("pair", optional(optional(integral))),
        ("unit", Type::Prim(Prim::C)),
        ("cardinality", Type::Prim(Prim::N)),
    ]);
    let measurements = [
        V::Optional(None),
        present(record(&[
            (
                "label",
                V::String(crate::hir_eval::value::Text::copy("station β").unwrap()),
            ),
            ("reading", V::Real(-0.0)),
        ])),
    ];
    let nested = [
        V::Optional(None),
        present(V::Optional(None)),
        present(present(int(-2))),
    ];
    let rows: Vec<_> = (0..3)
        .map(|row| {
            record(&[
                ("id", int(i128::from(i64::MIN) + row as i128)),
                ("measurement", measurements[usize::from(row > 0)].clone()),
                (
                    "flags",
                    V::Sequence(vec![V::Optional(None), present(V::Bool(true))].into()),
                ),
                ("pair", nested[row].clone()),
                ("unit", V::Char('🧪')),
                (
                    "cardinality",
                    crate::hir_eval::exact_i128(u64::MAX.into(), crate::hir_eval::Domain::Natural),
                ),
            ])
        })
        .collect();
    for format in [Format::Arrow, Format::Parquet] {
        let a = roundtrip(format, &schema, rows.clone()).unwrap();
        let V::Table(table) = a else { unreachable!() };
        assert_eq!(table.schema(), &schema);
        for (index, row) in rows.iter().enumerate() {
            assert_eq!(repr(&table.get(index).unwrap()), repr(row));
        }
        let V::Optional(Some(reading)) = table.cell(1, 1).unwrap() else {
            panic!("missing reading")
        };
        let V::Record(fields) = reading.as_ref() else {
            panic!("missing reading record")
        };
        let V::Real(zero) = *fields.get(1).unwrap().1 else {
            panic!("missing real")
        };
        assert_eq!(zero.to_bits(), (-0.0f64).to_bits());
    }
}

#[test]
fn empty_table_keeps_schema_and_large_values_fail_explicitly() {
    let rows = schema(&[("id", Type::Prim(Prim::Z))]);
    for format in [Format::Arrow, Format::Parquet] {
        let V::Table(table) = roundtrip(format, &rows, vec![]).unwrap() else {
            unreachable!()
        };
        assert_eq!(table.schema(), &rows);
        assert_eq!(table.len(), 0);
        assert!(matches!(
            roundtrip(format, &rows, vec![record(&[("id", int(i128::MAX))])]),
            Err(Fault::Range(_)),
        ));
        assert!(matches!(
            roundtrip(format, &schema(&[("money", Type::Prim(Prim::D))]), vec![]),
            Err(Fault::Schema(_)),
        ));
    }
}

fn from_external_arrow(schema: Schema, fields: Vec<ArrayRef>) -> Vec<u8> {
    let batch = RecordBatch::try_new(Arc::new(schema.clone()), fields).unwrap();
    let mut bytes = Vec::new();
    let mut writer = StreamWriter::try_new(&mut bytes, &schema).unwrap();
    writer.write(&batch).unwrap();
    writer.finish().unwrap();
    drop(writer);
    bytes
}

#[test]
fn external_metadata_cannot_silently_narrow_or_erase_nulls() {
    let cases: [(arrow_schema::DataType, ArrayRef, Type, &str); 3] = [
        (
            arrow_schema::DataType::Int64,
            Arc::new(Int64Array::from(vec![None, Some(2)])),
            Type::Prim(Prim::Z),
            "null",
        ),
        (
            arrow_schema::DataType::Float64,
            Arc::new(Float64Array::from(vec![f64::NAN])),
            Type::Prim(Prim::R),
            "nonfinite",
        ),
        (
            arrow_schema::DataType::Utf8,
            Arc::new(StringArray::from(vec!["ab"])),
            Type::Prim(Prim::C),
            "Unicode scalar",
        ),
    ];
    for (ty, array, flux, needle) in cases {
        let bytes = from_external_arrow(
            Schema::new(vec![arrow_schema::Field::new("v", ty, true)]),
            vec![array],
        );
        let result = read(
            Format::Arrow,
            &mut Source(bytes, None),
            "x",
            &schema(&[("v", flux)]),
        );
        assert!(
            matches!(result, Err(Fault::Invalid(detail) | Fault::Range(detail)) if detail.contains(needle))
        );
    }
}

#[test]
fn binary_envelopes_and_io_resources_are_bounded() {
    let fields = schema(&[("n", Type::Prim(Prim::Z))]);
    assert!(matches!(
        read(
            Format::Arrow,
            &mut Source(vec![], Some((FILE_BYTES + 1) as u64)),
            "x",
            &fields
        ),
        Err(Fault::Resource(_)),
    ));
    assert!(matches!(
        read(
            Format::Arrow,
            &mut Source(vec![255, 255, 255, 255, 254, 255, 255, 255], None),
            "x",
            &fields
        ),
        Err(Fault::Resource(_)),
    ));
    assert!(matches!(
        read(
            Format::Parquet,
            &mut Source(b"PAR1\xff\xff\xff\xffPAR1".to_vec(), None),
            "x",
            &fields
        ),
        Err(Fault::Invalid(_)),
    ));
}

#[test]
fn batches_use_stable_logical_order_in_both_storage_modes() {
    let int_type = Type::Prim(Prim::Z);
    let checked = schema(&[("id", int_type.clone()), ("label", Type::Prim(Prim::S))]);
    for optimize in [false, true] {
        let _scope = resources::enter(super::super::RuntimeOptions {
            optimize,
            ..Default::default()
        })
        .unwrap();
        let inputs: Vec<_> = (0..(2 * BATCH_ROWS + 5))
            .map(|i| {
                record(&[
                    ("id", int(i as i128)),
                    (
                        "label",
                        V::String(crate::hir_eval::value::Text::adopt(format!("row-{i}")).unwrap()),
                    ),
                ])
            })
            .collect();
        let after_inputs = resources::available_memory();
        for format in [Format::Arrow, Format::Parquet] {
            let V::Table(table) = roundtrip(format, &checked, inputs.clone()).unwrap() else {
                unreachable!()
            };
            assert_eq!(table.len(), inputs.len());
            assert_eq!(table.columnar(), optimize);
            assert_eq!(table.schema(), &checked);
            for i in [
                0,
                BATCH_ROWS - 1,
                BATCH_ROWS,
                BATCH_ROWS + 1,
                inputs.len() - 1,
            ] {
                assert_eq!(repr(&table.get(i).unwrap()), repr(&inputs[i]));
            }
            if optimize {
                let view_schema = schema(&[("name", Type::Prim(Prim::S))]);
                let before = resources::available_memory();
                let view = table.try_project_columns(view_schema, &["label"]).unwrap();
                let with_view = resources::available_memory();
                drop(table);
                let after_source_drop = resources::available_memory();
                // Backing column and payload leases outlive the source view.
                assert!(with_view < before && after_source_drop < after_inputs);
                drop(view);
                assert_eq!(resources::available_memory(), after_inputs);
            }
        }
    }
}

#[test]
fn reads_independently_built_parquet_v2() {
    let file_schema = Arc::new(Schema::new(vec![arrow_schema::Field::new(
        "id",
        arrow_schema::DataType::Int64,
        true,
    )]));
    let batch = RecordBatch::try_new(
        file_schema.clone(),
        vec![Arc::new(Int64Array::from(vec![Some(2), None, Some(-3)]))],
    )
    .unwrap();
    let mut bytes = Vec::new();
    let props = WriterProperties::builder()
        .set_dictionary_enabled(false)
        .set_encoding(parquet::basic::Encoding::PLAIN)
        .set_writer_version(parquet::file::properties::WriterVersion::PARQUET_2_0)
        .build();
    let mut writer = ArrowWriter::try_new(&mut bytes, file_schema, Some(props)).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
    let expected = schema(&[("id", optional(Type::Prim(Prim::Z)))]);
    let V::Table(table) = read(Format::Parquet, &mut Source(bytes, None), "x", &expected).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(repr(&table.cell(0, 0).unwrap()), "?1 2");
    assert_eq!(repr(&table.cell(1, 0).unwrap()), "?0");
    assert_eq!(repr(&table.cell(2, 0).unwrap()), "?1 -3");
}

#[test]
fn dense_shapes_and_strided_logical_cells_roundtrip() {
    use crate::hir_eval::{array::Dense, Control, Span};
    let dense_type = Type::dense_array(Type::Prim(Prim::Z));
    let checked = schema(&[("samples", optional(dense_type))]);
    let value = |r: crate::hir_eval::R<V>| r.map_err(Control::into_error).unwrap();
    let vals = |items: &[i128]| {
        items
            .iter()
            .copied()
            .map(int)
            .collect::<crate::hir_eval::resources::SharedValues<_>>()
    };
    let shape = |dims: &[usize]| Rc::from(dims);
    let span = Span::default();
    let V::Dense(data) = value(Dense::pack(shape(&[2, 3]), vals(&[0, 1, 2, 3, 4, 5]), span)) else {
        unreachable!()
    };
    let specimens = [
        present(value(data.view(shape(&[3, 2]), shape(&[1, 3]), 0, span))),
        present(value(Dense::pack(shape(&[2, 0, 3]), vals(&[]), span))),
        present(value(Dense::pack(shape(&[]), vals(&[-7]), span))),
        V::Optional(None),
    ];
    let rows = specimens
        .iter()
        .map(|v| record(&[("samples", v.clone())]))
        .collect::<Vec<_>>();
    for format in [Format::Arrow, Format::Parquet] {
        let V::Table(table) = roundtrip(format, &checked, rows.clone()).unwrap() else {
            unreachable!()
        };
        for (index, specimen) in specimens.iter().enumerate() {
            assert_eq!(repr(&table.cell(index, 0).unwrap()), repr(specimen));
        }
    }
}

fn ipc_stream(rows_per_batch: usize, batches: usize) -> (Vec<u8>, usize) {
    let schema = Arc::new(Schema::new(vec![arrow_schema::Field::new(
        "id",
        arrow_schema::DataType::Int64,
        false,
    )]));
    let mut writer = StreamWriter::try_new(Vec::new(), &schema).unwrap();
    let mut first_batch_end = 0;
    for i in 0..batches {
        let first = (i * rows_per_batch) as i64;
        let last = first + rows_per_batch as i64;
        let data = RecordBatch::try_new(
            schema.clone(),
            vec![Arc::new(Int64Array::from(
                (first..last).collect::<Vec<_>>(),
            ))],
        )
        .unwrap();
        writer.write(&data).unwrap();
        if i == 0 {
            first_batch_end = writer.get_ref().len();
        }
    }
    writer.finish().unwrap();
    (writer.into_inner().unwrap(), first_batch_end)
}

#[test]
fn stream_fold_consumes_before_reading_the_next_frame() {
    use std::cell::Cell;
    struct Gated {
        wire: Vec<u8>,
        pos: usize,
        boundary: usize,
        first_batch_seen: Rc<Cell<bool>>,
    }
    impl Read for Gated {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let end = if self.first_batch_seen.get() {
                self.wire.len()
            } else {
                self.boundary
            };
            if end == self.pos && !self.first_batch_seen.get() {
                return Err(io::Error::other("reader requested second frame too early"));
            }
            let n = out.len().min(end - self.pos).min(17);
            out[..n].copy_from_slice(&self.wire[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }
    let (wire, boundary) = ipc_stream(2, 2);
    let byte_len = Some(wire.len() as u64);
    let first_batch_seen = Rc::new(Cell::new(false));
    let source = Gated {
        wire,
        pos: 0,
        boundary,
        first_batch_seen: first_batch_seen.clone(),
    };
    let fields = schema(&[("id", Type::Prim(Prim::Z))]);
    let mut rows = Vec::new();
    fold_stream(
        OpenedInput {
            reader: Box::new(source),
            byte_len,
        },
        "gated",
        &fields,
        |value| {
            let V::Table(batch) = value else {
                panic!("expected checked batch")
            };
            rows.extend(batch.iter().map(|value| repr(&value)));
            first_batch_seen.set(rows.len() >= 2);
            Ok(Continue(()))
        },
    )
    .unwrap();
    assert_eq!(rows, ["{id := 0}", "{id := 1}", "{id := 2}", "{id := 3}"]);
}

#[test]
fn stream_fold_bounds_memory_and_reports_late_errors_in_order() {
    let (wire, _) = ipc_stream(128, 96);
    let options = super::super::RuntimeOptions {
        resources: super::super::ResourcePolicy {
            max_memory: 64 * 1024,
            ..Default::default()
        },
        ..Default::default()
    };
    let _scope = resources::enter(options).unwrap();
    assert!(wire.len() > resources::limits().max_memory);
    let fields = schema(&[("id", Type::Prim(Prim::Z))]);
    let mut count = 0;
    let byte_len = Some(wire.len() as u64);
    fold_stream(
        OpenedInput {
            reader: Box::new(Cursor::new(wire)),
            byte_len,
        },
        "larger-than-live-memory",
        &fields,
        |value| {
            let V::Table(batch) = value else {
                panic!("expected checked batch")
            };
            count += batch.len();
            Ok(Continue(()))
        },
    )
    .unwrap();
    assert_eq!(count, 128 * 96);
    assert_eq!(
        resources::available_memory(),
        resources::limits().max_memory
    );

    let (mut wire, boundary) = ipc_stream(2, 2);
    wire.truncate(boundary);
    wire.extend_from_slice(&[255, 255]);
    let open = || OpenedInput {
        reader: Box::new(Cursor::new(wire.clone())),
        byte_len: None,
    };
    let mut count = 0;
    assert!(matches!(
        fold_stream(open(), "truncated", &fields, |_| { count += 1; Ok(Continue(())) }),
        Err(Fault::Invalid(d)) if d.contains("truncated")
    ));
    assert_eq!(count, 1);
    assert!(matches!(
        fold_stream(open(), "truncated", &fields, |_| Err(Fault::Range("callback stopped".into()))),
        Err(Fault::Range(d)) if d == "callback stopped"
    ));
    assert!(matches!(
        fold_stream(OpenedInput {
            reader: Box::new(Cursor::new(b"ARROW1".to_vec())),
            byte_len: None,
        }, "file", &fields, |_| unreachable!()),
        Err(Fault::Schema(d)) if d.contains("not an IPC file")
    ));
}

#[test]
fn cumulative_binary_reads_and_writes_debit_wire_once() {
    use crate::hir_eval::io_budget::{metrics, IoLimits, Scope};
    let schema = schema(&[("id", Type::Prim(Prim::Z))]);
    let V::Table(table) = Table::from_rows(
        [record(&[("id", int(17))]), record(&[("id", int(29))])].into(),
        schema.clone(),
    ) else {
        unreachable!()
    };
    for format in [Format::Arrow, Format::Parquet] {
        let mut raw = Vec::new();
        write(format, &mut raw, "bare", &table).unwrap();
        let n = raw.len() as u64;
        IoLimits {
            max_input_bytes: Some(2 * n - 1),
            max_output_bytes: Some(2 * n - 1),
        }
        .during(|| {
            let _scope = Scope::enter();
            let mut opened = Source(raw.clone(), Some(n));
            let result = read(format, &mut opened, "one", &schema).unwrap();
            let V::Table(read_table) = result else {
                unreachable!()
            };
            assert_eq!(read_table.len(), 2);
            assert_eq!(metrics().input_bytes, n);
            assert!(matches!(
                read(format, &mut opened, "two", &schema),
                Err(Fault::Resource(detail)) if detail == "runtime input byte limit exceeded"
            ));
            assert_eq!(metrics().input_bytes, 2 * n - 1);

            let mut out = Vec::new();
            write(format, &mut out, "one", &table).unwrap();
            assert_eq!(out.len() as u64, n);
            assert_eq!(metrics().output_bytes, n);
            let mut refused = Vec::new();
            assert!(matches!(
                write(format, &mut refused, "two", &table),
                Err(Fault::Resource(detail)) if detail == "runtime output byte limit exceeded"
            ));
            assert!(refused.len() < raw.len());
            assert_eq!(metrics().output_bytes, n + refused.len() as u64);
        });
    }
}

#[test]
fn folded_ipc_quota_is_raw_wire_not_replayed_decoder_bytes() {
    use crate::hir_eval::io_budget::{metrics, IoLimits, Scope};
    let schema = schema(&[("id", Type::Prim(Prim::Z))]);
    let (raw, _) = ipc_stream(2, 2);
    let bytes = raw.len() as u64;
    for available in [bytes, bytes - 1] {
        IoLimits { max_input_bytes: Some(available), max_output_bytes: None }.during(|| {
            let _scope = Scope::enter();
            let mut seen = 0;
            let result = fold_stream(
                OpenedInput { reader: Box::new(Cursor::new(raw.clone())), byte_len: None },
                "stream",
                &schema,
                |_| {
                    seen += 1;
                    Ok(Continue(()))
                },
            );
            assert_eq!(seen, 2);
            if available == bytes {
                result.unwrap();
            } else {
                assert!(matches!(
                    result, Err(Fault::Resource(detail)) if detail == "runtime input byte limit exceeded"
                ));
            }
            assert_eq!(metrics().input_bytes, available);
        });
    }
}

#[derive(Debug, Default, Eq, PartialEq)]
struct FoldTrace {
    opened: usize,
    closed_at: Vec<usize>,
    released: usize,
    eof_probes: usize,
}

struct FoldHost {
    wire: Rc<[u8]>,
    trace: Rc<std::cell::RefCell<FoldTrace>>,
    cancel_at: Option<(usize, crate::CancellationToken)>,
    fail_open: bool,
}

impl FoldHost {
    fn new(wire: &[u8]) -> Self {
        Self {
            wire: wire.into(),
            trace: Default::default(),
            cancel_at: None,
            fail_open: false,
        }
    }
}

struct FoldReader {
    wire: Rc<[u8]>,
    trace: Rc<std::cell::RefCell<FoldTrace>>,
    cancel_at: Option<(usize, crate::CancellationToken)>,
    position: usize,
}

impl Drop for FoldReader {
    fn drop(&mut self) {
        self.trace.borrow_mut().closed_at.push(self.position);
    }
}

impl Read for FoldReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let start = self.position;
        // The host can deliver short reads; no read prefetches into another frame.
        let n = out.len().min(self.wire.len() - start).min(17);
        if n == 0 {
            self.trace.borrow_mut().eof_probes += 1;
        }
        self.position += n;
        out[..n].copy_from_slice(&self.wire[start..self.position]);
        if let Some((boundary, token)) = &self.cancel_at {
            if self.position >= *boundary {
                token.cancel();
            }
        }
        Ok(n)
    }
}

impl RuntimeInput for FoldHost {
    fn open(&mut self, path: &str) -> io::Result<OpenedInput> {
        assert_eq!(path, "inline-fixture.arrow");
        if self.fail_open {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        self.trace.borrow_mut().opened += 1;
        let trace = self.trace.clone();
        Ok(OpenedInput::scoped(
            FoldReader {
                wire: self.wire.clone(),
                trace: self.trace.clone(),
                position: 0,
                cancel_at: self.cancel_at.clone(),
            },
            Some(self.wire.len() as u64),
            move || {
                let mut trace = trace.borrow_mut();
                trace.released += 1;
                assert_eq!(trace.closed_at.len(), trace.released);
            },
        ))
    }
}

struct FoldSink {
    bytes: Vec<u8>,
    trace: Rc<std::cell::RefCell<FoldTrace>>,
}

impl Write for FoldSink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // The source must be closed before the caller observes the outcome.
        let trace = self.trace.borrow();
        assert_eq!(trace.opened, trace.closed_at.len());
        assert_eq!(trace.opened, trace.released);
        self.bytes.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const FOLD_UNTIL: &str = r#"
<< "arrow" : ipc
row :: { id:z }
step(a:z, batch:#row):(z,b) := (UPDATE, KEEP)
chosen : s -> z -> (z -> #row -> (z,b)) -> !(z^dataerr) := &ipc.fold_until
limited := @ chosen "inline-fixture.arrow"
direct := ipc.fold_until "inline-fixture.arrow" 10z &step
indirect := @ (@ limited 10z) &step
"#;

fn fold_hir(update: &str, keep: &str, suffix: &str) -> crate::hir::HirProgram {
    use crate::semantic::{prepare, Mode};
    let source = FOLD_UNTIL.replace("UPDATE", update).replace("KEEP", keep) + suffix;
    let ast = crate::parser::parse(&source).unwrap();
    prepare(&ast, Mode::Script).unwrap().hir().clone()
}

fn run_fold_host(
    hir: &crate::hir::HirProgram,
    host: &mut FoldHost,
    optimize: bool,
) -> std::result::Result<(Vec<u8>, crate::ResourceMetrics), crate::Error> {
    let mut sink = FoldSink {
        bytes: Vec::new(),
        trace: host.trace.clone(),
    };
    let (_, metrics) = crate::hir_eval::run_with_host_resource_metrics(
        hir,
        host,
        &mut io::empty(),
        &[],
        &mut sink,
        crate::RuntimeOptions {
            optimize,
            ..Default::default()
        },
    )?;
    Ok((sink.bytes, metrics))
}

fn fold_test_modes() -> impl Iterator<Item = (crate::ExecutionBackend, bool)> {
    use crate::ExecutionBackend::{Hir, Vm};
    let backends: &[_] = if cfg!(feature = "vm-only-qualification") {
        &[Vm]
    } else {
        &[Hir, Vm]
    };
    [false, true].into_iter().flat_map(move |optimize| {
        backends
            .iter()
            .copied()
            .map(move |backend| (backend, optimize))
    })
}

#[test]
fn arrow_fold_until_stops_after_the_current_frame_and_reopens_on_every_force() {
    use crate::hir_eval::io_budget::IoLimits;

    let (mut wire, boundary) = ipc_stream(2, 2);
    wire.truncate(boundary);
    wire.extend([255, 255]); // The following frame would report truncated.
    let update = "+ a (+/ .id batch)";
    let unforced = fold_hir(update, "0b", "");
    let force = fold_hir(
        update,
        "0b",
        "\n!^ =>\n    ! print (! direct)\n    ! print (! indirect)\n    ! print (! direct)\n",
    );
    for (backend, optimize) in fold_test_modes() {
        backend.during(|| {
            let mut host = FoldHost::new(&wire);
            let (out, metrics) = run_fold_host(&unforced, &mut host, optimize).unwrap();
            assert!(out.is_empty());
            assert_eq!(metrics.input_bytes, 0);
            assert_eq!(host.trace.borrow().opened, 0);
            assert_eq!(host.trace.borrow().released, 0);

            let (out, metrics) = IoLimits {
                max_input_bytes: Some(3 * boundary as u64),
                max_output_bytes: None,
            }
            .during(|| run_fold_host(&force, &mut host, optimize))
            .unwrap();
            assert_eq!(out, b"ok 11\nok 11\nok 11\n");
            assert_eq!(metrics.input_bytes, 3 * boundary as u64);
            let trace = host.trace.borrow();
            assert_eq!(trace.opened, 3);
            assert_eq!(trace.closed_at, [boundary; 3]);
            assert_eq!(trace.eof_probes, 0);

            let mut host = FoldHost::new(&wire);
            let error = IoLimits {
                max_input_bytes: Some(boundary as u64 - 1),
                max_output_bytes: None,
            }
            .during(|| run_fold_host(&force, &mut host, optimize))
            .unwrap_err();
            assert_eq!(error.message, "R0001: runtime input byte limit exceeded");
            // The metered reader may inspect one rejected byte at the quota.
            assert_eq!(host.trace.borrow().closed_at, [boundary]);
            assert_eq!(host.trace.borrow().released, 1);
        });
    }
}

#[test]
fn arrow_fold_until_keeps_demanded_faults_in_authored_order_and_closes() {
    let (mut wire, boundary) = ipc_stream(2, 2);
    wire.truncate(boundary);
    wire.extend([255, 255]);
    let force = "\n!^ =>\n    ! print (! direct)\n";
    // A previous invalid frame remains typed and precedes even a callback
    // that would have failed fatally with a successfully decoded batch.
    let faulting = fold_hir("// a 0z", "0b", force);
    let demanding = fold_hir("+ a (+/ .id batch)", "1b", force);
    for (backend, optimize) in fold_test_modes() {
        backend.during(|| {
            for (hir, bytes) in [
                (&faulting, &wire[..boundary - 1]),
                (&demanding, wire.as_slice()),
            ] {
                let mut host = FoldHost::new(bytes);
                let (out, metrics) = run_fold_host(hir, &mut host, optimize).unwrap();
                let out = String::from_utf8(out).unwrap();
                assert!(
                    out.starts_with("err invaliddata") && out.contains("truncated"),
                    "{out}"
                );
                assert_eq!(metrics.input_bytes, bytes.len() as u64);
                assert_eq!(host.trace.borrow().closed_at, [bytes.len()]);
            }

            let mut host = FoldHost::new(&wire);
            let error = run_fold_host(&faulting, &mut host, optimize).unwrap_err();
            assert!(error.message.contains("division by zero"));
            assert_eq!(host.trace.borrow().closed_at, [boundary]);
            assert_eq!(host.trace.borrow().released, 1);

            let (complete, _) = ipc_stream(2, 2);
            let mut host = FoldHost::new(&complete);
            let (out, _) = run_fold_host(&demanding, &mut host, optimize).unwrap();
            assert_eq!(out, b"ok 16\n");
            assert_eq!(host.trace.borrow().closed_at, [complete.len()]);

            let (empty, _) = ipc_stream(0, 2);
            let mut host = FoldHost::new(&empty);
            let (out, _) = run_fold_host(&faulting, &mut host, optimize).unwrap();
            assert_eq!(out, b"ok 10\n"); // Never calls the callback for empty batches.
            assert_eq!(host.trace.borrow().closed_at, [empty.len()]);
        });
    }
}

#[test]
fn arrow_fold_until_cancellation_is_fatal_and_drops_the_open_reader() {
    let (wire, boundary) = ipc_stream(2, 2);
    let hir = fold_hir("// a 0z", "0b", "\n!^ =>\n    ! print (! direct)\n");
    for (backend, optimize) in fold_test_modes() {
        let mut host = FoldHost::new(&wire);
        let token = crate::CancellationToken::new();
        host.cancel_at = Some((boundary, token.clone()));
        let mut out = Vec::new();
        let error = backend
            .during(|| {
                crate::hir_eval::run_with_host_cancellation(
                    &hir,
                    &mut host,
                    &mut io::empty(),
                    &[],
                    &mut out,
                    crate::RuntimeOptions {
                        optimize,
                        ..Default::default()
                    },
                    &token,
                )
            })
            .unwrap_err();
        // Observe the signal at the host read boundary before entering F.
        assert_eq!(error.message, "R0001: execution cancelled");
        assert!(out.is_empty());
        assert_eq!(host.trace.borrow().closed_at, [boundary]);
        assert_eq!(host.trace.borrow().released, 1);
    }
}

#[test]
fn scoped_arrow_failed_acquisition_creates_no_release_obligation() {
    let hir = fold_hir("// a 0z", "0b", "\n!^ =>\n    ! print (! direct)\n");
    for (backend, optimize) in fold_test_modes() {
        let mut host = FoldHost::new(&[]);
        host.fail_open = true;
        let (out, metrics) = backend
            .during(|| run_fold_host(&hir, &mut host, optimize))
            .unwrap();
        assert!(String::from_utf8(out).unwrap().starts_with("err dataio"));
        assert_eq!(metrics.input_bytes, 0);
        let trace = host.trace.borrow();
        assert_eq!(trace.opened, 0);
        assert_eq!(trace.released, 0);
        assert!(trace.closed_at.is_empty());
    }
}

#[test]
fn arrow_fold_forces_a_full_stream_directly_and_through_action_map() {
    let syntax = crate::parser::parse(
        r#"
<< arrow
<< act
row :: { id:z }
add(total:z, batch:#row):z := + total (+/ .id batch)
keep(value:(z^dataerr)):z^dataerr := value
pending := arrow.fold "inline-fixture.arrow" 10z &add
mapped := act.map &keep pending
!^ =>
    ! print (! pending)
    ! print (! mapped)
"#,
    )
    .unwrap();
    let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
    let (wire, _) = ipc_stream(2, 2);
    let mut work_by_policy = [None, None];
    for (backend, optimize) in fold_test_modes() {
        let mut host = FoldHost::new(&wire);
        let mut sink = FoldSink {
            bytes: Vec::new(),
            trace: host.trace.clone(),
        };
        let (exit, execution, logical) = backend
            .during(|| {
                prepared.run_with_host_execution_metrics(
                    &mut host,
                    &mut io::empty(),
                    &[],
                    &mut sink,
                    crate::RuntimeOptions {
                        optimize,
                        ..Default::default()
                    },
                    true,
                )
            })
            .unwrap_or_else(|error| panic!("{backend:?}: {error}"));
        assert_eq!(exit.status, 0);
        assert_eq!(sink.bytes, b"ok 16\nok 16\n");
        let work = logical.unwrap().work_units;
        assert_eq!(
            work,
            *work_by_policy[usize::from(optimize)].get_or_insert(work)
        );
        let trace = host.trace.borrow();
        assert_eq!(trace.opened, 2);
        assert_eq!(trace.closed_at, [wire.len(); 2]);
        assert_eq!(trace.released, 2);
        if backend == crate::ExecutionBackend::Vm {
            assert_eq!(execution.vm_owned_data_folds, 2);
            assert_eq!(execution.vm_data_fold_publications, 2);
            assert_eq!(execution.vm_data_fold_callback_entries, 8);
            assert_eq!(execution.vm_data_fold_callback_returns, 8);
            assert_eq!(execution.hir_dispatches, 0);
            assert_eq!(execution.hir_fallback_dispatches, 0);
            assert_eq!(execution.hir_root_action_entries, 0);
        }
    }
}

#[cfg(not(feature = "vm-only-qualification"))]
#[test]
fn arrow_fold_work_and_cancel_limits_close_the_same_read_prefix() {
    use crate::{
        hir_eval::cancellation::during_poll_countdown,
        ExecutionBackend::{Hir, Vm},
    };

    let hir = fold_hir(
        "+ a (+/ .id batch)",
        "1b",
        "\n!^ =>\n    ! print (! direct)\n    ! print (! indirect)\n",
    );
    let (wire, _) = ipc_stream(2, 2);
    for optimize in [false, true] {
        let run = |backend: crate::ExecutionBackend, work, polls| {
            let mut host = FoldHost::new(&wire);
            let mut stdout = Vec::new();
            let token = crate::CancellationToken::new();
            let mut options = crate::RuntimeOptions {
                optimize,
                ..Default::default()
            };
            options.resources.max_work = work;
            let mut invoke = || {
                backend
                    .during(|| {
                        crate::hir_eval::run_with_host_cancellation(
                            &hir,
                            &mut host,
                            &mut io::empty(),
                            &[],
                            &mut stdout,
                            options,
                            &token,
                        )
                    })
                    .map(|exit| exit.status)
            };
            let result = if let Some(polls) = polls {
                during_poll_countdown(polls, invoke)
            } else {
                invoke()
            };
            let trace = std::mem::take(&mut *host.trace.borrow_mut());
            (result, stdout, trace)
        };
        let reference = run(Hir, 1_000_000, None);
        assert_eq!(reference.0, Ok(0));
        assert_eq!(run(Vm, 1_000_000, None), reference);
        assert!((1..1024).any(|work| {
            let expected = run(Hir, work, None);
            assert_eq!(
                run(Vm, work, None),
                expected,
                "optimize={optimize}, work={work}"
            );
            expected == reference
        }));
        assert!((0..1024).any(|polls| {
            let expected = run(Hir, 1_000_000, Some(polls));
            assert_eq!(
                run(Vm, 1_000_000, Some(polls)),
                expected,
                "optimize={optimize}, poll={polls}"
            );
            expected == reference
        }));
    }
}

#[test]
fn paired_finalization_distinguishes_user_cleanup_from_fatal_host_release() {
    use crate::semantic::{prepare_modules, Mode};

    let source = r#"
<< "./bracket.flx" : scope
<< arrow
row :: { id: z }
update(acc: z, rows: #row): (z, b) := (+ acc (+/ (.id rows)), 0b)

outer : !(z ^ s) := ! =>
    stamp := ! print "open outer"
    ^1 4z
inner(r: z): !(z ^ s) := ! =>
    stamp := ! print "open inner"
    ^1 7z
use_pair(r: z, s: z): !(z ^ dataerr) :=
    arrow.fold_until "inline-fixture.arrow" (+ r s) &update
close_inner(r: z, s: z): !(() ^ s) := ! =>
    stamp := ! print "close inner"
    ^1 ()
close_outer(r: z): !(() ^ s) := ! =>
    stamp := ! print "close outer"
    ^1 ()

pending := scope.bracket_pair outer &inner &use_pair &close_inner &close_outer
!^ =>
    ! print "constructed"
    ! print (! pending)
"#;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples/modules/effects/virtual-custodia-pair.flx");
    let loaded = crate::modules::load_virtual(root, source).unwrap();
    let prepared = prepare_modules(&loaded.program, Mode::Script, &loaded.module_inputs).unwrap();
    let (wire, boundary) = ipc_stream(2, 2);

    for optimize in [false, true] {
        let options = crate::RuntimeOptions {
            optimize,
            ..Default::default()
        };
        let prefix = b"constructed\nopen outer\nopen inner\n";
        let complete = b"constructed\nopen outer\nopen inner\nclose inner\nclose outer\nok 12\n";
        let mut done = FoldHost::new(&wire);
        let (out, _) = run_fold_host(prepared.hir(), &mut done, optimize).unwrap();
        assert_eq!(out, complete);
        assert_eq!(done.trace.borrow().closed_at, [boundary]);
        assert_eq!(done.trace.borrow().released, 1);

        let mut missing = FoldHost::new(&wire);
        missing.fail_open = true;
        let (out, _) = run_fold_host(prepared.hir(), &mut missing, optimize).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("constructed\nopen outer\nopen inner\nclose inner\nclose outer\n"));
        assert!(text.contains("primary_failed dataio"), "{text}");
        assert_eq!(missing.trace.borrow().released, 0);

        let mut cancelled = FoldHost::new(&wire);
        let token = crate::CancellationToken::new();
        cancelled.cancel_at = Some((boundary, token.clone()));
        let mut sink = FoldSink {
            bytes: Vec::new(),
            trace: cancelled.trace.clone(),
        };
        let error = prepared
            .run_with_host_cancellation(
                &mut cancelled,
                &mut io::empty(),
                &[],
                &mut sink,
                options,
                &token,
            )
            .unwrap_err();
        assert_eq!(error.message, "R0001: execution cancelled");
        assert_eq!(sink.bytes, prefix);
        let trace = cancelled.trace.borrow();
        assert_eq!(trace.opened, 1);
        assert_eq!(trace.closed_at, [boundary]);
        assert_eq!(trace.released, 1);
    }
}
