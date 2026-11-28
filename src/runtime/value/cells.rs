//! Conversion between external CSV cell text and checked scalar values.
use super::V;
use crate::hir_eval::{
    decimal, domain, finite, parse_exact_value, rational, repr, wide, Domain, Exact, NumericResult,
    OVERFLOW,
};
use crate::types::{Prim, Type};
use num_bigint::BigInt;
use std::{borrow::Cow, rc::Rc};

pub(in crate::hir_eval) fn read_cell(s: &str, ty: &Type) -> NumericResult<V> {
    if let Type::Optional(inner) = ty {
        return if s.is_empty() {
            Ok(V::Optional(None))
        } else {
            Ok(V::Optional(Some(Rc::new(read_cell(s, inner)?))))
        };
    }
    Ok(match ty {
        Type::Prim(Prim::S) => V::String(super::Text::copy(s)?),
        Type::Prim(Prim::C) => {
            let mut i = s.chars();
            match (i.next(), i.next()) {
                (Some(c), None) => V::Char(c),
                _ => return Err("expected a single character"),
            }
        }
        Type::Prim(Prim::B) => match s {
            "true" | "1b" => V::Bool(true),
            "false" | "0b" => V::Bool(false),
            _ => return Err("expected true, false, 1b, or 0b"),
        },
        Type::Prim(Prim::N | Prim::Z) => parse_exact_value(s, domain(ty).expect("known domain"))?,
        Type::Prim(Prim::Q) => {
            if let Some((a, b)) = s.split_once('/') {
                // Use the fast bounded parser when possible.
                match (a.parse::<i128>(), b.parse::<i128>()) {
                    (Ok(a), Ok(b)) => match Exact::new(a, b, Domain::Rational) {
                        Ok(v) => V::Exact(v),
                        Err(e) if e == OVERFLOW => rational(BigInt::from(a), BigInt::from(b))?,
                        Err(e) => return Err(e),
                    },
                    _ => rational(wide::parse_int(a)?, wide::parse_int(b)?)?,
                }
            } else {
                if s.is_empty()
                    || s.bytes()
                        .any(|b| !matches!(b, b'0'..=b'9' | b'-' | b'+' | b'.'))
                {
                    return Err("expected a decimal or rational");
                }
                parse_exact_value(s, Domain::Rational)?
            }
        }
        Type::Prim(Prim::D) => decimal::decimal_literal(s)?,
        Type::Prim(Prim::R) => finite(s.parse().map_err(|_| "expected a finite real")?)?,
        _ => return Err("CSV schema contains an unsupported column type"),
    })
}
fn writable_scalar(v: &V) -> NumericResult<Option<&V>> {
    match v {
        V::Optional(None) => Ok(None),
        V::Optional(Some(value)) => match writable_scalar(value)? {
            None => Err("present optional cell encodes as blank and would be read as ?0"),
            Some(V::String(s)) if s.is_empty() => {
                Err("present optional cell encodes as blank and would be read as ?0")
            }
            scalar => Ok(scalar),
        },
        V::String(_) | V::Char(_) | V::Bool(_) | V::Exact(_) | V::Wide(_) | V::Real(_) => {
            Ok(Some(v))
        }
        _ => Err("unsupported CSV output cell type"),
    }
}

pub(in crate::hir_eval) fn check_write_cell(v: &V) -> NumericResult<()> {
    writable_scalar(v).map(|_| ())
}

pub(in crate::hir_eval) fn write_cell(v: &V) -> NumericResult<Cow<'_, str>> {
    Ok(match writable_scalar(v)? {
        Some(V::String(s)) => Cow::Borrowed(s),
        Some(V::Char(c)) => Cow::Owned(c.to_string()),
        Some(V::Bool(b)) => Cow::Borrowed(if *b { "true" } else { "false" }),
        Some(v @ (V::Exact(_) | V::Wide(_) | V::Real(_))) => Cow::Owned(repr(v)),
        None => Cow::Borrowed(""),
        _ => unreachable!("validated CSV scalar"),
    })
}
