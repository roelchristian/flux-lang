//! Effect construction and typed recoverable failures in the standard library.
use super::{
    check_write_cell, error, exact_binary, exact_i128, invariant, read_cell, read_memory_cell,
    repr, resources, succeeded, wide, write_cell, Action, CoreOp, Domain, Eval, Failure,
    HirProgram, ResourcePolicy, Span, Table, TableSchema, Type, VariantValue, DIV_BY_ZERO, R, V,
};
use crate::{
    csv::{self, CsvFault, CsvFaultKind, RuntimeInput},
    hir_eval::{
        decimal::COEFFICIENT_LIMIT, phase_detail::host_io, resources::SharedValues, value::Text,
    },
    host_fault::{FileFault, IoFault, IoKind},
    standard_errors,
};
use std::{
    io::{ErrorKind, Write},
    rc::Rc,
};

fn string(s: impl AsRef<str>, span: Span) -> R<V> {
    Text::copy(s.as_ref())
        .map(V::String)
        .map_err(|why| error(span, why))
}

fn natural(n: usize) -> V {
    exact_i128(n as i128, Domain::Natural)
}

pub(super) fn variant(
    program: &HirProgram,
    owner: &str,
    name: &str,
    fields: Vec<V>,
    span: Span,
) -> R<V> {
    let descriptor = standard_errors::lookup(owner, name)
        .ok_or_else(|| invariant(span, format!("unknown standard constructor {owner}.{name}")))?;
    if descriptor.payload.len() != fields.len() {
        return Err(invariant(
            span,
            format!("wrong field count for standard constructor {owner}.{name}"),
        ));
    }
    let constructor = program.standard_constructor(owner, name).ok_or_else(|| {
        error(
            span,
            format!("standard constructor {owner}.{name} missing from HIR"),
        )
    })?;
    let depth = crate::hir_eval::value::depth::nominal_depth(&fields, || Ok(()))?
        .ok_or_else(|| invariant(span, "unexpected recursive standard error payload"))?;
    Ok(V::Variant(Rc::new(VariantValue {
        constructor,
        name: Rc::from(name),
        depth,
        fields: fields.into(),
    })))
}

pub(super) fn failure(payload: V, origin: Span, diagnostic: Option<String>) -> V {
    V::Outcome(Err(Failure::new(Rc::new(payload), origin, diagnostic)))
}

fn io_payload(program: &HirProgram, fault: &IoFault, span: Span) -> R<V> {
    variant(
        program,
        "ioerr",
        fault.kind.constructor(),
        vec![string(&fault.payload, span)?],
        span,
    )
}

pub(super) fn on_io(program: &HirProgram, r: Result<V, IoFault>, span: Span) -> R<V> {
    match r {
        Ok(v) => Ok(succeeded(v)),
        Err(e) => Ok(failure(
            io_payload(program, &e, span)?,
            span,
            Some(e.diagnostic),
        )),
    }
}

enum CsvFailure {
    Io(IoFault),
    Resource(&'static str),
    Format(CsvFault),
    Cell {
        row: usize,
        column: String,
        raw: String,
        detail: String,
    },
    Shape(&'static str),
}

impl From<FileFault> for CsvFailure {
    fn from(fault: FileFault) -> Self {
        match fault {
            FileFault::Io(fault) => Self::Io(fault),
            FileFault::Stop(stop) => Self::Resource(stop.message()),
        }
    }
}

impl From<csv::CsvWireFault> for CsvFailure {
    fn from(fault: csv::CsvWireFault) -> Self {
        match fault {
            csv::CsvWireFault::File(fault) => fault.into(),
            csv::CsvWireFault::Format(fault) => Self::Format(fault),
        }
    }
}

fn on_csv(program: &HirProgram, result: Result<V, CsvFailure>, span: Span) -> R<V> {
    let (value, diagnostic) = match result {
        Ok(v) => return Ok(succeeded(v)),
        Err(CsvFailure::Resource(why)) => return Err(error(span, why)),
        Err(CsvFailure::Io(fault)) => {
            let payload = io_payload(program, &fault, span)?;
            (
                variant(program, "csverr", "fileerr", vec![payload], span)?,
                fault.diagnostic,
            )
        }
        Err(CsvFailure::Format(fault)) => {
            let (name, value) = match fault.kind {
                CsvFaultKind::Header(s) => ("header", string(s, span)?),
                CsvFaultKind::Duplicate(s) => ("duplicate", string(s, span)?),
                CsvFaultKind::Absent(s) => ("absent", string(s, span)?),
                CsvFaultKind::Row(n) => ("rowerr", natural(n)),
            };
            (
                variant(program, "csverr", name, vec![value], span)?,
                fault.diagnostic,
            )
        }
        Err(CsvFailure::Cell {
            row,
            column,
            raw,
            detail,
        }) => {
            let context = format!("CSV row {row}, column {column}: {detail}");
            (
                variant(
                    program,
                    "csverr",
                    "cellerr",
                    vec![natural(row), string(column, span)?, string(raw, span)?],
                    span,
                )?,
                context,
            )
        }
        Err(CsvFailure::Shape(error)) => (
            variant(
                program,
                "csverr",
                "header",
                vec![string(error, span)?],
                span,
            )?,
            error.to_owned(),
        ),
    };
    Ok(failure(value, span, Some(diagnostic)))
}

fn csv_read(
    input: &mut dyn RuntimeInput,
    path: &str,
    schema: Option<&Rc<TableSchema>>,
) -> Result<V, CsvFailure> {
    let data = csv::read041_with_input(input, path)?;
    let Some(schema) = schema else {
        let cells = csv::decode041(&data).map_err(CsvFailure::Format)?;
        return SharedValues::try_build(
            cells.len(),
            cells.into_iter().map(|row| {
                SharedValues::try_build(
                    row.len(),
                    row.into_iter().map(|cell| {
                        Text::adopt(cell)
                            .map(V::String)
                            .map_err(CsvFailure::Resource)
                    }),
                    CsvFailure::Resource,
                )
                .map(V::Sequence)
            }),
            CsvFailure::Resource,
        )
        .map(V::Sequence);
    };
    csv_decode_typed(&data, schema, false)
}

fn csv_decode_typed(
    data: &str,
    schema: &Rc<TableSchema>,
    in_memory: bool,
) -> Result<V, CsvFailure> {
    let TableSchema::Named(names) = schema.as_ref() else {
        return Err(CsvFailure::Shape(
            "typed CSV read requires a named row schema",
        ));
    };
    let header: Vec<_> = names.iter().map(|(name, _)| name.clone()).collect();
    let grid = csv::checked_typed_grid(data, &header).map_err(CsvFailure::Format)?;
    if in_memory {
        let max_elements = resources::limits().max_elements;
        if grid.len() > max_elements || names.len() > max_elements {
            return Err(CsvFailure::Resource(
                "CSV result exceeds the collection limit",
            ));
        }
        // Charge the validated grid once, regardless of whether the physical
        // column layout can be admitted or we fall back to row storage.
        csv_codec_work(grid.len().saturating_mul(names.len()))?;
    }
    let decode = |row, slot: usize| {
        let (name, ty) = &names[slot];
        let raw = grid.cell(row, slot);
        if in_memory {
            crate::hir_eval::cancellation::poll().map_err(CsvFailure::Resource)?;
        }
        let cell = if in_memory {
            read_memory_cell(raw, ty)
        } else {
            read_cell(raw, ty)
        };
        cell.map_err(|detail| {
            if detail == resources::TRACKED_MEMORY_LIMIT
                || in_memory
                    && matches!(
                        detail,
                        wide::RESOURCE
                            | COEFFICIENT_LIMIT
                            | resources::WORK_LIMIT
                            | crate::hir_eval::cancellation::CANCELLED
                    )
            {
                CsvFailure::Resource(detail)
            } else {
                CsvFailure::Cell {
                    row: row + 2,
                    column: name.clone(),
                    raw: raw.to_owned(),
                    detail: detail.to_owned(),
                }
            }
        })
    };
    match Table::from_checked_cells(schema.clone(), grid.len(), decode) {
        Some(Err(CsvFailure::Resource(resources::TRACKED_MEMORY_LIMIT))) | None => (),
        Some(result) => return result,
    }
    // Physical layout admission may fail (or a wide exact value may need
    // more storage). Decode from the already validated input without
    // reopening it, preserving the original row-backed observable behavior.
    let rows = match SharedValues::try_build(
        grid.len(),
        (0..grid.len()).map(|i| {
            SharedValues::try_build_named(
                names.len(),
                names.iter().map(|(name, _)| name.len()),
                names
                    .iter()
                    .enumerate()
                    .map(|(slot, (name, _))| Ok((name.as_str().into(), decode(i, slot)?))),
                CsvFailure::Resource,
            )
            .map(V::named_record)
        }),
        CsvFailure::Resource,
    ) {
        Err(failure @ CsvFailure::Resource(reason))
            if !matches!(
                reason,
                wide::RESOURCE
                    | COEFFICIENT_LIMIT
                    | resources::WORK_LIMIT
                    | crate::hir_eval::cancellation::CANCELLED
            ) =>
        {
            // A physical layout rejection must not replace a typed cell
            // fault. The checked grid already bounds this ordered walk, no
            // file is reopened, and at most one decoded cell stays live.
            // A real per-value resource failure still stops the walk.
            for row in 0..grid.len() {
                for slot in 0..names.len() {
                    decode(row, slot)?;
                }
            }
            return Err(failure);
        }
        result => result?,
    };
    Ok(Table::from_rows(rows, schema.clone()))
}

fn csv_codec_work(units: usize) -> Result<(), CsvFailure> {
    crate::hir_eval::cancellation::poll().map_err(CsvFailure::Resource)?;
    resources::charge_native_work(units).map_err(CsvFailure::Resource)
}

fn csv_cells(path: Option<&str>, value: &V) -> Result<(Vec<Vec<String>>, usize), CsvFailure> {
    let V::Table(table) = value else {
        return Err(CsvFailure::Shape("CSV write expects a table"));
    };
    let TableSchema::Named(fields) = table.schema().as_ref() else {
        return Err(CsvFailure::Shape(
            "CSV write requires a table with named columns",
        ));
    };
    let mut size = csv::CsvWireSize::new(path, table.len().saturating_add(1), fields.len());
    let mut cells = Vec::new();
    size.row()?;
    if path.is_none() {
        csv_codec_work(fields.len())?;
    }
    let mut header = Vec::new();
    for (slot, (name, _)) in fields.iter().enumerate() {
        size.field(name, 0, slot)?;
        if size.staging() {
            header.push(name.clone());
        }
    }
    if size.staging() {
        cells.push(header);
    }
    for i in 0..table.len() {
        size.row()?;
        if path.is_none() {
            csv_codec_work(fields.len())?;
        }
        if !size.staging() {
            cells.clear();
        }
        let row = if table.columnar() {
            None
        } else {
            match table.get(i) {
                Some(V::Record(row)) => Some(row),
                _ => return Err(CsvFailure::Shape("CSV write requires record rows")),
            }
        };
        let mut cells_in_row = Vec::new();
        for (slot, (name, _)) in fields.iter().enumerate() {
            let missing = || CsvFailure::Cell {
                row: i + 2,
                column: name.clone(),
                raw: String::new(),
                detail: "record does not contain the schema field".to_owned(),
            };
            let projected;
            let cell = if let Some(row) = &row {
                row.iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, v)| v)
                    .ok_or_else(missing)?
            } else {
                projected = table.cell(i, slot).ok_or_else(missing)?;
                &projected
            };
            let fault = |detail: &str| CsvFailure::Cell {
                row: i + 2,
                column: name.clone(),
                raw: match cell {
                    V::Optional(Some(v)) => repr(v),
                    v => repr(v),
                },
                detail: detail.to_owned(),
            };
            if !size.staging() {
                check_write_cell(cell).map_err(fault)?;
                continue;
            }
            let rendered = write_cell(cell).map_err(fault)?;
            size.field(&rendered, i + 1, slot)?;
            if size.staging() {
                cells_in_row.push(rendered.into_owned());
            } else {
                cells_in_row.clear();
                cells.clear();
            }
        }
        if size.staging() {
            cells.push(cells_in_row);
        }
    }
    let bytes = size.finish()?;
    Ok((cells, bytes))
}

fn csv_write(path: &str, value: &V) -> Result<V, CsvFailure> {
    let (cells, _) = csv_cells(Some(path), value)?;
    csv::write041(path, &cells)?;
    Ok(V::Unit)
}

pub(super) fn csv_decode(
    program: &HirProgram,
    data: &str,
    schema: &Rc<TableSchema>,
    span: Span,
) -> R<V> {
    on_csv(
        program,
        (|| {
            csv::check_memory_input(data).map_err(CsvFailure::Format)?;
            csv_codec_work(resources::byte_work(data.len()))?;
            csv_decode_typed(data, schema, true)
        })(),
        span,
    )
}

pub(super) fn csv_encode(program: &HirProgram, table: &V, span: Span) -> R<V> {
    on_csv(
        program,
        (|| {
            let (cells, bytes) = csv_cells(None, table)?;
            csv_codec_work(resources::byte_work(bytes))?;
            Text::build(bytes, |out| csv::encode_into(out, &cells))
                .map(V::String)
                .map_err(CsvFailure::Resource)
        })(),
        span,
    )
}

fn data_outcome(
    program: &HirProgram,
    result: Result<V, super::data_exchange::Fault>,
    span: Span,
) -> R<V> {
    use super::data_exchange::Fault::*;
    let (name, payload, description) = match result {
        Ok(value) => return Ok(succeeded(value)),
        Err(Resource(message)) => return Err(error(span, message)),
        Err(Io(fault)) => {
            let payload = io_payload(program, &fault, span)?;
            ("dataio", payload, fault.diagnostic)
        }
        Err(Schema(message)) => ("dataschema", string(&message, span)?, message),
        Err(Invalid(message)) => ("invaliddata", string(&message, span)?, message),
        Err(Range(message)) => ("datarange", string(&message, span)?, message),
    };
    Ok(failure(
        variant(program, "dataerr", name, vec![payload], span)?,
        span,
        Some(description),
    ))
}

fn write_data(
    format: super::data_exchange::Format,
    path: &str,
    table: &Table,
) -> Result<(), super::data_exchange::Fault> {
    use super::data_exchange::Fault;
    use std::{
        fs::{self, OpenOptions},
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };
    static SERIAL: AtomicU64 = AtomicU64::new(0);

    struct Pending(PathBuf);
    impl Drop for Pending {
        fn drop(&mut self) {
            let _ = host_io(|| std::fs::remove_file(&self.0));
        }
    }

    let destination = Path::new(path);
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let io_error = |e| Fault::Io(IoFault::system(path, e, true));
    let mut pending = None;
    for _ in 0..16 {
        let seq = SERIAL.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(".flux-data-{}-{seq}.tmp", std::process::id()));
        match host_io(|| {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
        }) {
            Ok(file) => {
                pending = Some((Pending(temporary), file));
                break;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io_error(e)),
        }
    }
    let Some((pending, file)) = pending else {
        return Err(Fault::Io(IoFault::details(
            IoKind::Write,
            path,
            "cannot create a temporary export".to_owned(),
        )));
    };
    // Close a successfully encoded private file before publishing it. Linking
    // in the same directory is atomic and refuses to overwrite any target.
    super::data_exchange::write(format, file, path, table)?;
    host_io(|| fs::hard_link(&pending.0, destination)).map_err(io_error)
}

fn fold_data(spec: &super::value::DataFold, eval: &mut Eval<'_>, span: Span) -> R<V> {
    use super::data_exchange::{fold_stream, Fault};
    use std::ops::ControlFlow::{Break, Continue};
    let opened = match host_io(|| eval.input.open(&spec.path)) {
        Ok(input) => input,
        Err(e) => {
            return data_outcome(
                eval.p,
                Err(Fault::Io(IoFault::system(&spec.path, e, false))),
                span,
            )
        }
    };
    let mut accumulator = spec.seed.clone();
    let mut stop = None;
    let callback_output = if spec.until {
        Type::Tuple(vec![
            spec.accumulator.clone(),
            Type::Prim(crate::types::Prim::B),
        ])
    } else {
        spec.accumulator.clone()
    };
    let callback_tail = Type::Fun(
        Box::new(spec.batch.clone()),
        Box::new(callback_output.clone()),
    );
    let result = fold_stream(opened, &spec.path, &spec.schema, |batch| {
        let step = |eval: &mut Eval<'_>| {
            if let V::Table(table) = &batch {
                eval.charge_work(table.len(), span)?;
            }
            let partial = eval.apply_unary(
                spec.callback.clone(),
                accumulator.clone(),
                spec.accumulator.clone(),
                callback_tail.clone(),
                span,
            )?;
            eval.apply_unary(
                partial,
                batch,
                spec.batch.clone(),
                callback_output.clone(),
                span,
            )
        };
        // The Boolean flag cannot retain an environment. Use the type of
        // the accumulator for the same reclamation policy as a plain fold.
        let value = match eval.stream_frame_scope(&spec.accumulator, step) {
            Ok(value) => value,
            Err(control) => {
                stop = Some(control);
                return Ok(Break(()));
            }
        };
        if spec.until {
            if let V::Tuple(items) = value {
                if let [next, V::Bool(keep_going)] = &items[..] {
                    accumulator = next.clone();
                    return Ok(if *keep_going { Continue(()) } else { Break(()) });
                }
            }
            stop = Some(invariant(
                span,
                "checked Arrow fold_until returned an invalid step",
            ));
            Ok(Break(()))
        } else {
            accumulator = value;
            Ok(Continue(()))
        }
    });
    if let Some(control) = stop {
        return Err(control);
    }
    data_outcome(eval.p, result.map(|()| accumulator), span)
}

pub(super) fn apply_action(action: &Action, eval: &mut Eval<'_>, span: Span) -> Option<R<V>> {
    use super::data_exchange::Format;
    use CoreOp::*;
    let (op, subject) = match action {
        Action::IoRead(path) => (IoRead, &**path),
        Action::IoExists(path) => (IoExists, &**path),
        Action::CsvRead(path, _) => (CsvRead, &**path),
        Action::DataRead(Format::Arrow, path, _) => (ArrowRead, &**path),
        Action::DataRead(Format::Parquet, path, _) => (ParquetRead, &**path),
        Action::DataFold(spec) => (
            if spec.until {
                ArrowFoldUntil
            } else {
                ArrowFold
            },
            &*spec.path,
        ),
        Action::IoWrite(path, _) => (IoWrite, &**path),
        Action::CsvWrite(path, _) => (CsvWrite, &**path),
        Action::DataWrite(Format::Arrow, path, _) => (ArrowWrite, &**path),
        Action::DataWrite(Format::Parquet, path, _) => (ParquetWrite, &**path),
        Action::IoPrint(_) => (IoPrint, "stdout"),
        Action::Library(..) | Action::Context(_) | Action::Block { .. } => return None,
    };
    let Some(effect) = op.native_host_effect() else {
        return Some(Err(invariant(span, "missing native host effect guard")));
    };
    if let Some(fault) = eval.capabilities.denial(effect.guard, subject) {
        return Some(match action {
            Action::CsvRead(..) | Action::CsvWrite(..) => {
                on_csv(eval.p, Err(CsvFailure::Io(fault)), span)
            }
            Action::DataRead(..) | Action::DataWrite(..) | Action::DataFold(_) => {
                data_outcome(eval.p, Err(super::data_exchange::Fault::Io(fault)), span)
            }
            _ => on_io(eval.p, Err(fault), span),
        });
    }
    if let Action::DataFold(spec) = action {
        Some(fold_data(spec, eval, span))
    } else {
        execute(action, eval.p, eval.input, eval.output, span)
    }
}

fn print_value(program: &HirProgram, output: &mut dyn Write, value: &V, span: Span) -> R<V> {
    use crate::hir_eval::{
        io_budget::{self, IoStop, MeteredWrite},
        value::display::script_line,
    };

    let size = |stop: IoStop| error(span, stop.message());
    let maximum = io_budget::remaining_output()
        .unwrap_or(u64::MAX)
        .checked_sub(1)
        .ok_or_else(|| size(IoStop::OutputLimit))?;
    let maximum = usize::try_from(maximum).unwrap_or(usize::MAX);
    let line = script_line(value, maximum, span)?;
    let total = line
        .as_bytes()
        .len()
        .checked_add(1)
        .ok_or_else(|| size(IoStop::OutputLimit))?;
    // No host publication before the whole line (including LF) is admitted.
    io_budget::check_output(total).map_err(size)?;
    let mut output = MeteredWrite::new(output);
    let result = output
        .write_all(line.as_bytes())
        .and_then(|()| output.write_all(b"\n"))
        .and_then(|()| output.flush());
    // A recoverable writer error no longer needs this staging allocation.
    drop(line);
    match result {
        Ok(()) => on_io(program, Ok(V::Unit), span),
        Err(fault) => {
            if let Some(stop) = IoStop::from_error(&fault) {
                return Err(size(stop));
            }
            on_io(
                program,
                Err(IoFault::details(
                    IoKind::Write,
                    "stdout",
                    format!("stdout: {fault}"),
                )),
                span,
            )
        }
    }
}

#[cfg(test)]
mod print_tests {
    use crate::{
        parser,
        semantic::{prepare, Mode},
    };
    use std::io::{self, Write};

    struct PartlyClosed {
        calls: Vec<Vec<u8>>,
        written: Vec<u8>,
        flushes: usize,
    }

    impl Write for PartlyClosed {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.calls.push(bytes.to_vec());
            let n = match self.calls.len() {
                1 | 2 => bytes.len(),
                3 => 2,
                _ => return Err(io::Error::new(io::ErrorKind::BrokenPipe, "partly closed")),
            };
            self.written.extend_from_slice(&bytes[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushes += 1;
            Ok(())
        }
    }

    #[test]
    fn print_writer_sees_complete_line_then_newline_and_typed_partial_error() {
        let source = r#"
<< "io"
err ::
    | sink s
!^ =>
    ^= ! io.print "before" =>
        writeerr path : ^: sink path
        e : ^: sink "unexpected"
    ^= ! io.print "abcdef" =>
        writeerr path : ^: sink path
        e : ^: sink "unexpected"
"#;
        let program = parser::parse(source).unwrap();
        let prepared = prepare(&program, Mode::Script).unwrap();
        let mut output = PartlyClosed {
            calls: Vec::new(),
            written: Vec::new(),
            flushes: 0,
        };
        let error = prepared.run_with_output(&mut output).unwrap_err();
        assert!(error.message.contains("sink stdout"), "{error:?}");
        assert_eq!(output.written, b"before\nab");
        assert_eq!(
            output.calls,
            [b"before".as_slice(), b"\n", b"abcdef", b"cdef"]
        );
        assert_eq!(output.flushes, 1);
    }
}

fn execute(
    action: &Action,
    program: &HirProgram,
    input: &mut dyn RuntimeInput,
    output: &mut dyn Write,
    span: Span,
) -> Option<R<V>> {
    Some(match action {
        Action::IoRead(path) => {
            match csv::read_text_with_input(input, path, "text", csv::TEXT_MAX_BYTES) {
                Ok(text) => Text::adopt(text)
                    .map(V::String)
                    .map(succeeded)
                    .map_err(|why| error(span, why)),
                Err(FileFault::Io(fault)) => on_io(program, Err(fault), span),
                Err(FileFault::Stop(stop)) => Err(error(span, stop.message())),
            }
        }
        Action::IoWrite(path, content) => {
            match csv::write_text(path, content, "text", csv::TEXT_MAX_BYTES) {
                Ok(()) => Ok(succeeded(V::Unit)),
                Err(FileFault::Io(fault)) => on_io(program, Err(fault), span),
                Err(FileFault::Stop(stop)) => Err(error(span, stop.message())),
            }
        }
        Action::IoExists(path) => on_io(
            program,
            match host_io(|| std::fs::metadata(&**path)) {
                Ok(_) => Ok(V::Bool(true)),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(V::Bool(false)),
                Err(e) => Err(IoFault::system(path, e, false)),
            },
            span,
        ),
        Action::IoPrint(value) => print_value(program, output, value, span),
        Action::CsvRead(path, schema) => {
            on_csv(program, csv_read(input, path, schema.as_ref()), span)
        }
        Action::CsvWrite(path, value) => on_csv(program, csv_write(path, value), span),
        Action::DataRead(format, path, schema) => data_outcome(
            program,
            super::data_exchange::read(*format, input, path, schema),
            span,
        ),
        Action::DataWrite(format, path, table) => data_outcome(
            program,
            write_data(*format, path, table).map(|()| V::Unit),
            span,
        ),
        _ => return None,
    })
}

pub(super) fn numeric_failure(program: &HirProgram, fault: &str, span: Span) -> R<V> {
    let name = if fault == DIV_BY_ZERO {
        "divzero"
    } else {
        "range"
    };
    Ok(failure(
        variant(program, "numerr", name, vec![], span)?,
        span,
        Some(fault.to_owned()),
    ))
}

pub(super) fn apply_core(
    op: CoreOp,
    args: &[V],
    _ty: &Type,
    span: Span,
    program: &HirProgram,
) -> Option<R<V>> {
    Some(match (op, args) {
        (CoreOp::IoRead, [V::String(path)]) => Ok(V::Action(Rc::new(Action::IoRead(path.clone())))),
        (CoreOp::IoWrite, [V::String(path), V::String(content)]) => Ok(V::Action(Rc::new(
            Action::IoWrite(path.clone(), content.clone()),
        ))),
        (CoreOp::IoExists, [V::String(path)]) => {
            Ok(V::Action(Rc::new(Action::IoExists(path.clone()))))
        }
        (CoreOp::IoPrint, [value]) => Ok(V::Action(Rc::new(Action::IoPrint(value.clone())))),
        (CoreOp::CheckedDiv, [a, b]) => match exact_binary(CoreOp::Div, a, b, Domain::Rational) {
            Ok(v) => Ok(succeeded(v)),
            // Keep the existing checked division range outcome at the
            // default precision. A host override is a runtime budget, not
            // a new recoverable source-level arithmetic result.
            Err(wide::RESOURCE) if wide::max_bits() != ResourcePolicy::default().max_exact_bits => {
                Err(error(span, wide::RESOURCE))
            }
            Err(
                why @ (resources::TRACKED_MEMORY_LIMIT
                | resources::WORK_LIMIT
                | crate::hir_eval::cancellation::CANCELLED),
            ) => Err(error(span, why)),
            Err(e) => numeric_failure(program, e, span),
        },
        (
            CoreOp::IoRead
            | CoreOp::IoWrite
            | CoreOp::IoExists
            | CoreOp::IoPrint
            | CoreOp::CheckedDiv,
            _,
        ) => Err(invariant(span, "invalid operands for checked operation")),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir_eval::{resources, OpenedInput, RuntimeOptions},
        types::Prim,
    };

    struct Fixture<'a>(&'a str, usize);

    impl RuntimeInput for Fixture<'_> {
        fn open(&mut self, path: &str) -> std::io::Result<OpenedInput> {
            assert_eq!(path, "fixture.csv");
            self.1 += 1;
            Ok(OpenedInput {
                reader: Box::new(std::io::Cursor::new(self.0.as_bytes().to_vec())),
                byte_len: Some(self.0.len() as u64),
            })
        }
    }

    fn schema(fields: &[(&str, Type)]) -> Rc<TableSchema> {
        Rc::new(TableSchema::Named(
            fields
                .iter()
                .map(|(name, ty)| ((*name).into(), ty.clone()))
                .collect(),
        ))
    }

    #[test]
    fn typed_csv_builds_columns_directly_with_the_same_exact_values() {
        let input = concat!(
            "\u{feff}wide,enabled,offset,station,temp\r\n",
            "0,0b,1.20,\"North, Annex\",-0\r\n",
            "1361129467683753853853498429727072845824,,0.00,ridge,0\r\n",
        );
        let schema = schema(&[
            ("station", Type::Prim(Prim::S)),
            ("offset", Type::Prim(Prim::D)),
            ("temp", Type::Prim(Prim::R)),
            ("enabled", Type::Optional(Box::new(Type::Prim(Prim::B)))),
            ("wide", Type::Prim(Prim::Z)),
        ]);
        for optimize in [true, false] {
            let _scope = resources::enter(RuntimeOptions {
                optimize,
                ..Default::default()
            })
            .unwrap();
            let mut fixture = Fixture(input, 0);
            let Ok(V::Table(table)) = csv_read(&mut fixture, "fixture.csv", Some(&schema)) else {
                panic!("typed CSV must decode");
            };
            assert_eq!(fixture.1, 1);
            assert_eq!(table.columnar(), optimize);
            for (row, slot, expected) in [
                (0, 0, "North, Annex"),
                (0, 1, "1.20"),
                (1, 1, "0.00"),
                (0, 2, "-0"),
                (1, 2, "0"),
                (0, 3, "?1 0b"),
                (1, 3, "?0"),
                (1, 4, "1361129467683753853853498429727072845824"),
            ] {
                assert_eq!(repr(&table.cell(row, slot).unwrap()), expected);
            }
        }
    }

    #[test]
    fn typed_csv_finishes_structural_validation_before_any_scalar_decoding() {
        let schema = schema(&[
            ("name", Type::Prim(Prim::C)),
            ("value", Type::Prim(Prim::Z)),
        ]);
        for optimize in [true, false] {
            let _scope = resources::enter(RuntimeOptions {
                optimize,
                ..Default::default()
            })
            .unwrap();
            let mut fixture = Fixture("value,name\nbad,too-long\nmissing\n", 0);
            assert!(matches!(
                csv_read(&mut fixture, "fixture.csv", Some(&schema)),
                Err(CsvFailure::Format(CsvFault {
                    kind: CsvFaultKind::Row(3),
                    ..
                }))
            ));
            assert_eq!(fixture.1, 1);

            let mut fixture = Fixture("value,name\nbad,too-long\n", 0);
            assert!(matches!(
                csv_read(&mut fixture, "fixture.csv", Some(&schema)),
                Err(CsvFailure::Cell { row: 2, column, raw, .. })
                    if column == "name" && raw == "too-long"
            ));
            assert_eq!(fixture.1, 1);
        }
    }

    #[test]
    fn widening_under_a_tight_layout_budget_does_not_reopen_or_change_cell_fault() {
        let _scope = resources::enter(RuntimeOptions {
            resources: ResourcePolicy {
                max_memory: 80,
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();
        let ty = Type::Prim(Prim::Z);
        let schema = schema(&[("a", ty.clone()), ("b", ty)]);
        // Compact admission fits, but the temporary overlap required to
        // widen column a cannot fit; the row-backed decoder still sees b.
        let mut fixture = Fixture("a,b\n1,2\n9223372036854775808,nope\n", 0);
        assert!(matches!(
            csv_read(&mut fixture, "fixture.csv", Some(&schema)),
            Err(CsvFailure::Cell { row: 3, column, raw, .. })
                if column == "b" && raw == "nope"
        ));
        assert_eq!(fixture.1, 1);
        assert_eq!(resources::available_memory(), 80);

        let mut valid = Fixture("a,b\n1,2\n9223372036854775808,3\n", 0);
        assert!(matches!(
            csv_read(&mut valid, "fixture.csv", Some(&schema)),
            Err(CsvFailure::Resource(reason)) if reason.contains("tracked runtime memory")
        ));
        assert_eq!(valid.1, 1);
        assert_eq!(resources::available_memory(), 80);
    }
    #[test]
    fn csv_wire_preflight_does_not_hide_a_later_invalid_cell() {
        use crate::hir_eval::io_budget::{IoLimits, Scope};
        let schema = schema(&[("value", Type::Optional(Box::new(Type::Prim(Prim::S))))]);
        let make = |text: &str| {
            V::Record(
                [(
                    "value".into(),
                    V::Optional(Some(Rc::new(V::String(Text::copy(text).unwrap())))),
                )]
                .into(),
            )
        };
        let invalid = Table::from_rows(
            [make("long text that does not fit the limit"), make("")].into(),
            schema.clone(),
        );
        let valid = Table::from_rows(
            [make("long text that does not fit the limit"), make("ok")].into(),
            schema,
        );
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "flux-csv-wire-cell-order-{}-{nonce}.csv",
            std::process::id()
        ));
        let name = path.to_str().unwrap();
        IoLimits {
            max_input_bytes: None,
            max_output_bytes: Some(12),
        }
        .during(|| {
            let _wire = Scope::enter();
            assert!(matches!(
                csv_write(name, &invalid), Err(CsvFailure::Cell { row: 3, column, .. })
                    if column == "value"
            ));
            assert!(matches!(
                csv_write(name, &valid),
                Err(CsvFailure::Resource("runtime output byte limit exceeded"))
            ));
            assert!(!path.exists());
        });
    }
}
