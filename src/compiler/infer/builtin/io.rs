//! Type/schema validation for CSV and JSON operations.
use super::super::{a, p, result, s, Engine, R};
use crate::types::{Prim, Type};

impl Engine<'_> {
    pub(super) fn csv_read_type(&mut self, want: Option<&Type>) -> R<Type> {
        let ok = match want.map(|t| self.resolve(t)).transpose()? {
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

    pub(super) fn csv_decode_type(&mut self, want: Option<&Type>) -> R<Type> {
        if let Some(Type::Result(ok, _)) = want.map(|t| self.resolve(t)).transpose()? {
            if let Type::Table(row) = *ok {
                self.csv_row(&row)?;
                return Ok(result(Type::Table(row), Self::standard_type("csverr")));
            }
        }
        Err(self.err("csv.decode requires a closed named table success type annotation"))
    }

    pub(super) fn csv_encode_type(&mut self, ty: &Type) -> R<Type> {
        let Type::Table(row) = self.resolve(ty)? else {
            return Err(self.err("csv.encode requires a statically known table schema"));
        };
        self.csv_row(&row)?;
        Ok(result(p(Prim::S), Self::standard_type("csverr")))
    }

    pub(super) fn binary_fold_seed(&self, want: Option<&Type>) -> Option<Type> {
        if let Some(Type::Action(result)) = want.and_then(|ty| self.resolve_hint(ty)) {
            if let Type::Result(value, _) = *result {
                return Some(*value);
            }
        }
        None
    }

    pub(super) fn binary_fold_callback(seed: &Type, row: Type, until: bool) -> Type {
        use super::super::f;
        let input = Type::Table(Box::new(row));
        let step = if until {
            Type::Tuple(vec![seed.clone(), p(Prim::B)])
        } else {
            seed.clone()
        };
        f(seed.clone(), f(input, step))
    }

    pub(super) fn binary_fold_type(
        &mut self,
        seed: &Type,
        function: &Type,
        until: bool,
    ) -> R<Type> {
        let row = self.cx.fresh();
        self.unify(
            function,
            &Self::binary_fold_callback(seed, row.clone(), until),
        )?;
        let row = self.resolve(&row)?;
        self.binary_row(&row)?;
        Ok(a(result(seed.clone(), Self::standard_type("dataerr"))))
    }

    pub(super) fn binary_read_type(&mut self, want: Option<&Type>) -> R<Type> {
        let input = want.map(|ty| self.resolve(ty)).transpose()?;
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
        if let Type::Table(row) = self.resolve(ty)? {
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
            let t = self.resolve(&t)?;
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

    pub(super) fn json_decodable(&self, typ: &Type) -> bool {
        crate::types::json_decodable(
            typ,
            |typ| self.resolve_hint(typ),
            |typ| self.instantiated_schema(typ).map(|row| row.fields),
        )
    }
}
