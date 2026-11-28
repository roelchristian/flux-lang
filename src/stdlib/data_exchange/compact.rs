//! Bounds-check the small Thrift Compact envelopes before the Parquet library
//! constructs recursive schemas or parses pages. The library still handles
//! schema semantics, data encodings, and conversion to Arrow.
use super::{
    framing::take, mapping, row_limit, Fault, Result, BATCH_BYTES, MAX_BATCHES, META_BYTES,
};

const I32: u8 = 5;
const I64: u8 = 6;
const LIST: u8 = 9;
const STRUCT: u8 = 12;

fn bad() -> Fault {
    Fault::invalid("invalid Parquet compact metadata")
}

struct Compact<'a>(&'a [u8]);

impl Compact<'_> {
    fn byte(&mut self) -> Result<u8> {
        Ok(take(&mut self.0, 1)?[0])
    }

    fn varint(&mut self) -> Result<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let part = self.byte()?;
            if shift == 63 && part > 1 {
                return Err(bad());
            }
            value |= u64::from(part & 0x7f) << shift;
            if part < 128 {
                return Ok(value);
            }
        }
        Err(bad())
    }

    fn signed(&mut self) -> Result<i64> {
        let bits = self.varint()?;
        Ok(((bits >> 1) as i64) ^ -((bits & 1) as i64))
    }

    fn count(&mut self, max: usize) -> Result<usize> {
        usize::try_from(self.signed()?)
            .ok()
            .filter(|n| *n <= max)
            .ok_or_else(|| Fault::resource("Parquet metadata count exceeds the supported limit"))
    }

    fn field(&mut self, previous: &mut i16) -> Result<Option<(i16, u8)>> {
        let head = self.byte()?;
        if head == 0 {
            return Ok(None);
        }
        let kind = head & 15;
        if !(1..=STRUCT).contains(&kind) {
            return Err(bad());
        }
        let delta = i16::from(head >> 4);
        let id = if delta == 0 {
            i16::try_from(self.signed()?).map_err(|_| bad())?
        } else {
            previous.checked_add(delta).ok_or_else(bad)?
        };
        *previous = id;
        Ok(Some((id, kind)))
    }

    fn list(&mut self) -> Result<(usize, u8)> {
        let header = self.byte()?;
        let size = if header >> 4 == 15 {
            usize::try_from(self.varint()?).map_err(|_| bad())?
        } else {
            usize::from(header >> 4)
        };
        if size > self.0.len() {
            return Err(bad());
        }
        Ok((size, header & 15))
    }

    fn skip(&mut self, kind: u8, depth: usize, container: bool) -> Result<()> {
        if depth > 32 {
            return Err(Fault::resource("Parquet metadata nesting limit exceeded"));
        }
        match kind {
            1 | 2 if !container => {}
            1 | 2 => {
                if !matches!(self.byte()?, 1 | 2) {
                    return Err(bad());
                }
            }
            3 => {
                self.byte()?;
            }
            4..=6 => {
                self.varint()?;
            }
            7 => {
                take(&mut self.0, 8)?;
            }
            8 => {
                let n = usize::try_from(self.varint()?).map_err(|_| bad())?;
                take(&mut self.0, n)?;
            }
            9 | 10 => {
                let (n, element) = self.list()?;
                for _ in 0..n {
                    self.skip(element, depth + 1, true)?;
                }
            }
            11 => {
                let n = usize::try_from(self.varint()?).map_err(|_| bad())?;
                if n > self.0.len() / 2 {
                    return Err(bad());
                }
                if n > 0 {
                    let kinds = self.byte()?;
                    for _ in 0..n {
                        self.skip(kinds >> 4, depth + 1, true)?;
                        self.skip(kinds & 15, depth + 1, true)?;
                    }
                }
            }
            STRUCT => {
                let mut previous = 0;
                while let Some((_, kind)) = self.field(&mut previous)? {
                    self.skip(kind, depth + 1, false)?;
                }
            }
            _ => return Err(bad()),
        }
        Ok(())
    }
}

pub(super) fn footer(bytes: &[u8]) -> Result<()> {
    let mut data = Compact(bytes);
    let mut previous = 0;
    let (mut schema, mut rows, mut groups) = (false, false, false);
    while let Some((id, kind)) = data.field(&mut previous)? {
        match (id, kind) {
            (2, LIST) if !schema => {
                let (nodes, STRUCT) = data.list()? else {
                    return Err(bad());
                };
                if !(1..=2 * mapping::MAX_FIELDS).contains(&nodes) {
                    return Err(Fault::resource("Parquet schema field count limit exceeded"));
                }
                let mut remaining = vec![1usize];
                for i in 0..nodes {
                    while remaining.last() == Some(&0) {
                        remaining.pop();
                    }
                    if remaining.len() > 2 * mapping::MAX_DEPTH + 1 {
                        return Err(Fault::resource("Parquet schema nesting limit exceeded"));
                    }
                    *remaining.last_mut().ok_or_else(bad)? -= 1;
                    let children = bounded_field(&mut data, 5, I32, nodes - i - 1)?.unwrap_or(0);
                    if children > 0 {
                        remaining.push(children);
                    }
                }
                if remaining.into_iter().any(|unread| unread != 0) {
                    return Err(bad());
                }
                schema = true;
            }
            (3, I64) if !rows => {
                data.count(row_limit())?;
                rows = true;
            }
            (4, LIST) if !groups => {
                let (n, STRUCT) = data.list()? else {
                    return Err(bad());
                };
                if n > MAX_BATCHES {
                    return Err(Fault::resource("Parquet row-group limit exceeded"));
                }
                for _ in 0..n {
                    data.skip(STRUCT, 1, true)?;
                }
                groups = true;
            }
            (2..=4 | 8 | 9, _) => return Err(bad()),
            _ => data.skip(kind, 1, false)?,
        }
    }
    if schema && rows && groups && data.0.is_empty() {
        Ok(())
    } else {
        Err(bad())
    }
}

fn bounded_field(
    data: &mut Compact<'_>,
    tag: i16,
    expect: u8,
    max: usize,
) -> Result<Option<usize>> {
    let mut previous = 0;
    let mut value = None;
    while let Some((id, kind)) = data.field(&mut previous)? {
        if id == tag {
            if kind != expect || value.is_some() {
                return Err(bad());
            }
            value = Some(data.count(max)?);
        } else {
            data.skip(kind, 1, false)?;
        }
    }
    Ok(value)
}

pub(super) fn page(wire: &mut &[u8], rows: usize, max: usize) -> Result<usize> {
    let head = &wire[..wire.len().min(META_BYTES)];
    let mut data = Compact(head);
    let mut previous = 0;
    let mut header = [None; 4]; // tags 1 (kind), 2 (raw size), 3 (wire size)
    let mut v1 = None;
    let mut v2 = None;
    while let Some((id, kind)) = data.field(&mut previous)? {
        match (id, kind) {
            (id @ 1..=3, I32) if header[id as usize].is_none() => {
                header[id as usize] = Some(data.count(BATCH_BYTES)?);
            }
            (5, STRUCT) if v1.is_none() => {
                v1 = Some(verify_data_page(&mut data, false, max, rows)?);
            }
            (8, STRUCT) if v2.is_none() => {
                v2 = Some(verify_data_page(&mut data, true, max, rows)?);
            }
            (1..=3 | 5 | 8, _) => return Err(bad()),
            _ => data.skip(kind, 1, false)?,
        }
    }
    let (Some(kind), Some(uncompressed), Some(encoded)) = (header[1], header[2], header[3]) else {
        return Err(bad());
    };
    let (count, levels) = match (kind, v1, v2) {
        (0, Some(v1), None) => v1,
        (3, None, Some(v2)) => v2,
        _ => {
            return Err(Fault::schema(
                "Parquet requires plain data pages without dictionaries",
            ))
        }
    };
    if levels > encoded || encoded != uncompressed {
        return Err(bad());
    }
    take(wire, head.len() - data.0.len())?;
    take(wire, encoded)?;
    Ok(count)
}

fn verify_data_page(
    data: &mut Compact<'_>,
    v2: bool,
    max: usize,
    rows: usize,
) -> Result<(usize, usize)> {
    let mut previous = 0;
    let mut field = [None; 7];
    while let Some((id, kind)) = data.field(&mut previous)? {
        let bound = match (v2, id) {
            (_, 1) | (true, 2) => Some(max),
            (true, 3) => Some(rows),
            (true, 5 | 6) => Some(BATCH_BYTES),
            (false, 2..=4) | (true, 4) => Some(255),
            _ => None,
        };
        if let Some(bound) = bound {
            if kind != I32 || field[id as usize].is_some() {
                return Err(bad());
            }
            field[id as usize] = Some(data.count(bound)?);
        } else {
            data.skip(kind, 1, false)?;
        }
    }
    let count = field[1].ok_or_else(bad)?;
    let encoding = field[if v2 { 4 } else { 2 }].ok_or_else(bad)?;
    if !matches!(encoding, 0 | 3) {
        return Err(Fault::schema(
            "unsupported Parquet value encoding; use plain, nondictionary pages",
        ));
    }
    let levels = if v2 {
        if field[2].ok_or_else(bad)? > count || field[3].ok_or_else(bad)? > count {
            return Err(bad());
        }
        field[5].ok_or_else(bad)? + field[6].ok_or_else(bad)?
    } else {
        if field[3] != Some(3) || field[4] != Some(3) {
            return Err(Fault::schema(
                "unsupported Parquet v1 level encoding; use RLE",
            ));
        }
        0
    };
    Ok((count, levels))
}
