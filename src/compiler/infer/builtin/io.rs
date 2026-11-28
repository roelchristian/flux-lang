//! Type/schema validation for CSV and JSON operations.
use super::super::{a, p, result, s, Engine, R};
use crate::types::{NominalId, Prim, Type};
use std::collections::HashSet;

impl Engine<'_> {
    pub(super) fn csv_read_type(&mut self, want: Option<&Type>) -> R<Type> {
        let ok = match want.map(|t| self.cx.resolve(t)) {
            Some(Type::Action(t)) => match *t {
                Type::Result(t, _) => match *t {
                    Type::Table(row) => {
                        self.csv_row(&row)?;
                        Type::Table(row)
                    }
                    _ => s(s(p(Prim::S))),
                },
                _ => s(s(p(Prim::S))),
            },
            _ => s(s(p(Prim::S))),
        };
        Ok(a(result(ok, Self::standard_type("csverr"))))
    }

    pub(super) fn binary_fold_seed(&self, want: Option<&Type>) -> Option<Type> {
        if let Some(Type::Action(result)) = want.map(|ty| self.cx.resolve(ty)) {
            if let Type::Result(value, _) = *result {
                return Some(*value);
            }
        }
        None
    }

    pub(super) fn binary_fold_type(&mut self, seed: &Type, function: &Type) -> R<Type> {
        use super::super::f;
        let row = self.cx.fresh();
        let input = Type::Table(Box::new(row.clone()));
        self.unify(function, &f(seed.clone(), f(input, seed.clone())))?;
        let row = self.cx.resolve(&row);
        self.binary_row(&row)?;
        Ok(a(result(seed.clone(), Self::standard_type("dataerr"))))
    }

    pub(super) fn binary_read_type(&mut self, want: Option<&Type>) -> R<Type> {
        let input = want.map(|ty| self.cx.resolve(ty));
        if let Some(Type::Action(result_type)) = input {
            if let Type::Result(ok, _) = *result_type {
                if let Type::Table(row) = *ok {
                    self.binary_row(&row)?;
                    return Ok(a(result(Type::Table(row), Self::standard_type("dataerr"))));
                }
            }
        }
        Err(self.err("typed Arrow/Parquet read requires a closed named table result annotation"))
    }

    pub(super) fn binary_write_type(&mut self, ty: &Type) -> R<Type> {
        if let Type::Table(row) = self.cx.resolve(ty) {
            self.binary_row(&row)?;
            Ok(a(result(p(Prim::Unit), Self::standard_type("dataerr"))))
        } else {
            Err(self.err("Arrow/Parquet write requires a typed table"))
        }
    }

    fn binary_row(&mut self, ty: &Type) -> R<()> {
        let row = self.row(ty)?;
        if row.fields.is_empty() || row.tail.is_some() {
            return Err(self.err("Arrow/Parquet requires a closed nonempty named schema"));
        }
        // External representation compatibility (wide values, exact scales,
        // nested encodings) is checked by the suspended codec on execution.
        Ok(())
    }

    pub(super) fn csv_row(&mut self, t: &Type) -> R<()> {
        let r = self.row(t)?;
        if r.fields.is_empty() || r.tail.is_some() {
            return Err(self.err("CSV requires a closed nonempty row schema"));
        }
        for (name, t) in r.fields {
            let t = self.cx.resolve(&t);
            let t = if let Type::Optional(t) = t { *t } else { t };
            if !matches!(
                t,
                Type::Prim(
                    Prim::N | Prim::Z | Prim::Q | Prim::D | Prim::R | Prim::B | Prim::S | Prim::C
                )
            ) {
                return Err(self.err(format!("unsupported CSV column type for {name}: {t}")));
            }
        }
        Ok(())
    }

    pub(super) fn json_decodable(&self, typ: &Type, seen: &mut HashSet<NominalId>) -> bool {
        use Prim::*;
        match self.cx.resolve(typ) {
            Type::Prim(N | Z | Q | D | B | S | C | Unit) => true,
            Type::Optional(t) => {
                !matches!(t.as_ref(), Type::Optional(_) | Type::Prim(Unit))
                    && self.json_decodable(&t, seen)
            }
            Type::Seq(t) => self.json_decodable(&t, seen),
            Type::Tuple(ts) => ts.iter().all(|t| self.json_decodable(t, seen)),
            Type::Record(r) => {
                r.tail.is_none() && r.fields.iter().all(|(_, t)| self.json_decodable(t, seen))
            }
            Type::Nominal(n) => {
                !seen.insert(n.clone())
                    || self.schemas.get(&n).is_some_and(|r| {
                        r.tail.is_none()
                            && r.fields.iter().all(|(_, t)| self.json_decodable(t, seen))
                    })
            }
            _ => false,
        }
    }
}
