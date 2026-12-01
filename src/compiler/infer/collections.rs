//! Projection, row lookup, and checked collection element types.
use super::{p, s, Engine, R};
use crate::types::{Prim, Row, Type};

impl Engine<'_> {
    pub(super) fn select(&mut self, sel: &str, src: &Type) -> R<Type> {
        let src = self.resolve(src)?;
        match src {
            Type::Seq(t) | Type::Table(t) => Ok(s(self.select(sel, &t)?)),
            Type::Tuple(ts) => {
                if let Ok(i) = sel.parse::<usize>() {
                    if let Some(t) = i.checked_sub(1).and_then(|i| ts.get(i)) {
                        return Ok(t.clone());
                    }
                }
                Err(self.err(format!("tuple has no position .{sel}")))
            }
            Type::Nominal(ref id) => self
                .schemas
                .get(id)
                .and_then(|row| row.fields.iter().find(|(label, _)| label == sel))
                .map(|(_, field)| field.clone())
                .ok_or_else(|| self.err(format!("schema {} has no field {sel}", id.name))),
            ref ty if ty.nominal_parts().is_some() => self
                .instantiated_schema(ty)
                .and_then(|r| r.fields.into_iter().find(|(k, _)| k == sel))
                .map(|(_, t)| t)
                .ok_or_else(|| self.err(format!("schema {ty} has no field {sel}"))),
            Type::Record(r) => {
                if let Some((_, t)) = r.fields.iter().find(|(n, _)| n == sel) {
                    return Ok(t.clone());
                }
                if r.tail.is_none() {
                    return Err(self.err(format!("record has no field {sel}")));
                }
                let out = self.cx.fresh();
                let row = Type::Record(Row {
                    fields: vec![(sel.into(), out.clone())],
                    tail: Some(self.cx.fresh_row()),
                });
                self.unify(&Type::Record(r), &row)?;
                Ok(out)
            }
            Type::Var(_) => {
                if sel.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                    return Err(self.unsupported("tuple projection needs a concrete tuple arity"));
                }
                let out = self.cx.fresh();
                let row = Type::Record(Row {
                    fields: vec![(sel.into(), out.clone())],
                    tail: Some(self.cx.fresh_row()),
                });
                self.unify(&src, &row)?;
                Ok(out)
            }
            _ => Err(self.err(format!("cannot select .{sel} from {src}"))),
        }
    }

    pub(super) fn collection(&mut self, t: &Type) -> R<Type> {
        match self.resolve(t)? {
            Type::Seq(x) | Type::Table(x) => Ok(*x),
            t @ Type::Var(_) => {
                let out = self.cx.fresh();
                self.unify(&t, &s(out.clone()))?;
                Ok(out)
            }
            t => Err(self.err(format!("expected a sequence or table, found {t}"))),
        }
    }

    pub(super) fn seq_element(&mut self, t: &Type) -> R<Type> {
        let out = self.cx.fresh();
        self.unify(t, &s(out.clone()))?;
        Ok(out)
    }

    pub(super) fn sequence_or_dense_element(&mut self, ty: &Type) -> R<(Type, bool)> {
        if let Some(element) = self.resolve(ty)?.array_element() {
            return Ok((element.clone(), true));
        }
        Ok((self.seq_element(ty)?, false))
    }

    pub(super) fn fold_or_scan_element(&mut self, op: &str, source: &Type) -> R<(Type, bool)> {
        use crate::core::operation::TraversalShape;
        if op == "/:" {
            let ty = self.resolve(source)?;
            if let Type::ApplyCtor(head, item) = ty {
                use crate::types::Class;
                self.req(Class::Foldable, &Class::constructor_obligation(head))?;
                return Ok((*item, false));
            }
            if let Some(item) =
                self.nominal_structure_item(crate::core::operation::ContextMethod::Fold, &ty)
            {
                self.require_nominal_role(crate::core::operation::ContextMethod::Fold, &ty)?;
                return Ok((item.clone(), false));
            }
            if let Some((item, _)) = TraversalShape::single(&ty).and_then(|shape| shape.parts(&ty))
            {
                return Ok((item.clone(), false));
            }
        }
        self.sequence_or_dense_element(source)
    }

    /// Only specialized reductions, unseeded reduction, and scans have a
    /// dense result which proves a dense source. A fold can return a dense
    /// seed from a sequence and must not infer its source this way.
    pub(super) fn reduction_source_hint(&mut self, n: &str, want: Option<&Type>) -> Option<Type> {
        let output = self.resolve_hint(want?)?;
        if n == "+/" && output == p(Prim::S) {
            return Some(s(output));
        }
        let element = output.array_element()?;
        let item = match n {
            "+/" | "*/" => element.clone(),
            ">/" | "</" | "@/" => match element {
                Type::Optional(t) => t.as_ref().clone(),
                Type::Var(_) => self.cx.fresh(),
                _ => return None,
            },
            "&&/" | "||/" => p(Prim::B),
            "\\:" => self.cx.fresh(),
            _ => return None,
        };
        Some(Type::dense_array(item))
    }

    pub(super) fn hint_reduction_source(
        &mut self,
        n: &str,
        source: &Type,
        want: Option<&Type>,
    ) -> R<()> {
        if matches!(self.resolve(source)?, Type::Var(_)) {
            if let Some(hint) = self.reduction_source_hint(n, want) {
                self.unify(source, &hint)?;
            }
        }
        Ok(())
    }

    pub(super) fn row(&self, t: &Type) -> R<Row> {
        match self.resolve(t)? {
            Type::Record(r) => Ok(r),
            ref ty if ty.nominal_parts().is_some() => self
                .instantiated_schema(ty)
                .ok_or_else(|| self.err(format!("unknown record schema {ty}"))),
            x => Err(self.err(format!("expected a record, found {x}"))),
        }
    }
}
