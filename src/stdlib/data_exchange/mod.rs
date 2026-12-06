//! Checked adapters for bounded columnar import, export, and IPC folding.
mod compact;
mod framing;
mod mapping;
mod stream;
#[cfg(test)]
use stream::fold_stream;
pub(in crate::hir_eval) use stream::ArrowBatchReader;

use super::{resources, Table, TableSchema, V};
use crate::{
    csv::RuntimeInput,
    hir_eval::{
        io_budget::{IoStop, MeteredRead, MeteredWrite},
        phase_detail::host_io,
    },
    host_fault::{FileFault, IoFault},
};
use arrow_array::{builder::make_builder, RecordBatch};
use arrow_ipc::{
    reader::{FileReader, StreamReader},
    writer::FileWriter,
};
use arrow_schema::{ArrowError, Schema};
use parquet::{
    arrow::{
        arrow_reader::{ArrowReaderMetadata, ArrowReaderOptions, ParquetRecordBatchReaderBuilder},
        ArrowWriter,
    },
    basic::Compression,
    errors::ParquetError,
    file::properties::{EnabledStatistics, WriterProperties},
};
use std::{
    io::{self, Cursor, Read, Write},
    mem::size_of,
    rc::Rc,
    sync::Arc,
};

const FILE_BYTES: usize = 64 * 1024 * 1024;
const BATCH_BYTES: usize = 8 * 1024 * 1024;
const META_BYTES: usize = 256 * 1024;
const BATCH_ROWS: usize = 1024;
const MAX_BATCHES: usize = 1024;
const MAX_PAGES: usize = 16 * MAX_BATCHES;
const MAX_CELLS: usize = 1_000_000;

#[derive(Clone, Copy)]
pub(super) enum Format {
    Arrow,
    Parquet,
}

#[derive(Debug)]
pub(super) enum Fault {
    Io(IoFault),
    Schema(String),
    Invalid(String),
    Range(String),
    Resource(String),
}

type Result<T> = std::result::Result<T, Fault>;

impl Fault {
    fn schema(detail: impl Into<String>) -> Self {
        Self::Schema(detail.into())
    }

    fn invalid(detail: impl Into<String>) -> Self {
        Self::Invalid(detail.into())
    }

    fn resource(detail: impl Into<String>) -> Self {
        Self::Resource(detail.into())
    }

    fn at(self, row: usize, field: &str) -> Self {
        let context = |detail| format!("row {}, field {field:?}: {detail}", row + 1);
        match self {
            Self::Schema(d) => Self::Schema(context(d)),
            Self::Invalid(d) => Self::Invalid(context(d)),
            Self::Range(d) => Self::Range(context(d)),
            Self::Resource(d) => Self::Resource(context(d)),
            Self::Io(_) => self,
        }
    }
}

impl From<FileFault> for Fault {
    fn from(fault: FileFault) -> Self {
        match fault {
            FileFault::Io(fault) => Self::Io(fault),
            FileFault::Stop(stop) => Self::resource(stop.message()),
        }
    }
}

impl From<ArrowError> for Fault {
    fn from(error: ArrowError) -> Self {
        Self::invalid(format!("Arrow IPC: {error}"))
    }
}

impl From<ParquetError> for Fault {
    fn from(error: ParquetError) -> Self {
        Self::invalid(format!("Parquet: {error}"))
    }
}

fn row_limit() -> usize {
    resources::limits().max_elements.min(MAX_CELLS)
}

/// Group small reservations rather than allocate a lease for every cell/byte.
#[derive(Default)]
struct Memory {
    used: usize,
    leased: usize,
    reservations: Vec<resources::MemoryReservation>,
}

impl Memory {
    fn charge(&mut self, bytes: usize, cap: usize) -> Result<()> {
        self.used = self
            .used
            .checked_add(bytes)
            .filter(|used| *used <= cap)
            .ok_or_else(|| Fault::resource("columnar payload byte limit exceeded"))?;
        if self.used > self.leased {
            let needed = self.used - self.leased;
            let available = resources::available_memory();
            let request = if available < 32 * 1024 {
                needed
            } else {
                needed.max(16 * 1024)
            };
            self.reservations
                .push(resources::reserve(request).map_err(Fault::resource)?);
            self.leased += request;
        }
        Ok(())
    }
}

struct Budget {
    remaining: usize,
    decoded_bytes: usize,
    memory: Memory,
    cap: usize,
}

impl Budget {
    fn new(cap: usize) -> Self {
        Self {
            remaining: resources::limits().max_work.min(MAX_CELLS),
            decoded_bytes: 0,
            memory: Memory::default(),
            cap,
        }
    }

    fn value(&mut self) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| Fault::resource("columnar cell/work limit exceeded"))?;
        self.bytes(32 + size_of::<V>())
    }

    fn decoded_value(&mut self) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| Fault::resource("columnar cell/work limit exceeded"))?;
        self.decoded_bytes(32 + size_of::<V>())
    }

    /// Retain the external wire/decode complexity guard independently of
    /// heap accounting. Decoded payloads own their actual reservations;
    /// retaining a second estimate on the table overcharges views and
    /// releases it too soon if an extracted row or field escapes.
    fn decoded_bytes(&mut self, count: usize) -> Result<()> {
        self.decoded_bytes = self
            .decoded_bytes
            .checked_add(count)
            .filter(|used| *used <= self.cap)
            .ok_or_else(|| Fault::resource("columnar payload byte limit exceeded"))?;
        Ok(())
    }

    fn bytes(&mut self, count: usize) -> Result<()> {
        self.memory.charge(count, self.cap)
    }
}

fn load(input: &mut dyn RuntimeInput, path: &str) -> Result<(Vec<u8>, Memory)> {
    let opened = host_io(|| input.open(path)).map_err(|e| FileFault::system(path, e, false))?;
    if opened
        .byte_len
        .is_some_and(|len| len > FILE_BYTES as u64 || len > resources::available_memory() as u64)
    {
        return Err(Fault::resource("columnar input byte limit exceeded"));
    }
    let mut input = MeteredRead::new(opened.reader);
    let mut bytes = Vec::new();
    let mut capacity = 0;
    let mut buffer = [0; 16384];
    let mut memory = Memory::default();
    loop {
        let n = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(FileFault::system(path, e, false).into()),
        };
        let target = bytes.len() + n;
        if target > FILE_BYTES {
            return Err(Fault::resource("columnar input byte limit exceeded"));
        }
        if target > capacity {
            let next = target
                .next_power_of_two()
                .min(capacity + resources::available_memory())
                .max(target);
            memory.charge(next - capacity, FILE_BYTES)?;
            bytes
                .try_reserve_exact(next - bytes.len())
                .map_err(|_| Fault::resource("unable to reserve columnar input"))?;
            capacity = next;
        }
        bytes.extend_from_slice(&buffer[..n]);
    }
    Ok((bytes, memory))
}

pub(super) fn read(
    format: Format,
    input: &mut dyn RuntimeInput,
    path: &str,
    schema: &Rc<TableSchema>,
) -> Result<V> {
    let fields = mapping::fields(schema)?;
    let (bytes, _wire) = load(input, path)?;
    // Estimate bounded native batch/metadata scratch separately from the
    // already leased wire bytes and Flux table payload.
    let _reader = resources::reserve(bytes.len().min(BATCH_BYTES).saturating_mul(2))
        .map_err(Fault::resource)?;
    match format {
        Format::Arrow if bytes.starts_with(b"ARROW1") => {
            let height = framing::validate_arrow_file(&bytes, &fields)?;
            let reader = FileReader::try_new(Cursor::new(bytes.as_slice()), None)?;
            decode(schema, &fields, height, reader)
        }
        Format::Arrow => {
            let height = framing::validate_arrow_stream(&bytes, &fields)?;
            let reader = StreamReader::try_new(bytes.as_slice(), None)?;
            decode(schema, &fields, height, reader)
        }
        Format::Parquet => {
            let bytes = bytes::Bytes::from(bytes);
            let (height, metadata) = framing::validate_parquet(&bytes)?;
            let metadata = ArrowReaderMetadata::try_new(
                Arc::new(metadata),
                ArrowReaderOptions::new().with_skip_arrow_metadata(true),
            )?;
            mapping::verify_schema(&fields, metadata.schema())?;
            let reader = ParquetRecordBatchReaderBuilder::new_with_metadata(bytes, metadata)
                .with_batch_size(BATCH_ROWS)
                .build()?;
            decode(schema, &fields, height, reader)
        }
    }
}

/// A strictly ordered cursor decodes cells once without rebuilding checked rows
/// on the column path. It does not reopen or rewind the external input.
struct BatchCells<I> {
    reader: I,
    batch: Option<RecordBatch>,
    next_row: usize,
    rows_seen: usize,
    height: usize,
    width: usize,
}

impl<I, E> BatchCells<I>
where
    I: Iterator<Item = std::result::Result<RecordBatch, E>>,
    E: Into<Fault>,
{
    fn cell(
        &mut self,
        row: usize,
        slot: usize,
        field: &mapping::Named,
        budget: &mut Budget,
    ) -> Result<V> {
        if slot == 0
            && self
                .batch
                .as_ref()
                .is_none_or(|b| self.next_row >= b.num_rows())
        {
            self.batch = None;
            self.next_row = 0;
            for batch in self.reader.by_ref() {
                let batch = batch.map_err(Into::into)?;
                if batch.num_rows() == 0 {
                    continue;
                }
                if batch.num_rows() > self.height - self.rows_seen
                    || batch.num_columns() != self.width
                {
                    return Err(Fault::invalid(
                        "record batch disagrees with validated dimensions",
                    ));
                }
                self.rows_seen += batch.num_rows();
                self.batch = Some(batch);
                break;
            }
        }
        let batch = self
            .batch
            .as_ref()
            .ok_or_else(|| Fault::invalid("record batch ended before its validated row count"))?;
        let value = field
            .value
            .decode(batch.column(slot).as_ref(), self.next_row, budget)
            .map_err(|failure| failure.at(row, &field.name))?;
        if slot + 1 == self.width {
            self.next_row += 1;
        }
        Ok(value)
    }

    fn finish(mut self) -> Result<()> {
        if self.rows_seen != self.height {
            return Err(Fault::invalid(
                "decoded row count disagrees with file metadata",
            ));
        }
        for batch in self.reader.by_ref() {
            if batch.map_err(Into::into)?.num_rows() != 0 {
                return Err(Fault::invalid("decoded batch exceeds file row count"));
            }
        }
        Ok(())
    }
}

fn decode<E: Into<Fault>>(
    schema: &Rc<TableSchema>,
    fields: &[mapping::Named],
    height: usize,
    reader: impl Iterator<Item = std::result::Result<RecordBatch, E>>,
) -> Result<V> {
    decode_with_budget(
        schema,
        fields,
        height,
        reader,
        &mut Budget::new(FILE_BYTES),
        0,
    )
}

fn decode_with_budget<E: Into<Fault>>(
    schema: &Rc<TableSchema>,
    fields: &[mapping::Named],
    height: usize,
    reader: impl Iterator<Item = std::result::Result<RecordBatch, E>>,
    budget: &mut Budget,
    origin: usize,
) -> Result<V> {
    let mut source = BatchCells {
        reader,
        batch: None,
        next_row: 0,
        rows_seen: 0,
        height,
        width: fields.len(),
    };
    let mut started = false;
    if let Some(result) = Table::from_checked_cells(schema.clone(), height, |row, slot| {
        started = true;
        source.cell(origin + row, slot, &fields[slot], budget)
    }) {
        let table = result?;
        source.finish()?;
        return Ok(table);
    }
    if started {
        return Err(Fault::resource(
            "cannot retain partially decoded checked columns",
        ));
    }
    // Portable cell values are always representable by this column storage
    // once provisioned; if columns could not start, the reference rows use the
    // same decoder and finish checks.
    budget.decoded_bytes(height.saturating_mul(size_of::<V>()))?;
    let rows = crate::hir_eval::resources::SharedValues::try_build(
        height,
        (0..height).map(|row| {
            crate::hir_eval::resources::SharedValues::try_build_named(
                fields.len(),
                fields.iter().map(|field| field.name.len()),
                fields.iter().enumerate().map(|(slot, field)| {
                    budget.decoded_bytes(field.name.len() + size_of::<Box<str>>())?;
                    let value = source.cell(origin + row, slot, field, budget)?;
                    Ok((field.name.as_str().into(), value))
                }),
                Fault::resource,
            )
            .map(V::named_record)
        }),
        Fault::resource,
    )?;
    source.finish()?;
    Ok(Table::from_rows(rows, schema.clone()))
}

struct BoundedOutput<'a, W> {
    path: &'a str,
    sink: W,
    length: usize,
    trailer: [u8; 10],
    failure: Option<Fault>,
}

impl<W: Write> Write for BoundedOutput<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > FILE_BYTES - self.length {
            self.failure = Some(Fault::resource("columnar output byte limit exceeded"));
            return Err(io::Error::other("columnar output byte limit exceeded"));
        }
        let n = self.sink.write(data).map_err(|e| self.io_error(e))?;
        let kept = n.min(self.trailer.len());
        let drop = self.trailer.len() - kept;
        self.trailer.rotate_left(kept);
        self.trailer[drop..].copy_from_slice(&data[n - kept..n]);
        self.length += n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.sink.flush().map_err(|e| self.io_error(e))
    }
}

impl<W> BoundedOutput<'_, W> {
    fn check_footer(&self, format: Format) -> Result<()> {
        let offset = match format {
            Format::Arrow => 0,
            Format::Parquet => 2,
        };
        let length = u32::from_le_bytes(
            self.trailer[offset..offset + 4]
                .try_into()
                .expect("four-byte footer length"),
        ) as usize;
        if length > META_BYTES {
            return Err(Fault::resource(
                "columnar output footer byte limit exceeded",
            ));
        }
        Ok(())
    }

    fn io_error(&mut self, error: io::Error) -> io::Error {
        if let Some(stop) = IoStop::from_error(&error) {
            self.failure = Some(Fault::resource(stop.message()));
            return error;
        }
        let saved = error.raw_os_error().map_or_else(
            || io::Error::new(error.kind(), error.to_string()),
            io::Error::from_raw_os_error,
        );
        if error.kind() != io::ErrorKind::Interrupted {
            self.failure = Some(Fault::Io(IoFault::system(self.path, saved, true)));
        }
        error
    }
}

/// The caller owns a temporary sink and publishes it only if this succeeds.
pub(super) fn write(
    format: Format,
    sink: impl Write + Send,
    path: &str,
    table: &Table,
) -> Result<()> {
    let fields = mapping::fields(table.schema())?;
    let height = table.len();
    if height > row_limit()
        || height.saturating_mul(fields.len()) > MAX_CELLS
        || height.div_ceil(batch_rows(&fields)) > MAX_BATCHES
    {
        return Err(Fault::resource("columnar output row/cell limit exceeded"));
    }
    let schema = Arc::new(Schema::new(
        fields.iter().map(mapping::Named::field).collect::<Vec<_>>(),
    ));
    let mut output = BoundedOutput {
        path,
        sink: MeteredWrite::new(sink),
        length: 0,
        trailer: [0; 10],
        failure: None,
    };
    let mut budget = Budget::new(BATCH_BYTES);
    let out = match format {
        Format::Arrow => (|| -> Result<()> {
            let mut writer = FileWriter::try_new(&mut output, &schema)?;
            batches(table, &fields, &schema, &mut budget, |batch| {
                writer.write(batch).map_err(Into::into)
            })?;
            writer.finish()?;
            Ok(())
        })(),
        Format::Parquet => (|| -> Result<()> {
            let properties = WriterProperties::builder()
                .set_compression(Compression::UNCOMPRESSED)
                .set_dictionary_enabled(false)
                .set_statistics_enabled(EnabledStatistics::None)
                .set_max_row_group_row_count(Some(BATCH_ROWS))
                .set_max_row_group_bytes(Some(BATCH_BYTES))
                .build();
            let mut writer = ArrowWriter::try_new(&mut output, schema.clone(), Some(properties))?;
            batches(table, &fields, &schema, &mut budget, |batch| {
                writer.write(batch).map_err(Into::into)
            })?;
            writer.close()?;
            Ok(())
        })(),
    };
    if let Some(failure) = output.failure.take() {
        return Err(failure);
    }
    out?;
    output.check_footer(format)?;
    output.flush().map_err(|e| {
        output
            .failure
            .take()
            .unwrap_or_else(|| Fault::Io(IoFault::system(path, e, true)))
    })
}

fn batch_rows(fields: &[mapping::Named]) -> usize {
    let nodes = mapping::node_count(fields);
    let capacity = nodes * (96 + size_of::<V>());
    // Leave most of the batch budget for variable values.
    (BATCH_BYTES / (4 * capacity)).clamp(1, BATCH_ROWS)
}

fn batches(
    table: &Table,
    fields: &[mapping::Named],
    schema: &Arc<Schema>,
    budget: &mut Budget,
    mut emit: impl FnMut(&RecordBatch) -> Result<()>,
) -> Result<()> {
    let rows = batch_rows(fields);
    for start in (0..table.len()).step_by(rows) {
        let end = (start + rows).min(table.len());
        // Dynamic array builders can allocate for each nested child during construction.
        budget.bytes((end - start).saturating_mul(mapping::node_count(fields) * 64))?;
        let mut builders = schema
            .fields()
            .iter()
            .map(|f| make_builder(f.data_type(), end - start))
            .collect::<Vec<_>>();
        for row in start..end {
            for (slot, (field, builder)) in fields.iter().zip(&mut builders).enumerate() {
                let value = table.cell(row, slot).ok_or_else(|| {
                    Fault::invalid("table cell does not match its checked layout")
                })?;
                field
                    .value
                    .append(builder.as_mut(), Some(&value), budget)
                    .map_err(|failure| failure.at(row, &field.name))?;
            }
        }
        let batch = RecordBatch::try_new(
            schema.clone(),
            builders
                .iter_mut()
                .map(|builder| builder.finish())
                .collect(),
        )?;
        emit(&batch)?;
        budget.memory = Memory::default();
    }
    Ok(())
}

#[cfg(test)]
mod tests;
