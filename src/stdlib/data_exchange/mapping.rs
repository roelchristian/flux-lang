//! Lossless portable field profile. Checked Flux fields supply the type;
//! file metadata does not register nominal types or introduce new fields.
use super::{
    super::{array, exact_i128, resources, wide, Domain, Prim, Span, TableSchema, Type, Wide, V},
    Budget, Fault, Result, MAX_CELLS,
};
use arrow_array::{
    builder::{
        ArrayBuilder, BooleanBuilder, Float64Builder, Int64Builder, ListBuilder, StringBuilder,
        StructBuilder, UInt64Builder,
    },
    Array, BooleanArray, Float64Array, Int64Array, ListArray, StringArray, StructArray,
    UInt64Array,
};
use arrow_schema::{DataType, Field, Schema};
use num_traits::ToPrimitive;
use std::rc::Rc;

pub(super) const MAX_DEPTH: usize = 12;
pub(super) const MAX_FIELDS: usize = 128;

pub(super) struct Named {
    pub(super) name: String,
    pub(super) value: Mapping,
}

pub(super) enum Mapping {
    Bool,
    Signed,
    Natural,
    Real,
    Text,
    Char,
    List(Box<Self>),
    Dense(Box<Self>),
    Record(Vec<Named>),
    Optional(Box<Self>),
}

pub(super) fn fields(schema: &TableSchema) -> Result<Vec<Named>> {
    let TableSchema::Named(fields) = schema else {
        return Err(Fault::schema("columnar exchange requires named table rows"));
    };
    let mut remaining = MAX_FIELDS;
    named(fields, 0, &mut remaining)
}

fn named(fields: &[(String, Type)], depth: usize, remaining: &mut usize) -> Result<Vec<Named>> {
    if fields.is_empty() {
        return Err(Fault::schema(
            "columnar exchange does not support empty record layouts",
        ));
    }
    fields
        .iter()
        .enumerate()
        .map(|(i, (name, ty))| {
            if name.is_empty()
                || name.len() > 128
                || fields[..i].iter().any(|(seen, _)| seen == name)
            {
                return Err(Fault::schema("invalid or repeated columnar field name"));
            }
            Ok(Named {
                name: name.clone(),
                value: map(ty, depth + 1, remaining)?,
            })
        })
        .collect()
}

fn map(ty: &Type, depth: usize, remaining: &mut usize) -> Result<Mapping> {
    if depth > MAX_DEPTH {
        return Err(Fault::resource("columnar schema nesting limit exceeded"));
    }
    *remaining = remaining
        .checked_sub(1)
        .ok_or_else(|| Fault::resource("columnar schema field limit exceeded"))?;
    Ok(match ty {
        Type::Prim(Prim::B) => Mapping::Bool,
        Type::Prim(Prim::Z) => Mapping::Signed,
        Type::Prim(Prim::N) => Mapping::Natural,
        Type::Prim(Prim::R) => Mapping::Real,
        Type::Prim(Prim::S) => Mapping::Text,
        Type::Prim(Prim::C) => Mapping::Char,
        Type::Seq(t) => Mapping::List(Box::new(map(t, depth + 1, remaining)?)),
        Type::Optional(t) => Mapping::Optional(Box::new(map(t, depth + 1, remaining)?)),
        ty if ty.array_element().is_some() => {
            *remaining = remaining
                .checked_sub(3)
                .ok_or_else(|| Fault::resource("columnar schema field limit exceeded"))?;
            Mapping::Dense(Box::new(map(
                ty.array_element().unwrap(),
                depth + 2,
                remaining,
            )?))
        }
        Type::Record(row) if row.tail.is_none() => {
            Mapping::Record(named(&row.fields, depth, remaining)?)
        }
        _ => {
            return Err(Fault::schema(format!(
                "no portable columnar mapping for {ty}"
            )))
        }
    })
}

pub(super) fn node_count(fields: &[Named]) -> usize {
    fields.iter().map(|f| f.value.nodes()).sum()
}

impl Named {
    pub(super) fn field(&self) -> Field {
        self.value.field(&self.name)
    }
}

pub(super) fn verify_schema(checked: &[Named], actual: &Schema) -> Result<()> {
    if actual.fields().len() != checked.len() {
        return Err(Fault::schema(
            "file field count does not match checked table schema",
        ));
    }
    for (field, source) in checked.iter().zip(actual.fields()) {
        if field.name != *source.name() || !compatible(source.data_type(), &field.field()) {
            return Err(Fault::schema(format!(
                "expected field {:?} as {}, found {:?} as {}",
                field.name,
                field.field().data_type(),
                source.name(),
                source.data_type()
            )));
        }
    }
    Ok(())
}

fn compatible(actual: &DataType, expected: &Field) -> bool {
    // A required Flux value rejects any actual null; a file with a nullable
    // declaration but no null cells is otherwise safe to read.
    match (actual, expected.data_type()) {
        (DataType::List(a), DataType::List(b)) => compatible(a.data_type(), b),
        (DataType::Struct(a), DataType::Struct(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| a.name() == b.name() && compatible(a.data_type(), b))
        }
        (a, b) => a == b,
    }
}

impl Mapping {
    fn nodes(&self) -> usize {
        1 + match self {
            Self::List(child) | Self::Optional(child) => child.nodes(),
            Self::Dense(child) => child.nodes() + 3,
            Self::Record(fields) => node_count(fields),
            _ => 0,
        }
    }

    fn field(&self, name: &str) -> Field {
        let (ty, nullable) = match self {
            Self::Bool => (DataType::Boolean, false),
            Self::Signed => (DataType::Int64, false),
            Self::Natural => (DataType::UInt64, false),
            Self::Real => (DataType::Float64, false),
            Self::Text | Self::Char => (DataType::Utf8, false),
            Self::List(child) => (DataType::List(child.field("item").into()), false),
            Self::Dense(child) => (
                DataType::Struct(
                    vec![
                        Self::List(Box::new(Self::Natural)).field("dimensions"),
                        Field::new("cells", DataType::List(child.field("item").into()), false),
                    ]
                    .into(),
                ),
                false,
            ),
            Self::Record(fields) => (
                DataType::Struct(fields.iter().map(Named::field).collect::<Vec<_>>().into()),
                false,
            ),
            Self::Optional(child) => (
                // Struct and child have separate validity bits. ?0, ?1 ?0,
                // and ?1 ?1 value remain three distinct values.
                if matches!(child.as_ref(), Self::Optional(_)) {
                    DataType::Struct(vec![child.field("value")].into())
                } else {
                    child.field(name).data_type().clone()
                },
                true,
            ),
        };
        Field::new(name, ty, nullable)
    }

    pub(super) fn decode(&self, array: &dyn Array, row: usize, budget: &mut Budget) -> Result<V> {
        budget.decoded_value()?;
        if row >= array.len() {
            return Err(Fault::invalid("columnar cell is outside its batch"));
        }
        if let Self::Optional(child) = self {
            if array.is_null(row) {
                return Ok(V::Optional(None));
            }
            let child_array = if matches!(child.as_ref(), Self::Optional(_)) {
                downcast::<StructArray>(array)?.column(0).as_ref()
            } else {
                array
            };
            return Ok(V::Optional(Some(Rc::new(child.decode(
                child_array,
                row,
                budget,
            )?))));
        }
        if array.is_null(row) {
            return Err(Fault::invalid("null in a required Flux cell"));
        }
        Ok(match self {
            Self::Bool => V::Bool(downcast::<BooleanArray>(array)?.value(row)),
            Self::Signed => {
                let value = downcast::<Int64Array>(array)?.value(row);
                check_integer(value.unsigned_abs())?;
                exact_i128(value.into(), Domain::Integer)
            }
            Self::Natural => {
                let value = downcast::<UInt64Array>(array)?.value(row);
                check_integer(value)?;
                exact_i128(value.into(), Domain::Natural)
            }
            Self::Real => {
                let value = downcast::<Float64Array>(array)?.value(row);
                if !value.is_finite() {
                    return Err(Fault::Range(
                        "nonfinite Float64 has no Flux real value".into(),
                    ));
                }
                V::Real(value)
            }
            Self::Text => {
                let text = downcast::<StringArray>(array)?.value(row);
                budget.decoded_bytes(text.len())?;
                V::String(crate::hir_eval::value::Text::copy(text).map_err(Fault::resource)?)
            }
            Self::Char => {
                let mut chars = downcast::<StringArray>(array)?.value(row).chars();
                let ch = chars
                    .next()
                    .filter(|_| chars.next().is_none())
                    .ok_or_else(|| {
                        Fault::invalid("a Flux character requires one Unicode scalar")
                    })?;
                V::Char(ch)
            }
            Self::List(child) => {
                let items = downcast::<ListArray>(array)?.value(row);
                if items.len() > super::row_limit() || items.len() > budget.remaining {
                    return Err(Fault::resource("columnar list length limit exceeded"));
                }
                V::Sequence(crate::hir_eval::resources::SharedValues::try_build(
                    items.len(),
                    (0..items.len()).map(|index| child.decode(items.as_ref(), index, budget)),
                    Fault::resource,
                )?)
            }
            Self::Dense(child) => {
                let array = downcast::<StructArray>(array)?;
                let dims = list_value(array.column(0).as_ref(), row)?;
                let dims = downcast::<UInt64Array>(dims.as_ref())?;
                if dims.len() > resources::limits().max_rank {
                    return Err(Fault::resource("columnar array rank limit exceeded"));
                }
                let shape = dims
                    .iter()
                    .map(|dim| {
                        budget.decoded_value()?;
                        let dim =
                            dim.ok_or_else(|| Fault::invalid("null dimension in columnar array"))?;
                        check_integer(dim)?;
                        usize::try_from(dim).map_err(|_| {
                            Fault::Range("array dimension exceeds host index range".into())
                        })
                    })
                    .collect::<Result<Rc<[_]>>>()?;
                let cells = list_value(array.column(1).as_ref(), row)?;
                let volume = array::checked_volume(&shape).map_err(Fault::resource)?;
                if cells.len() != volume {
                    return Err(Fault::invalid(
                        "columnar array shape does not match its cell count",
                    ));
                }
                let cells = crate::hir_eval::resources::SharedValues::try_build(
                    volume,
                    (0..volume).map(|i| child.decode(cells.as_ref(), i, budget)),
                    Fault::resource,
                )?;
                array::Dense::pack(shape, cells, Span::default())
                    .map_err(|e| Fault::resource(e.into_error().to_string()))?
            }
            Self::Record(fields) => {
                let array = downcast::<StructArray>(array)?;
                let record = crate::hir_eval::resources::SharedValues::try_build_named(
                    fields.len(),
                    fields.iter().map(|field| field.name.len()),
                    fields.iter().zip(array.columns()).map(|(field, child)| {
                        budget.decoded_bytes(field.name.len() + std::mem::size_of::<Box<str>>())?;
                        let value = field.value.decode(child.as_ref(), row, budget)?;
                        Ok((field.name.as_str().into(), value))
                    }),
                    Fault::resource,
                )?;
                V::named_record(record)
            }
            Self::Optional(_) => unreachable!(),
        })
    }

    pub(super) fn append(
        &self,
        builder: &mut dyn ArrayBuilder,
        value: Option<&V>,
        budget: &mut Budget,
    ) -> Result<()> {
        budget.value()?;
        if let Self::Optional(child) = self {
            let content = match value {
                None | Some(V::Optional(None)) => None,
                Some(V::Optional(Some(x))) => Some(x.as_ref()),
                Some(_) => return Err(Fault::invalid("expected optional table cell")),
            };
            if matches!(child.as_ref(), Self::Optional(_)) {
                let builder = downcast_builder::<StructBuilder>(builder)?;
                child.append(builder.field_builders_mut()[0].as_mut(), content, budget)?;
                builder.append(content.is_some());
            } else {
                child.append(builder, content, budget)?;
            }
            return Ok(());
        }
        let mismatch = || Fault::invalid("value does not fit its checked columnar type");
        match self {
            Self::Bool => {
                let v = match value {
                    None => None,
                    Some(V::Bool(v)) => Some(*v),
                    _ => return Err(mismatch()),
                };
                downcast_builder::<BooleanBuilder>(builder)?.append_option(v);
            }
            Self::Signed => {
                let v = value
                    .map(|value| {
                        integer(value, Domain::Integer)?
                            .to_i64()
                            .ok_or_else(|| Fault::Range("exact integer does not fit Int64".into()))
                    })
                    .transpose()?;
                downcast_builder::<Int64Builder>(builder)?.append_option(v);
            }
            Self::Natural => {
                let v = value
                    .map(|value| {
                        integer(value, Domain::Natural)?
                            .to_u64()
                            .ok_or_else(|| Fault::Range("exact natural does not fit UInt64".into()))
                    })
                    .transpose()?;
                downcast_builder::<UInt64Builder>(builder)?.append_option(v);
            }
            Self::Real => {
                let v = match value {
                    None => None,
                    Some(V::Real(v)) if v.is_finite() => Some(*v),
                    Some(V::Real(_)) => return Err(Fault::Range("nonfinite Flux real".into())),
                    _ => return Err(mismatch()),
                };
                downcast_builder::<Float64Builder>(builder)?.append_option(v);
            }
            Self::Text | Self::Char => {
                let builder = downcast_builder::<StringBuilder>(builder)?;
                match value {
                    None => builder.append_null(),
                    Some(V::String(v)) if matches!(self, Self::Text) => {
                        budget.bytes(v.len())?;
                        builder.append_value(v);
                    }
                    Some(V::Char(v)) if matches!(self, Self::Char) => {
                        builder.append_value(v.encode_utf8(&mut [0; 4]));
                    }
                    _ => return Err(mismatch()),
                }
            }
            Self::List(child) => {
                let builder = downcast_builder::<ListBuilder<Box<dyn ArrayBuilder>>>(builder)?;
                if let Some(v) = value {
                    let V::Sequence(items) = v else {
                        return Err(mismatch());
                    };
                    if items.len() > super::row_limit()
                        || items.len() > budget.remaining
                        || builder.values_ref().len().saturating_add(items.len()) > MAX_CELLS
                    {
                        return Err(Fault::resource("columnar list length limit exceeded"));
                    }
                    for item in items.iter() {
                        child.append(builder.values().as_mut(), Some(item), budget)?;
                    }
                }
                builder.append(value.is_some());
            }
            Self::Dense(child) => {
                let builder = downcast_builder::<StructBuilder>(builder)?;
                let value = match value {
                    None => None,
                    Some(V::Dense(value)) => Some(value),
                    _ => return Err(mismatch()),
                };
                if let Some(value) = value {
                    let dims = list_builder(builder.field_builders_mut()[0].as_mut())?;
                    for &length in value.shape() {
                        Self::Natural.append(
                            dims.values().as_mut(),
                            Some(&exact_i128(length as i128, Domain::Natural)),
                            budget,
                        )?;
                    }
                    dims.append(true);
                    let cells = list_builder(builder.field_builders_mut()[1].as_mut())?;
                    for element in value.iter() {
                        child.append(cells.values().as_mut(), Some(&element), budget)?;
                    }
                    cells.append(true);
                } else {
                    list_builder(builder.field_builders_mut()[0].as_mut())?.append(false);
                    list_builder(builder.field_builders_mut()[1].as_mut())?.append(false);
                }
                builder.append(value.is_some());
            }
            Self::Record(fields) => {
                let builder = downcast_builder::<StructBuilder>(builder)?;
                let record = match value {
                    None => None,
                    Some(V::Record(v)) => Some(v),
                    _ => return Err(mismatch()),
                };
                for (child, column) in fields.iter().zip(builder.field_builders_mut()) {
                    let item = record
                        .map(|r| {
                            r.iter()
                                .find(|(name, _)| *name == child.name)
                                .map(|(_, item)| item)
                                .ok_or_else(mismatch)
                        })
                        .transpose()?;
                    child.value.append(column.as_mut(), item, budget)?;
                }
                builder.append(record.is_some());
            }
            Self::Optional(_) => unreachable!(),
        }
        Ok(())
    }
}

fn list_value(array: &dyn Array, row: usize) -> Result<arrow_array::ArrayRef> {
    let array = downcast::<ListArray>(array)?;
    if array.is_null(row) {
        return Err(Fault::invalid("null array storage field"));
    }
    Ok(array.value(row))
}

fn list_builder(builder: &mut dyn ArrayBuilder) -> Result<&mut ListBuilder<Box<dyn ArrayBuilder>>> {
    downcast_builder(builder)
}

fn check_integer(magnitude: u64) -> Result<()> {
    if u64::from(u64::BITS - magnitude.leading_zeros()) > wide::max_bits() {
        return Err(Fault::resource(wide::RESOURCE));
    }
    Ok(())
}

fn integer(value: &V, expect: Domain) -> Result<i128> {
    match value {
        V::Exact(v) if v.domain == expect && v.denominator() == 1 => Ok(v.numerator()),
        V::Wide(v) => match v.repr() {
            Wide::Exact { ratio, domain } if *domain == expect && ratio.is_integer() => {
                ratio.numer().to_i128().ok_or_else(|| {
                    Fault::Range("exact value exceeds its portable columnar range".into())
                })
            }
            _ => Err(Fault::invalid(
                "expected the checked integral columnar domain",
            )),
        },
        _ => Err(Fault::invalid("expected an exact integral columnar value")),
    }
}

fn downcast<T: 'static>(array: &dyn Array) -> Result<&T> {
    array
        .as_any()
        .downcast_ref()
        .ok_or_else(|| Fault::invalid("unexpected decoded column type"))
}

fn downcast_builder<T: 'static>(builder: &mut dyn ArrayBuilder) -> Result<&mut T> {
    builder
        .as_any_mut()
        .downcast_mut()
        .ok_or_else(|| Fault::invalid("unexpected column builder type"))
}
