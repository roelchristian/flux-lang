//! Execution proofs subordinate to validated HIR. Never pushes a callback
//! across another eager table operation, even when both are pure.
use super::{
    cancellation, canonical_key_work, error, resources, wide, Eval, Function, Key, Rc, Span, Table,
    TableSchema, R, V,
};
use crate::hir::{ExprKind, Target};

pub(super) mod grouping;
pub(super) mod inspection;
pub(super) mod query;
pub(super) mod window;

/// Estimate canonical traversal from source metadata before allocating or
/// normalizing keys. In particular, a decimal's stored scale remains work
/// even when normalization collapses the value to a tiny zero ratio.
fn key_work(value: &V, limit: usize, span: Span) -> R<usize> {
    struct Work {
        bytes: usize,
        limit: usize,
        cancellation: cancellation::Periodic,
    }
    impl Work {
        fn add(&mut self, bytes: usize, span: Span) -> R<()> {
            self.bytes = self
                .bytes
                .checked_add(bytes)
                .filter(|total| {
                    canonical_key_work(total.saturating_sub(size_of::<Key>())) <= self.limit
                })
                .ok_or_else(|| error(span, resources::WORK_LIMIT))?;
            Ok(())
        }

        fn visit(&mut self, value: &V, depth: usize, span: Span) -> R<()> {
            self.cancellation.step().map_err(|why| error(span, why))?;
            if depth >= 128 {
                return Err(error(
                    span,
                    "relational key exceeds supported hash complexity or resource limit",
                ));
            }
            self.add(size_of::<Key>(), span)?;
            match value {
                V::Wide(value) => {
                    let bits = match value.repr() {
                        wide::Wide::Exact { ratio, .. } => {
                            ratio.numer().bits().saturating_add(ratio.denom().bits())
                        }
                        wide::Wide::Decimal(value) => value
                            .storage_bits()
                            .saturating_add(u64::from(value.scale()).saturating_mul(4).max(1)),
                    };
                    let bytes = usize::try_from(bits.div_ceil(8))
                        .map_err(|_| error(span, resources::WORK_LIMIT))?;
                    self.add(bytes, span)?;
                }
                V::String(value) => self.add(value.len(), span)?,
                V::Optional(Some(value)) => self.visit(value, depth + 1, span)?,
                V::Tuple(values) => {
                    for value in values.iter() {
                        self.visit(value, depth + 1, span)?;
                    }
                }
                V::Variant(value) => {
                    for value in value.fields.iter() {
                        self.visit(value, depth + 1, span)?;
                    }
                }
                V::Record(fields) => {
                    let slot = size_of::<(Box<str>, Key)>() - size_of::<Key>();
                    let slots = fields
                        .len()
                        .checked_mul(slot)
                        .ok_or_else(|| error(span, resources::WORK_LIMIT))?;
                    self.add(slots, span)?;
                    for (name, value) in fields.iter() {
                        self.add(name.len(), span)?;
                        self.visit(value, depth + 1, span)?;
                    }
                }
                V::Exact(_)
                | V::Real(_)
                | V::Bool(_)
                | V::Char(_)
                | V::Unit
                | V::Optional(None) => {}
                _ => {
                    return Err(error(
                        span,
                        "relational key exceeds supported hash complexity or resource limit",
                    ))
                }
            }
            Ok(())
        }
    }
    let mut work = Work {
        bytes: 0,
        limit,
        cancellation: cancellation::Periodic::new(),
    };
    work.visit(value, 0, span)?;
    Ok(canonical_key_work(
        work.bytes.saturating_sub(size_of::<Key>()),
    ))
}

struct Projection<'a> {
    slots: Vec<&'a str>,
    target: Rc<TableSchema>,
    /// Number of original evaluator ticks per row.
    work: usize,
    depth: u16,
}

impl<'a> Projection<'a> {
    fn lower(
        eval: &Eval<'a>,
        callback: &V,
        table: &Table,
        target: &Rc<TableSchema>,
    ) -> Option<Self> {
        let V::Fun(fun) = callback else { return None };
        if fun.bound.is_some() {
            return None;
        }
        let Function::User { descriptor, .. } = &fun.code else {
            return None;
        };
        let [row] = descriptor.formals.as_ref() else {
            return None;
        };
        let (TableSchema::Named(source), TableSchema::Named(output)) =
            (table.schema().as_ref(), target.as_ref())
        else {
            return None;
        };
        let ExprKind::Record(fields) = &eval.p.node(descriptor.body).kind else {
            return None;
        };
        if fields.len() != output.len() {
            return None;
        }

        let mut slots = Vec::with_capacity(fields.len());
        for ((label, expression), (output_label, output_type)) in fields.iter().zip(output) {
            if label.as_ref() != output_label {
                return None;
            }
            let node = eval.p.node(*expression);
            let ExprKind::Call(Target::Projection(field), operands) = &node.kind else {
                return None;
            };
            let [operand] = operands.as_slice() else {
                return None;
            };
            if !matches!(&eval.p.node(*operand).kind, ExprKind::Load(id) if id == row) {
                return None;
            }
            // No conversions, captures, open-row lookups, or other
            // computations may be inferred from physical column storage.
            if node.ty != *output_type
                || !source
                    .iter()
                    .any(|(name, ty)| name.as_str() == field.as_ref() && ty == output_type)
            {
                return None;
            }
            slots.push(field.as_ref());
        }
        let work = fields.len().checked_mul(2)?.checked_add(2)?;
        Some(Self {
            slots,
            target: target.clone(),
            work,
            depth: if fields.is_empty() { 1 } else { 3 },
        })
    }

    fn run(self, eval: &mut Eval<'_>, table: &Table, span: Span) -> Option<R<V>> {
        let work = table.len().checked_mul(self.work)?;
        // Leave the original loop in charge of the exact first failing
        // source span when depth, work or physical layout cannot be admitted.
        if work > eval.fuel.remaining() || eval.depth.checked_add(self.depth)? > eval.max_depth {
            return None;
        }
        let result = table.try_project_columns(self.target, &self.slots)?;
        Some(eval.charge_work(work, span).map(|()| result))
    }
}

pub(super) fn project(
    eval: &mut Eval<'_>,
    callback: &V,
    table: &Table,
    target: &Rc<TableSchema>,
    span: Span,
) -> Option<R<V>> {
    if !resources::optimized() || !table.columnar() {
        return None;
    }
    Projection::lower(eval, callback, table, target)?.run(eval, table, span)
}
