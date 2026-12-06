//! Incremental uncompressed IPC stream input. No frame is exposed to Arrow
//! until its complete wire envelope and declared sizes have been checked.
use super::{
    decode_with_budget, framing::IpcStream, mapping, Budget, Fault, Memory, Result, TableSchema,
    FILE_BYTES, META_BYTES, V,
};
use crate::{csv::OpenedInput, hir_eval::io_budget::MeteredRead, host_fault::FileFault};
use arrow_ipc::reader::StreamReader;
use arrow_schema::ArrowError;
use std::{
    fmt,
    io::{self, Cursor, Read},
    rc::Rc,
};

#[cfg(test)]
pub(in crate::hir_eval) fn fold_stream(
    opened: OpenedInput,
    path: &str,
    schema: &Rc<TableSchema>,
    mut consume: impl FnMut(V) -> Result<std::ops::ControlFlow<()>>,
) -> Result<()> {
    let mut reader = ArrowBatchReader::open(opened, path, schema.clone())?;
    while let Some(batch) = reader.next_batch()? {
        // Early success validates the demanded prefix only. Drop the
        // reader before asking Arrow or the host for the next header.
        if consume(batch)?.is_break() {
            return Ok(());
        }
    }
    Ok(())
}

pub(in crate::hir_eval) struct ArrowBatchReader<P: AsRef<str>> {
    reader: StreamReader<Frames<P>>,
    schema: Rc<TableSchema>,
    seen: usize,
    budget: Budget,
}

impl<P: AsRef<str>> ArrowBatchReader<P> {
    pub(in crate::hir_eval) fn open(
        opened: OpenedInput,
        path: P,
        schema: Rc<TableSchema>,
    ) -> Result<Self> {
        if opened.byte_len.is_some_and(|len| len > FILE_BYTES as u64) {
            return Err(Fault::resource(
                "Arrow IPC stream input byte limit exceeded",
            ));
        }
        let source = Frames {
            host: MeteredRead::new(opened.reader),
            path,
            fields: mapping::fields(&schema)?,
            checked: IpcStream::default(),
            wire: 0,
            finished: false,
            frame: Cursor::new(Vec::new()),
            frame_memory: Memory::default(),
            metadata_memory: Memory::default(),
            peak_metadata: 0,
        };
        let reader = StreamReader::try_new(source, None).map_err(decode_fault)?;
        Ok(Self {
            reader,
            schema,
            seen: 0,
            budget: Budget::new(FILE_BYTES),
        })
    }

    pub(in crate::hir_eval) fn next_batch(&mut self) -> Result<Option<V>> {
        while let Some(batch) = self.reader.next() {
            let batch = batch.map_err(decode_fault)?;
            let fields = &self.reader.get_ref().fields;
            if batch.num_columns() != fields.len() {
                return Err(Fault::invalid(
                    "Arrow IPC batch disagrees with checked schema",
                ));
            }
            let height = batch.num_rows();
            if height != 0 {
                let batch = decode_with_budget(
                    &self.schema,
                    fields,
                    height,
                    std::iter::once(Ok::<_, Fault>(batch)),
                    &mut self.budget,
                    self.seen,
                )?;
                self.seen += height;
                return Ok(Some(batch));
            }
        }
        if self.seen != self.reader.get_ref().checked.height()? {
            return Err(Fault::invalid(
                "decoded stream row count disagrees with its frames",
            ));
        }
        Ok(None)
    }
}

struct Frames<P> {
    host: MeteredRead<Box<dyn Read>>,
    path: P,
    fields: Vec<mapping::Named>,
    checked: IpcStream,
    wire: usize,
    finished: bool,
    frame: Cursor<Vec<u8>>,
    frame_memory: Memory,
    metadata_memory: Memory,
    peak_metadata: usize,
}

impl<P: AsRef<str>> Frames<P> {
    fn io(&self, error: io::Error) -> Fault {
        FileFault::system(self.path.as_ref(), error, false).into()
    }

    fn first_byte(&mut self, byte: &mut [u8]) -> Result<bool> {
        loop {
            match self.host.read(byte) {
                Ok(n) => return Ok(n != 0),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(self.io(error)),
            }
        }
    }

    fn exact(&mut self, out: &mut [u8]) -> Result<()> {
        self.host.read_exact(out).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                Fault::invalid("truncated Arrow IPC stream frame")
            } else {
                self.io(error)
            }
        })
    }

    fn meter(&mut self, bytes: usize) -> Result<()> {
        self.wire = self
            .wire
            .checked_add(bytes)
            .filter(|total| *total <= FILE_BYTES)
            .ok_or_else(|| Fault::resource("Arrow IPC stream input byte limit exceeded"))?;
        Ok(())
    }

    fn next_frame(&mut self) -> Result<()> {
        self.frame = Cursor::new(Vec::new());
        self.frame_memory = Memory::default();
        let mut prefix = [0; 8];
        if !self.first_byte(&mut prefix[..1])? {
            self.checked.height()?;
            self.finished = true;
            return Ok(());
        }
        self.exact(&mut prefix[1..4])?;
        if prefix[..4] == *b"ARRO" {
            return Err(Fault::schema(
                "Arrow fold requires IPC stream framing, not an IPC file",
            ));
        }
        let header = if prefix[..4] == [255; 4] {
            self.exact(&mut prefix[4..])?;
            8
        } else {
            4
        };
        let meta = u32::from_le_bytes(
            prefix[header - 4..header]
                .try_into()
                .expect("four-byte IPC length"),
        ) as usize;
        if meta > META_BYTES {
            return Err(Fault::resource("Arrow IPC message metadata limit exceeded"));
        }
        self.meter(header + meta)?;
        if meta == 0 {
            self.checked.height()?;
            if self.first_byte(&mut prefix[..1])? {
                return Err(Fault::invalid(
                    "trailing bytes after Arrow IPC stream terminator",
                ));
            }
            self.finished = true;
            return Ok(());
        }
        if meta > self.peak_metadata {
            // Arrow retains its metadata buffer and checked schema across
            // batches. Reserve an estimate independent of the frame scratch.
            self.metadata_memory
                .charge(2 * (meta - self.peak_metadata), 2 * META_BYTES)?;
            self.peak_metadata = meta;
        }
        let size = header + meta;
        self.frame_memory.charge(size, FILE_BYTES)?;
        let mut frame = Vec::new();
        extend(&mut frame, size)?;
        frame[..header].copy_from_slice(&prefix[..header]);
        self.exact(&mut frame[header..])?;
        let body = self.checked.frame(&frame[header..], &self.fields)?;
        self.meter(body)?;
        // Wire body, Arrow body, and potential alignment scratch. The
        // reservation remains in Frames until the next frame is requested.
        self.frame_memory.charge(3 * body, FILE_BYTES)?;
        extend(&mut frame, body)?;
        self.exact(&mut frame[size..])?;
        self.frame = Cursor::new(frame);
        Ok(())
    }
}

fn extend(bytes: &mut Vec<u8>, extra: usize) -> Result<()> {
    bytes
        .try_reserve_exact(extra)
        .map_err(|_| Fault::resource("unable to reserve Arrow IPC stream frame"))?;
    bytes.resize(bytes.len() + extra, 0);
    Ok(())
}

impl<P: AsRef<str>> Read for Frames<P> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() || self.finished {
            return Ok(0);
        }
        if self.frame.position() as usize == self.frame.get_ref().len() {
            self.next_frame()
                .map_err(|fault| io::Error::other(ReadFault(fault)))?;
        }
        self.frame.read(buffer)
    }
}

#[derive(Debug)]
struct ReadFault(Fault);

impl fmt::Display for ReadFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("checked Arrow IPC stream failed")
    }
}

impl std::error::Error for ReadFault {}

fn decode_fault(error: ArrowError) -> Fault {
    if let ArrowError::IoError(message, inner) = error {
        match inner.downcast::<ReadFault>() {
            Ok(fault) => fault.0,
            Err(inner) => ArrowError::IoError(message, inner).into(),
        }
    } else {
        error.into()
    }
}
