//! Same-type field accessors. Path construction is admitted only for authored
//! selectors; runtime labels are private, never strings supplied by a program.
use crate::{
    hir::{CoreOp, Span},
    hir_eval::{error, invariant, named, resources, Eval, Function, R, V},
    types::Type,
};
use std::rc::Rc;

struct Field {
    label: Box<str>,
    _memory: resources::MemoryReservation,
}

pub(super) struct Path {
    fields: Vec<Rc<Field>>,
    _memory: resources::MemoryReservation,
}

fn capacity(n: usize, span: Span) -> R<()> {
    if n > resources::limits().max_elements {
        return Err(error(span, "record/path element limit exceeded"));
    }
    Ok(())
}

fn path(cap: usize, span: Span, make: impl FnOnce() -> Vec<Rc<Field>>) -> R<V> {
    capacity(cap, span)?;
    let memory = resources::reserve_for::<Rc<Field>>(cap).map_err(|e| error(span, e))?;
    Ok(V::Lens(Rc::new(Path {
        fields: make(),
        _memory: memory,
    })))
}

fn label(selector: &V, span: Span) -> R<&str> {
    if let V::Fun(f) = selector {
        if let Function::Projection(label, _) = &f.code {
            if f.bound.is_none() {
                return Ok(label);
            }
        }
    }
    Err(invariant(span, "missing admitted field selector"))
}

use crate::hir_eval::value::Record;

// Keep sharing sibling payloads; copy only the header, labels, and selected
// value at each level. One admission point also covers merge and restriction.
fn record<'a>(
    n: usize,
    span: Span,
    fields: impl Iterator<Item = (&'a str, &'a V)> + Clone,
    update: Option<(usize, V)>,
) -> R<V> {
    capacity(n, span)?;
    let names = fields.clone().map(|(name, _)| name);
    let mut update = update;
    let values = fields.enumerate().map(|(i, (_, value))| {
        let value = if update.as_ref().is_some_and(|(at, _)| *at == i) {
            update.take().expect("checked update index").1
        } else {
            value.clone()
        };
        Ok(value)
    });
    Ok(V::Record(Record::pack_at(n, names, span, values)?))
}

// Linked path labels are statically validated; named fields, not physical
// indices, accommodate reordered but type-equivalent structural rows.
fn locate<'a>(row: &'a V, name: &str, eval: &mut Eval<'_>, span: Span) -> R<(&'a Record, usize)> {
    let fields = named(row, span)?;
    for (i, (key, _)) in fields.iter().enumerate() {
        eval.tick(span)?;
        if key == name {
            return Ok((fields, i));
        }
    }
    Err(invariant(span, "admitted field path missing from record"))
}

fn find_focus<'a>(
    path: &Path,
    mut focus: &'a V,
    eval: &mut Eval<'_>,
    span: Span,
    mut parent: impl FnMut(&'a Record, usize),
) -> R<&'a V> {
    for field in &path.fields {
        let (fields, idx) = locate(focus, &field.label, eval, span)?;
        parent(fields, idx);
        focus = fields.get(idx).expect("located field").1;
    }
    Ok(focus)
}

fn replace_field(fields: &Record, idx: usize, value: V, eval: &mut Eval<'_>, span: Span) -> R<V> {
    eval.charge_work(fields.len(), span)?;
    record(fields.len(), span, fields.iter(), Some((idx, value)))
}

/// Owned record headers share the same backing as the input while the VM
/// suspends the native operation to run its checked callback.
pub(in crate::hir_eval) struct RecordUpdate {
    parents: Vec<(Record, usize)>,
    _scratch: resources::MemoryReservation,
    optional: bool,
}

impl RecordUpdate {
    pub(in crate::hir_eval) fn prepare(
        lens: &V,
        row: &V,
        optional: bool,
        eval: &mut Eval<'_>,
        span: Span,
    ) -> R<Option<(V, Self)>> {
        let V::Lens(path) = lens else {
            return Err(invariant(span, "missing checked record lens"));
        };
        let row = if optional {
            match row {
                V::Optional(None) => return Ok(None),
                V::Optional(Some(row)) => row.as_ref(),
                _ => return Err(invariant(span, "missing checked optional record")),
            }
        } else {
            row
        };
        let count = path.fields.len();
        let scratch =
            resources::reserve_for::<(Record, usize)>(count).map_err(|why| error(span, why))?;
        let mut parents = Vec::with_capacity(count);
        let focus = find_focus(path, row, eval, span, |fields, idx| {
            parents.push((fields.clone(), idx));
        })?;
        Ok(Some((
            focus.clone(),
            Self {
                parents,
                _scratch: scratch,
                optional,
            },
        )))
    }

    pub(in crate::hir_eval) fn finish(self, mut value: V, eval: &mut Eval<'_>, span: Span) -> R<V> {
        for (fields, idx) in self.parents.into_iter().rev() {
            value = replace_field(&fields, idx, value, eval, span)?;
        }
        Ok(if self.optional {
            V::Optional(Some(Rc::new(value)))
        } else {
            value
        })
    }
}

pub(super) fn apply(
    op: CoreOp,
    args: &[V],
    inputs: &[Type],
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    match (op, args) {
        (RecPath, [selector]) => {
            let label = label(selector, span)?;
            let memory = resources::reserve(label.len().saturating_add(size_of::<Field>()))
                .map_err(|e| error(span, e))?;
            path(1, span, || {
                vec![Rc::new(Field {
                    label: label.into(),
                    _memory: memory,
                })]
            })
        }
        (RecThen, [V::Lens(outer), V::Lens(inner)]) => {
            let n = outer
                .fields
                .len()
                .checked_add(inner.fields.len())
                .ok_or_else(|| error(span, "path length overflow"))?;
            capacity(n, span)?;
            eval.charge_work(n, span)?;
            path(n, span, || {
                outer.fields.iter().chain(&inner.fields).cloned().collect()
            })
        }
        (RecMerge, [a, b]) => {
            let (a, b) = (named(a, span)?, named(b, span)?);
            let n = a
                .len()
                .checked_add(b.len())
                .ok_or_else(|| error(span, "record width overflow"))?;
            eval.charge_work(n, span)?;
            record(n, span, a.iter().chain(b.iter()), None)
        }
        (RecDrop, [selector, row]) => {
            let (fields, idx) = locate(row, label(selector, span)?, eval, span)?;
            eval.charge_work(fields.len(), span)?;
            record(
                fields.len() - 1,
                span,
                fields.iter().take(idx).chain(fields.iter().skip(idx + 1)),
                None,
            )
        }
        (RecGet | RecPreview | RecSet | RecOver | RecOverSome, [V::Lens(path), rest @ ..]) => {
            let optional = matches!(op, RecPreview | RecOverSome);
            let row = rest
                .last()
                .ok_or_else(|| invariant(span, "missing record operand"))?;
            let focus = if optional {
                match row {
                    V::Optional(None) => return Ok(V::Optional(None)),
                    V::Optional(Some(some)) => some.as_ref(),
                    _ => return Err(invariant(span, "missing checked optional record")),
                }
            } else {
                row
            };
            let update = matches!(op, RecSet | RecOver | RecOverSome);
            let count = if update { path.fields.len() } else { 0 };
            let _scratch =
                resources::reserve_for::<(&Record, usize)>(count).map_err(|e| error(span, e))?;
            let mut parents = Vec::with_capacity(count);
            let focus = find_focus(path, focus, eval, span, |fields, idx| {
                if update {
                    parents.push((fields, idx));
                }
            })?;
            let mut out = match op {
                RecSet => rest[0].clone(),
                RecOver | RecOverSome => {
                    let (_, ty) = inputs
                        .first()
                        .and_then(Type::lens_parts)
                        .ok_or_else(|| invariant(span, "missing focus type for rec.over"))?;
                    eval.apply_unary(rest[0].clone(), focus.clone(), ty.clone(), ty.clone(), span)?
                }
                _ => focus.clone(),
            };
            for (fields, idx) in parents.into_iter().rev() {
                out = replace_field(fields, idx, out, eval, span)?;
            }
            Ok(if optional {
                V::Optional(Some(Rc::new(out)))
            } else {
                out
            })
        }
        _ => Err(invariant(span, "invalid record operation operands")),
    }
}
