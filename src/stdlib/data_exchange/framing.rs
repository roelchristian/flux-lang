//! Envelope checks before invoking library decoders. Limits cover accepted
//! layout, metadata, page/batch size, and declared cells as well as file bytes.
use super::{
    compact, mapping, row_limit, Fault, Result, BATCH_BYTES, MAX_BATCHES, MAX_CELLS, MAX_PAGES,
    META_BYTES,
};
use arrow_ipc::{self as ipc, MessageHeader};
use bytes::Bytes;
use parquet::{
    basic::Compression,
    file::metadata::{ParquetMetaData, ParquetMetaDataReader},
};
fn invalid(detail: &'static str) -> Fault {
    Fault::invalid(detail)
}

fn small_count(value: i64, max: usize) -> Result<usize> {
    usize::try_from(value)
        .ok()
        .filter(|n| *n <= max)
        .ok_or_else(|| Fault::resource("columnar metadata count outside supported limits"))
}

pub(super) fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (head, rest) = bytes
        .split_at_checked(n)
        .ok_or_else(|| invalid("truncated columnar message"))?;
    *bytes = rest;
    Ok(head)
}

fn u32le(bytes: &[u8]) -> usize {
    u32::from_le_bytes(bytes.try_into().expect("four-byte prefix")) as usize
}

#[derive(Default)]
struct IpcStats {
    height: usize,
    node_total: usize,
}

/// Shared IPC stream admission for eager input and per-frame streaming.
pub(super) struct IpcStream<'a> {
    fields: &'a [mapping::Named],
    stats: IpcStats,
    frames: usize,
}

impl<'a> IpcStream<'a> {
    pub(super) fn new(fields: &'a [mapping::Named]) -> Self {
        Self {
            fields,
            stats: IpcStats::default(),
            frames: 0,
        }
    }

    pub(super) fn frame(&mut self, metadata: &[u8]) -> Result<usize> {
        if metadata.len() > META_BYTES || self.frames > MAX_BATCHES {
            return Err(Fault::resource("Arrow IPC message metadata limit exceeded"));
        }
        let message = ipc_message(metadata)?;
        let body_size = small_count(message.bodyLength(), BATCH_BYTES)?;
        match (self.frames, message.header_type()) {
            (0, MessageHeader::Schema) if body_size == 0 => verify_ipc_schema(
                message
                    .header_as_schema()
                    .ok_or_else(|| invalid("missing Arrow IPC schema"))?,
                self.fields,
            )?,
            (1.., MessageHeader::RecordBatch) => self.stats.batch(message, body_size)?,
            _ => {
                return Err(Fault::schema(
                    "expected an Arrow IPC stream with a schema and non-dictionary record batches",
                ))
            }
        }
        self.frames += 1;
        Ok(body_size)
    }

    pub(super) fn height(&self) -> Result<usize> {
        if self.frames == 0 {
            return Err(invalid("missing Arrow IPC schema"));
        }
        Ok(self.stats.height)
    }
}

pub(super) fn validate_arrow_stream(mut wire: &[u8], fields: &[mapping::Named]) -> Result<usize> {
    let mut stream = IpcStream::new(fields);
    while !wire.is_empty() {
        let len = message_length(&mut wire)?;
        if len == 0 {
            if !wire.is_empty() {
                return Err(invalid("invalid Arrow IPC stream terminator"));
            }
            break;
        }
        if len > META_BYTES {
            return Err(Fault::resource("Arrow IPC message metadata limit exceeded"));
        }
        let body_size = stream.frame(take(&mut wire, len)?)?;
        take(&mut wire, body_size)?;
    }
    // A stream can end at a complete message boundary without an end marker.
    stream.height()
}

pub(super) fn validate_arrow_file(wire: &[u8], fields: &[mapping::Named]) -> Result<usize> {
    let trailer = wire
        .len()
        .checked_sub(10)
        .ok_or_else(|| invalid("missing Arrow IPC footer"))?;
    if !wire.ends_with(b"ARROW1") {
        return Err(invalid("invalid Arrow IPC footer magic"));
    }
    let length = u32le(&wire[trailer..trailer + 4]);
    if length > META_BYTES {
        return Err(Fault::resource("Arrow IPC footer byte limit exceeded"));
    }
    let footer_start = trailer
        .checked_sub(length)
        .filter(|offset| *offset >= 8)
        .ok_or_else(|| invalid("invalid Arrow IPC footer length"))?;
    let footer = ipc::root_as_footer(&wire[footer_start..trailer])
        .map_err(|_| invalid("invalid Arrow IPC footer"))?;
    if let Some(metadata) = footer.custom_metadata() {
        if metadata
            .iter()
            .any(|kv| kv.key().is_none() || kv.value().is_none())
        {
            return Err(invalid("incomplete Arrow IPC custom metadata"));
        }
    }
    if footer
        .dictionaries()
        .is_some_and(|entries| !entries.is_empty())
    {
        return Err(Fault::schema("Arrow IPC dictionaries are not supported"));
    }
    verify_ipc_schema(
        footer
            .schema()
            .ok_or_else(|| invalid("missing Arrow IPC schema"))?,
        fields,
    )?;
    let blocks = footer
        .recordBatches()
        .ok_or_else(|| invalid("missing Arrow IPC record batches"))?;
    if blocks.len() > MAX_BATCHES {
        return Err(Fault::resource("Arrow IPC block limit exceeded"));
    }
    let mut stats = IpcStats::default();
    let mut previous_end = 8;
    for block in blocks {
        let offset = small_count(block.offset(), footer_start)?;
        if offset < previous_end {
            return Err(invalid("overlapping or out-of-order Arrow IPC blocks"));
        }
        let mut payload = &wire[offset..footer_start];
        let header = small_count(i64::from(block.metaDataLength()), META_BYTES)?;
        let mut message = take(&mut payload, header)?;
        let len = message_length(&mut message)?;
        if len == 0 || len != message.len() {
            return Err(invalid("inconsistent Arrow IPC block header length"));
        }
        let message = ipc_message(message)?;
        let body = small_count(block.bodyLength(), BATCH_BYTES)?;
        take(&mut payload, body)?;
        if message.bodyLength() != block.bodyLength() {
            return Err(invalid("inconsistent Arrow IPC block body length"));
        }
        stats.batch(message, body)?;
        previous_end = offset + header + body;
    }
    Ok(stats.height)
}

fn message_length(wire: &mut &[u8]) -> Result<usize> {
    Ok(match take(wire, 4)? {
        [255, 255, 255, 255] => u32le(take(wire, 4)?),
        len => u32le(len),
    })
}

fn ipc_message(bytes: &[u8]) -> Result<ipc::Message<'_>> {
    ipc::root_as_message(bytes).map_err(|_| invalid("invalid Arrow IPC message metadata"))
}

fn verify_ipc_schema(schema: ipc::Schema<'_>, fields: &[mapping::Named]) -> Result<()> {
    if schema.endianness() != ipc::Endianness::Little {
        return Err(Fault::schema("only little-endian Arrow IPC is supported"));
    }
    let actual = schema
        .fields()
        .ok_or_else(|| invalid("missing Arrow IPC fields"))?;
    if actual.len() != fields.len() {
        return Err(Fault::schema(
            "Arrow IPC field count differs from checked row",
        ));
    }
    let mut remaining = mapping::MAX_FIELDS;
    for field in actual {
        check_ipc_field(field, 1, &mut remaining)?;
    }
    mapping::verify_schema(fields, &ipc::convert::fb_to_schema(schema))
}

impl IpcStats {
    fn batch(&mut self, message: ipc::Message<'_>, body_size: usize) -> Result<()> {
        let batch = message
            .header_as_record_batch()
            .ok_or_else(|| invalid("missing Arrow IPC record batch"))?;
        if batch.compression().is_some() || batch.variadicBufferCounts().is_some() {
            return Err(Fault::schema(
                "compressed or view-based Arrow IPC is unsupported",
            ));
        }
        self.height += small_count(batch.length(), row_limit())?;
        if self.height > row_limit() {
            return Err(Fault::resource("Arrow IPC row limit exceeded"));
        }
        let nodes = batch
            .nodes()
            .ok_or_else(|| invalid("missing Arrow IPC field nodes"))?;
        if nodes.len() > mapping::MAX_FIELDS {
            return Err(Fault::resource("Arrow IPC field node limit exceeded"));
        }
        for node in nodes {
            let count = small_count(node.length(), MAX_CELLS)?;
            small_count(node.null_count(), count)?;
            self.node_total += count;
            if self.node_total > MAX_CELLS {
                return Err(Fault::resource("Arrow IPC cell limit exceeded"));
            }
        }
        let buffers = batch
            .buffers()
            .ok_or_else(|| invalid("missing Arrow IPC buffers"))?;
        if buffers.len() > 3 * mapping::MAX_FIELDS {
            return Err(Fault::resource("Arrow IPC buffer count limit exceeded"));
        }
        let mut previous_end = 0;
        for buffer in buffers {
            let offset = small_count(buffer.offset(), body_size)?;
            let length = small_count(buffer.length(), body_size - offset)?;
            if offset < previous_end {
                return Err(invalid("overlapping or unordered Arrow IPC buffers"));
            }
            previous_end = offset + length;
        }
        Ok(())
    }
}

fn check_ipc_field(field: ipc::Field<'_>, depth: usize, remaining: &mut usize) -> Result<()> {
    if depth > mapping::MAX_DEPTH || *remaining == 0 {
        return Err(Fault::resource(
            "Arrow IPC field nesting or count limit exceeded",
        ));
    }
    *remaining -= 1;
    if field
        .name()
        .is_none_or(|name| name.is_empty() || name.len() > 128)
        || field.dictionary().is_some()
    {
        return Err(Fault::schema(
            "invalid field name or unsupported Arrow dictionary type",
        ));
    }
    let children = field.children();
    let child_count = children.map_or(0, |x| x.len());
    let admitted = match field.type_type() {
        ipc::Type::Bool => child_count == 0 && field.type_as_bool().is_some(),
        ipc::Type::Int => {
            child_count == 0 && field.type_as_int().is_some_and(|ty| ty.bitWidth() == 64)
        }
        ipc::Type::FloatingPoint => {
            child_count == 0
                && field
                    .type_as_floating_point()
                    .is_some_and(|ty| ty.precision() == ipc::Precision::DOUBLE)
        }
        ipc::Type::Utf8 => child_count == 0 && field.type_as_utf_8().is_some(),
        ipc::Type::List => child_count == 1 && field.type_as_list().is_some(),
        ipc::Type::Struct_ => child_count > 0 && field.type_as_struct_().is_some(),
        _ => false,
    };
    if !admitted {
        return Err(Fault::schema("unsupported Arrow IPC field shape"));
    }
    if let Some(children) = children {
        for child in children {
            check_ipc_field(child, depth + 1, remaining)?;
        }
    }
    Ok(())
}

pub(super) fn validate_parquet(wire: &Bytes) -> Result<(usize, ParquetMetaData)> {
    let footer = wire
        .len()
        .checked_sub(8)
        .ok_or_else(|| invalid("missing Parquet footer"))?;
    if !wire.starts_with(b"PAR1") || !wire.ends_with(b"PAR1") {
        return Err(invalid("invalid Parquet file signature"));
    }
    let metadata_len = u32le(&wire[footer..footer + 4]);
    let payload_end = footer
        .checked_sub(metadata_len)
        .filter(|end| *end >= 4)
        .ok_or_else(|| invalid("invalid Parquet footer length"))?;
    if metadata_len > META_BYTES {
        return Err(Fault::resource("Parquet footer byte limit exceeded"));
    }
    compact::footer(&wire[payload_end..footer])?;
    let metadata = ParquetMetaDataReader::new().parse_and_finish(wire)?;
    let height = small_count(metadata.file_metadata().num_rows(), row_limit())?;

    let mut row_total = 0usize;
    let mut cells = 0usize;
    let mut pages = 0usize;
    let mut regions = Vec::new();
    for group in metadata.row_groups() {
        let rows = small_count(group.num_rows(), height - row_total)?;
        row_total += rows;
        for column in group.columns() {
            if column.file_path().is_some() || column.compression() != Compression::UNCOMPRESSED {
                return Err(Fault::schema(
                    "external chunks and compressed Parquet are unsupported",
                ));
            }
            let values = small_count(column.num_values(), MAX_CELLS - cells)?;
            cells += values;
            let len = small_count(column.compressed_size(), payload_end)?;
            if column.compressed_size() != column.uncompressed_size() {
                return Err(invalid("uncompressed Parquet chunk has inconsistent sizes"));
            }
            let page = column.data_page_offset();
            let start = column.dictionary_page_offset().unwrap_or(page);
            let start = small_count(start, payload_end)?;
            if start < 4
                || len > payload_end - start
                || page < start as i64
                || page > (start + len) as i64
            {
                return Err(invalid("Parquet column chunk lies outside file payload"));
            }
            regions.push((start, start + len));

            let mut bytes = &wire[start..start + len];
            let mut page_values = 0usize;
            while !bytes.is_empty() {
                pages += 1;
                if pages > MAX_PAGES {
                    return Err(Fault::resource("Parquet page count limit exceeded"));
                }
                page_values += compact::page(&mut bytes, rows, values - page_values)?;
            }
            if page_values != values {
                return Err(invalid(
                    "Parquet page count disagrees with its column metadata",
                ));
            }
        }
    }
    if row_total != height {
        return Err(invalid("Parquet row groups disagree with total row count"));
    }
    regions.sort_unstable();
    if regions.windows(2).any(|pair| pair[1].0 < pair[0].1) {
        return Err(invalid("overlapping Parquet chunks"));
    }
    Ok((height, metadata))
}
