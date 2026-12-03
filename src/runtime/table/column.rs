//! Immutable typed column payloads and their allocation leases.
use crate::hir_eval::{resources::SharedValues, value::Text};
use crate::{
    hir_eval::{exact_i128, resources, Domain, V},
    types::{Prim, Type},
};
use std::{collections::HashMap, mem::size_of, rc::Rc};

enum Data {
    Shared(SharedValues<V>),
    Boxed(Vec<V>),
    Bool(Vec<u64>),
    Int(Vec<i64>),
    Nat(Vec<u64>),
    Real(Vec<f64>),
    Text(Vec<Option<Text>>),
    Dictionary { codes: Vec<u32>, labels: Vec<Text> },
    Char(Vec<char>),
}

impl Data {
    fn for_type(ty: &Type) -> Self {
        match ty {
            Type::Prim(Prim::B) => Self::Bool(Vec::new()),
            Type::Prim(Prim::Z) => Self::Int(Vec::new()),
            Type::Prim(Prim::N) => Self::Nat(Vec::new()),
            Type::Prim(Prim::R) => Self::Real(Vec::new()),
            Type::Prim(Prim::S) => Self::Text(Vec::new()),
            Type::Prim(Prim::C) => Self::Char(Vec::new()),
            _ => Self::Boxed(Vec::new()),
        }
    }

    fn payload_bytes(&self, height: usize) -> Option<usize> {
        match self {
            Self::Bool(_) => height.div_ceil(64).checked_mul(size_of::<u64>()),
            Self::Shared(_) | Self::Boxed(_) => height.checked_mul(size_of::<V>()),
            Self::Int(_) => height.checked_mul(size_of::<i64>()),
            Self::Nat(_) => height.checked_mul(size_of::<u64>()),
            Self::Real(_) => height.checked_mul(size_of::<f64>()),
            Self::Text(_) => height.checked_mul(size_of::<Option<Text>>()),
            Self::Char(_) => height.checked_mul(size_of::<char>()),
            Self::Dictionary { .. } => None,
        }
    }

    fn allocate(&mut self, height: usize) -> Option<()> {
        match self {
            Self::Shared(_) | Self::Dictionary { .. } => return None,
            Self::Boxed(xs) => xs.try_reserve_exact(height),
            Self::Bool(xs) => {
                let words = height.div_ceil(64);
                xs.try_reserve_exact(words).ok()?;
                xs.resize(words, 0);
                Ok(())
            }
            Self::Int(xs) => xs.try_reserve_exact(height),
            Self::Nat(xs) => xs.try_reserve_exact(height),
            Self::Real(xs) => xs.try_reserve_exact(height),
            Self::Text(xs) => xs.try_reserve_exact(height),
            Self::Char(xs) => xs.try_reserve_exact(height),
        }
        .ok()
    }

    fn value(&self, i: usize) -> V {
        match self {
            Self::Shared(xs) => xs[i].clone(),
            Self::Boxed(xs) => xs[i].clone(),
            Self::Bool(xs) => V::Bool(xs[i / 64] & (1_u64 << (i % 64)) != 0),
            Self::Int(xs) => exact_i128(i128::from(xs[i]), Domain::Integer),
            Self::Nat(xs) => exact_i128(i128::from(xs[i]), Domain::Natural),
            Self::Real(xs) => V::Real(xs[i]),
            Self::Text(xs) => V::String(xs[i].clone().expect("present string cell")),
            Self::Dictionary { codes, labels } => V::String(labels[codes[i] as usize - 1].clone()),
            Self::Char(xs) => V::Char(xs[i]),
        }
    }

    // A null payload gets an unused placeholder. In particular, a false
    // boolean, signed zero, or an empty string does not encode absence.
    fn try_push(&mut self, row: usize, value: Option<&V>) -> Option<()> {
        match (self, value) {
            (Self::Bool(xs), Some(V::Bool(true))) => xs[row / 64] |= 1_u64 << (row % 64),
            (Self::Bool(_), Some(V::Bool(false)) | None) => {}
            (Self::Int(xs), Some(V::Exact(x)))
                if x.denominator() == 1 && x.domain == Domain::Integer =>
            {
                xs.push(x.numerator().try_into().ok()?)
            }
            (Self::Int(xs), None) => xs.push(0),
            (Self::Nat(xs), Some(V::Exact(x)))
                if x.denominator() == 1 && x.domain == Domain::Natural =>
            {
                xs.push(x.numerator().try_into().ok()?)
            }
            (Self::Nat(xs), None) => xs.push(0),
            (Self::Real(xs), Some(V::Real(x))) => xs.push(*x),
            (Self::Real(xs), None) => xs.push(0.0),
            (Self::Text(xs), Some(V::String(x))) => xs.push(Some(x.clone())),
            (Self::Text(xs), None) => xs.push(None),
            (Self::Char(xs), Some(V::Char(x))) => xs.push(*x),
            (Self::Char(xs), None) => xs.push('\0'),
            _ => return None,
        }
        Some(())
    }
}

pub(super) struct Column {
    data: Data,
    validity: Option<Vec<u64>>,
    _memory: resources::MemoryReservation,
}

impl Column {
    pub(super) fn new(ty: &Type, height: usize) -> Option<Self> {
        let (element, optional) = match ty {
            Type::Optional(element) => (element.as_ref(), true),
            ty => (ty, false),
        };
        let mut data = Data::for_type(element);
        // Nested optionals and unsupported types keep their whole tagged
        // values; a one-bit validity mask cannot represent both layers.
        let nullable = optional && !matches!(data, Data::Boxed(_));
        let words = if nullable { height.div_ceil(64) } else { 0 };
        let bytes = data
            .payload_bytes(height)?
            .checked_add(words.checked_mul(size_of::<u64>())?)?;
        let memory = resources::reserve(bytes).ok()?;
        data.allocate(height)?;
        let validity = if nullable {
            let mut bitmap = Vec::new();
            bitmap.try_reserve_exact(words).ok()?;
            bitmap.resize(words, 0);
            Some(bitmap)
        } else {
            None
        };
        Some(Self {
            data,
            validity,
            _memory: memory,
        })
    }

    pub(super) fn from_shared(values: SharedValues<V>) -> Option<Self> {
        values.track().ok()?;
        let memory = resources::reserve(0).ok()?;
        Some(Self {
            data: Data::Shared(values),
            validity: None,
            _memory: memory,
        })
    }

    pub(super) fn shared(&self) -> Option<&SharedValues<V>> {
        match &self.data {
            Data::Shared(values) => Some(values),
            _ => None,
        }
    }

    pub(super) fn value(&self, index: usize) -> V {
        if let Some(validity) = &self.validity {
            return if validity[index / 64] & (1 << (index % 64)) == 0 {
                V::Optional(None)
            } else {
                V::Optional(Some(Rc::new(self.data.value(index))))
            };
        }
        self.data.value(index)
    }

    fn compact_text(&mut self) {
        let Data::Text(values) = &self.data else {
            return;
        };
        let optional_words = self.validity.as_ref().map_or(0, Vec::len);
        if let Some((data, memory)) = dictionary(values, optional_words) {
            self.data = data;
            self._memory = memory;
        }
    }

    pub(super) fn push(&mut self, row: usize, value: V, height: usize) -> Option<()> {
        if let Data::Boxed(values) = &mut self.data {
            values.push(value);
            return Some(());
        }
        let item = match (&self.validity, &value) {
            (None, value) => Some(Some(value)),
            (Some(_), V::Optional(None)) => Some(None),
            (Some(_), V::Optional(Some(inner))) => Some(Some(inner.as_ref())),
            (Some(_), _) => None,
        };
        if let Some(item) = item {
            if self.data.try_push(row, item).is_some() {
                if let Some(validity) = &mut self.validity {
                    if item.is_some() {
                        validity[row / 64] |= 1 << (row % 64);
                    }
                }
                if row + 1 == height {
                    self.compact_text();
                }
                return Some(());
            }
        }
        // A wide integer (or other value that cannot be compacted) never
        // narrows or wraps. Reserve the boxed replacement while the old
        // payload is live; preserve each earlier optional and exact tag.
        let memory = resources::reserve_for::<V>(height).ok()?;
        let mut values = Vec::new();
        values.try_reserve_exact(height).ok()?;
        values.extend((0..row).map(|index| self.value(index)));
        values.push(value);
        *self = Self {
            data: Data::Boxed(values),
            validity: None,
            _memory: memory,
        };
        Some(())
    }
}

// Compression is optional and runs after ordinary decoding, so rejection
// cannot repeat a decoder, change error precedence or lose an admitted
// column. The whole trial fits while the uncompressed payload is alive.
fn dictionary(
    values: &[Option<Text>],
    optional_words: usize,
) -> Option<(Data, resources::MemoryReservation)> {
    let n = values.len();
    // Limit distinct strings conservatively so the committed payload is
    // smaller even with its reserved dictionary capacity (not only length).
    if n < 64 {
        return None;
    }
    // Hashing a shared long string in every row must not make optional
    // storage selection an unbounded extra pass over text bytes.
    let mut hash_budget = resources::limits().max_work.saturating_mul(16);
    for value in values.iter().flatten() {
        hash_budget = hash_budget.checked_sub(value.len().checked_mul(2)?)?;
    }
    let max_labels = (n / 8).min(u32::MAX as usize);
    let compact = n
        .checked_mul(size_of::<u32>())?
        .checked_add(max_labels.checked_mul(size_of::<Text>())?)?;
    if compact >= n.checked_mul(size_of::<Option<Text>>())? {
        return None;
    }

    let memory =
        resources::reserve(compact.checked_add(optional_words.checked_mul(size_of::<u64>())?)?)
            .ok()?;
    // Account for rounded hash buckets and control bytes, not just the
    // live entries; the map is reserved once and never grows above this.
    let scratch = max_labels
        .checked_mul(4)?
        .checked_mul(size_of::<(&str, u32)>().checked_add(1)?)?;
    let _lookup = resources::reserve(scratch).ok()?;
    let mut indices = HashMap::<&str, u32>::new();
    indices.try_reserve(max_labels).ok()?;
    let mut codes = Vec::new();
    codes.try_reserve_exact(n).ok()?;
    let mut labels = Vec::new();
    labels.try_reserve_exact(max_labels).ok()?;

    for value in values {
        let Some(value) = value else {
            codes.push(0);
            continue;
        };
        let id = if let Some(&id) = indices.get(value.as_ref()) {
            id
        } else {
            if labels.len() == max_labels {
                return None;
            }
            let id = u32::try_from(labels.len() + 1).ok()?;
            labels.push(value.clone());
            indices.insert(value.as_ref(), id);
            id
        };
        codes.push(id);
    }
    Some((Data::Dictionary { codes, labels }, memory))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::value::Text;
    use crate::hir_eval::{repr, RuntimeOptions};

    #[test]
    fn validity_crosses_words_without_conflating_absence_or_signed_zero() {
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let mut column = Column::new(&Type::Optional(Box::new(Type::Prim(Prim::R))), 66).unwrap();
        for row in 0..66 {
            let cell = match row {
                63 => V::Optional(Some(Rc::new(V::Real(-0.0)))),
                65 => V::Optional(Some(Rc::new(V::Real(0.0)))),
                _ => V::Optional(None),
            };
            column.push(row, cell, 66).unwrap();
        }
        assert!(matches!(column.data, Data::Real(_)));
        for (row, expected) in [(62, "?0"), (63, "?1 -0"), (64, "?0"), (65, "?1 0")] {
            assert_eq!(repr(&column.value(row)), expected);
        }
    }

    #[test]
    fn wide_promotion_and_nested_optionals_retain_full_value_tags() {
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let ty = Type::Optional(Box::new(Type::Prim(Prim::Z)));
        let present = |value| V::Optional(Some(Rc::new(value)));
        let mut promoted = Column::new(&ty, 3).unwrap();
        for (row, value) in [
            V::Optional(None),
            present(exact_i128(0, Domain::Integer)),
            present(exact_i128(i128::from(i64::MAX) + 1, Domain::Integer)),
        ]
        .into_iter()
        .enumerate()
        {
            promoted.push(row, value, 3).unwrap();
        }
        assert!(matches!(promoted.data, Data::Boxed(_)));
        assert!(promoted.validity.is_none());
        assert_eq!(repr(&promoted.value(0)), "?0");
        assert_eq!(repr(&promoted.value(1)), "?1 0");
        assert_eq!(repr(&promoted.value(2)), "?1 9223372036854775808");

        let mut nested = Column::new(&Type::Optional(Box::new(ty)), 2).unwrap();
        nested.push(0, V::Optional(None), 2).unwrap();
        nested.push(1, present(V::Optional(None)), 2).unwrap();
        assert!(matches!(nested.data, Data::Boxed(_)));
        assert_eq!(repr(&nested.value(0)), "?0");
        assert_eq!(repr(&nested.value(1)), "?1 ?0");
    }
    #[test]
    fn boolean_payload_and_presence_are_two_independent_packed_bitmaps() {
        let options = RuntimeOptions {
            resources: crate::hir_eval::ResourcePolicy {
                max_memory: 6 * size_of::<u64>(),
                ..Default::default()
            },
            ..Default::default()
        };
        let _scope = resources::enter(options).unwrap();
        let n = 130;
        let ty = Type::Optional(Box::new(Type::Prim(Prim::B)));
        let mut column = Column::new(&ty, n).unwrap();
        let some = |b| V::Optional(Some(Rc::new(V::Bool(b))));
        for row in 0..n {
            let value = match row {
                63 | 127 => some(false),
                64 | 128 => some(true),
                _ => V::Optional(None),
            };
            column.push(row, value, n).unwrap();
        }
        assert_eq!(resources::available_memory(), 0);
        assert!(matches!(&column.data, Data::Bool(words) if words == &[0, 1, 1]));
        for (row, expected) in [
            (63, "?1 0b"),
            (64, "?1 1b"),
            (65, "?0"),
            (127, "?1 0b"),
            (128, "?1 1b"),
        ] {
            assert_eq!(repr(&column.value(row)), expected);
        }
    }

    #[test]
    fn repeated_text_dictionary_keeps_absent_and_empty_distinct_in_selected_views() {
        use super::super::{Table, TableSchema};
        use crate::hir_eval::{equal, Span};
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let n = 128;
        let opt = |prim| Type::Optional(Box::new(Type::Prim(prim)));
        let schema = Rc::new(TableSchema::Named(vec![
            ("label".into(), opt(Prim::S)),
            ("flag".into(), opt(Prim::B)),
        ]));
        let text = |i| match i % 4 {
            0 => V::Optional(None),
            1 => V::Optional(Some(Rc::new(V::String(Text::copy("").unwrap())))),
            2 => V::Optional(Some(Rc::new(V::String(Text::copy("red").unwrap())))),
            _ => V::Optional(Some(Rc::new(V::String(Text::copy("blue").unwrap())))),
        };
        let flag = |i| {
            if i % 4 == 3 {
                V::Optional(None)
            } else {
                V::Optional(Some(Rc::new(V::Bool(i % 2 == 0))))
            }
        };
        let old = resources::available_memory();
        let Some(Ok(V::Table(table))) = Table::from_checked_cells(schema, n, |row, col| {
            Ok::<_, std::convert::Infallible>(if col == 0 { text(row) } else { flag(row) })
        }) else {
            panic!("build mixed checked columns");
        };
        let super::super::Storage::Columns(columns) = &table.storage else {
            panic!("column-backed typed decoding");
        };
        let Data::Dictionary { codes, labels } = &columns.values[0].data else {
            panic!("repeated column must be dictionary backed");
        };
        assert_eq!(&codes[..5], &[0, 1, 2, 3, 0]);
        assert_eq!(
            labels.iter().map(AsRef::as_ref).collect::<Vec<&str>>(),
            ["", "red", "blue"]
        );
        assert!(matches!(&columns.values[1].data, Data::Bool(bits) if bits.len() == 2));
        assert!(old - resources::available_memory() < n * size_of::<Option<Text>>());

        let indices = vec![64, 65, 63, 127, 1];
        let lease = resources::reserve_for::<usize>(indices.len()).unwrap();
        let Ok(V::Table(gathered)) = table.gather(indices.clone(), lease, Span::default()) else {
            panic!("build selected table");
        };
        let V::Table(selected) = gathered.reversed() else {
            panic!("reverse selection")
        };
        for (to, from) in indices.into_iter().rev().enumerate() {
            assert!(equal(&selected.cell(to, 0).unwrap(), &text(from)));
            assert!(equal(&selected.cell(to, 1).unwrap(), &flag(from)));
        }
    }

    #[test]
    fn unhelpful_or_unaffordable_dictionaries_leave_original_text_columns() {
        let n = 128;
        let bytes = n * size_of::<Option<Text>>();
        let fill = |repeated: Option<Text>| {
            let mut column = Column::new(&Type::Prim(Prim::S), n).unwrap();
            for i in 0..n {
                let text = repeated
                    .clone()
                    .unwrap_or_else(|| Text::adopt(i.to_string()).unwrap());
                column.push(i, V::String(text), n).unwrap();
            }
            column
        };
        {
            let _scope = resources::enter(RuntimeOptions::default()).unwrap();
            let before = resources::available_memory();
            let plain = fill(None);
            assert!(matches!(plain.data, Data::Text(_)));
            assert!(before - resources::available_memory() > bytes);
            assert_eq!(repr(&plain.value(127)), "127");
            drop(plain);
            assert_eq!(resources::available_memory(), before);
        }
        {
            let _measured = resources::enter(RuntimeOptions::default()).unwrap();
            let before = resources::available_memory();
            let measured = Text::copy("same").unwrap();
            let text_bytes = before - resources::available_memory();
            drop(measured);
            let _scope = resources::enter(RuntimeOptions {
                resources: crate::hir_eval::ResourcePolicy {
                    max_memory: bytes + text_bytes,
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap();
            let plain = fill(Some(Text::copy("same").unwrap()));
            assert!(matches!(plain.data, Data::Text(_)));
            assert_eq!(repr(&plain.value(127)), "same");
        }
    }
}
