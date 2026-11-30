//! Safe scalar subset over an existing checked layout. Lowering can decline;
//! the original callback remains the executable reference in every plan.
use super::super::Projection;
use crate::{
    builtins::{for_operation, CallbackBehavior, Effect, FailureBehavior},
    hir::{CoreOp, ExprId, ExprKind, HirProgram, LiftMode, Literal, Span, Target},
    hir_eval::{
        as_bool, equal, resources, scalar_binary, Eval, Function, Table, TableSchema, R, V,
    },
    resolve::SymbolId,
    types::{Prim, Type},
};

// Keep proof construction, evaluation and destructor depth bounded even if
// the enclosing Flux expression happens to have more resource headroom.
const NODE_LIMIT: usize = 96;
const DEPTH_LIMIT: u16 = 24;

struct Scalar {
    ty: Prim,
    max_work: usize,
    depth: u16,
    expr: Expr,
}

enum Expr {
    Field(usize),
    Value(V),
    Unary(CoreOp, Box<Scalar>),
    Binary(CoreOp, Box<Scalar>, Box<Scalar>),
    Cases(Vec<(Scalar, Scalar)>, Box<Scalar>),
}

fn slot<'a>(schema: &'a TableSchema, field: &str) -> Option<(usize, &'a Type)> {
    match schema {
        TableSchema::Named(fields) => fields
            .iter()
            .enumerate()
            .find_map(|(slot, (name, ty))| (name == field).then_some((slot, ty))),
        TableSchema::Positional(fields) => {
            let slot = field.parse::<usize>().ok()?.checked_sub(1)?;
            Some((slot, fields.get(slot)?))
        }
    }
}

fn scalar(ty: &Type) -> Option<Prim> {
    match ty {
        Type::Prim(ty @ (Prim::B | Prim::R | Prim::S | Prim::C)) => Some(*ty),
        // Exact operands, optionals, composite keys and arbitrary casts may
        // allocate or fail under the checked host numeric policy.
        _ => None,
    }
}

fn literal(value: &Literal, ty: Prim) -> Option<V> {
    Some(match (value, ty) {
        (Literal::Bool(b), Prim::B) => V::Bool(*b),
        (Literal::Char(c), Prim::C) => V::Char(*c),
        (Literal::Integer(n), Prim::R) => V::Real(*n as f64),
        (Literal::Numeric(text), Prim::R) => {
            let n: f64 = text.strip_suffix('r').unwrap_or(text).parse().ok()?;
            if !n.is_finite() {
                return None;
            }
            V::Real(n)
        }
        _ => return None,
    })
}

fn proved_total(op: CoreOp, inputs: &[&Type], output: Prim) -> Option<()> {
    let contract = for_operation(op)?.execution_contract(inputs, &Type::Prim(output), None);
    (contract.effect == Effect::Pure
        && contract.failure == FailureBehavior::TotalInCheckedScalarDomain
        && contract.callbacks == CallbackBehavior::NoCallbacks
        && !contract.returns_recoverable_failure)
        .then_some(())
}

struct Lower<'a> {
    program: &'a HirProgram,
    schema: &'a TableSchema,
    formal: SymbolId,
    fuel: usize,
}

impl Lower<'_> {
    fn expr(&mut self, id: ExprId, nesting: u16) -> Option<Scalar> {
        self.fuel = self.fuel.checked_sub(1)?;
        if nesting >= DEPTH_LIMIT {
            return None;
        }
        let node = self.program.node(id);
        let ty = scalar(&node.ty)?;
        let (expr, max_work, depth) = match &node.kind {
            ExprKind::Literal(value) => (Expr::Value(literal(value, ty)?), 1, 1),
            ExprKind::Call(Target::Projection(label), args) => {
                let [arg] = args.as_slice() else {
                    return None;
                };
                if !matches!(&self.program.node(*arg).kind, ExprKind::Load(id) if *id == self.formal)
                {
                    return None;
                }
                let (slot, field_type) = slot(self.schema, label)?;
                if node.ty != *field_type {
                    return None;
                }
                (Expr::Field(slot), 2, 2)
            }
            ExprKind::Call(Target::Builtin(op), args)
                if matches!(node.lift_mode, None | Some(LiftMode::Scalar)) =>
            {
                let deepen = nesting + 1;
                match (*op, args.as_slice()) {
                    (CoreOp::Not | CoreOp::Negate | CoreOp::Abs | CoreOp::ToReal, [arg]) => {
                        let arg = self.expr(*arg, deepen)?;
                        if arg.ty != ty
                            || (if *op == CoreOp::Not { Prim::B } else { Prim::R }) != ty
                        {
                            return None;
                        }
                        proved_total(*op, &[&Type::Prim(arg.ty)], ty)?;
                        let meta = (arg.max_work + 2, arg.depth + 1);
                        (Expr::Unary(*op, Box::new(arg)), meta.0, meta.1)
                    }
                    (
                        CoreOp::And
                        | CoreOp::Or
                        | CoreOp::Equal
                        | CoreOp::NotEqual
                        | CoreOp::EqualWhole
                        | CoreOp::Lt
                        | CoreOp::Le
                        | CoreOp::Gt
                        | CoreOp::Ge,
                        [left, right],
                    ) if ty == Prim::B => {
                        let left = self.expr(*left, deepen)?;
                        let right = self.expr(*right, deepen)?;
                        // Strings charge actual UTF-8 lengths at the checked
                        // callback. This fixed-shape plan cannot preflight
                        // those dynamic costs at the authored operation.
                        if left.ty != right.ty
                            || left.ty == Prim::S
                            || (matches!(op, CoreOp::And | CoreOp::Or) && left.ty != Prim::B)
                            || (matches!(op, CoreOp::Lt | CoreOp::Le | CoreOp::Gt | CoreOp::Ge)
                                && left.ty == Prim::B)
                        {
                            return None;
                        }
                        proved_total(*op, &[&Type::Prim(left.ty), &Type::Prim(right.ty)], ty)?;
                        let meta = (
                            left.max_work + right.max_work + 2,
                            left.depth.max(right.depth) + 1,
                        );
                        (
                            Expr::Binary(*op, Box::new(left), Box::new(right)),
                            meta.0,
                            meta.1,
                        )
                    }
                    _ => return None,
                }
            }
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                let otherwise = self.expr(*otherwise, nesting + 1)?;
                if otherwise.ty != ty {
                    return None;
                }
                let (mut work, mut depth) = (otherwise.max_work + 1, otherwise.depth);
                let mut lowered = Vec::new();
                for (condition, output) in branches {
                    let condition = self.expr(*condition, nesting + 1)?;
                    let output = self.expr(*output, nesting + 1)?;
                    if condition.ty != Prim::B || output.ty != ty {
                        return None;
                    }
                    work += condition.max_work + output.max_work;
                    depth = depth.max(condition.depth).max(output.depth);
                    lowered.push((condition, output));
                }
                (Expr::Cases(lowered, Box::new(otherwise)), work, depth + 1)
            }
            _ => return None,
        };
        Some(Scalar {
            ty,
            max_work,
            depth,
            expr,
        })
    }
}

impl Scalar {
    fn value(
        &self,
        table: &Table,
        row: usize,
        slots: Option<&[usize]>,
        work: &mut usize,
    ) -> Option<V> {
        Some(match &self.expr {
            Expr::Field(slot) => {
                *work += self.max_work;
                let slot = match slots {
                    Some(slots) => *slots.get(*slot)?,
                    None => *slot,
                };
                let value = table.cell(row, slot)?;
                let fits = match (&value, self.ty) {
                    (V::Bool(_), Prim::B) | (V::Char(_), Prim::C) | (V::String(_), Prim::S) => true,
                    (V::Real(x), Prim::R) => x.is_finite(),
                    _ => false,
                };
                if !fits {
                    return None;
                }
                value
            }
            Expr::Value(value) => {
                *work += 1;
                value.clone()
            }
            Expr::Unary(op, arg) => {
                let arg = arg.value(table, row, slots, work)?;
                *work += 2;
                match (*op, arg) {
                    (CoreOp::Not, V::Bool(value)) => V::Bool(!value),
                    (CoreOp::Negate, V::Real(value)) => V::Real(-value),
                    (CoreOp::Abs, V::Real(value)) => V::Real(value.abs()),
                    (CoreOp::ToReal, value @ V::Real(_)) => value,
                    _ => return None,
                }
            }
            Expr::Binary(op, left, right) => {
                let left = left.value(table, row, slots, work)?;
                let right = right.value(table, row, slots, work)?;
                *work += 2;
                if *op == CoreOp::EqualWhole {
                    V::Bool(equal(&left, &right))
                } else {
                    scalar_binary(*op, left, right, &Type::Prim(Prim::B)).ok()?
                }
            }
            Expr::Cases(branches, otherwise) => {
                *work += 1;
                for (condition, result) in branches {
                    if as_bool(&condition.value(table, row, slots, work)?).ok()? {
                        return result.value(table, row, slots, work);
                    }
                }
                otherwise.value(table, row, slots, work)?
            }
        })
    }
}

fn predicate(eval: &Eval<'_>, callback: &V, schema: &TableSchema) -> Option<Scalar> {
    let V::Fun(fun) = callback else { return None };
    if fun.bound.is_some() {
        return None;
    }
    let plan = match &fun.code {
        Function::Projection(field) => {
            let (slot, ty) = slot(schema, field)?;
            if *ty != Type::Prim(Prim::B) {
                return None;
            }
            Scalar {
                expr: Expr::Field(slot),
                ty: Prim::B,
                max_work: 0,
                depth: 0,
            }
        }
        Function::User { formals, body, .. } => {
            let [formal] = formals.as_ref() else {
                return None;
            };
            Lower {
                program: eval.p,
                formal: *formal,
                schema,
                fuel: NODE_LIMIT,
            }
            .expr(*body, 0)?
        }
        _ => return None,
    };
    (plan.ty == Prim::B).then_some(plan)
}

struct Scan<'a> {
    schema: &'a TableSchema,
    slots: Option<&'a [usize]>,
    already_proven_work: usize,
    required_depth: u16,
}

struct Selected {
    indices: Vec<usize>,
    memory: resources::MemoryReservation,
    work: usize,
}

impl Selected {
    fn finish(self, eval: &mut Eval<'_>, table: &Table, span: Span) -> R<V> {
        eval.charge_work(self.work, span)
            .and_then(|()| table.gather(self.indices, self.memory, span))
    }
}

fn scan(eval: &Eval<'_>, callback: &V, table: &Table, context: Scan<'_>) -> Option<Selected> {
    let V::Fun(function) = callback else {
        return None;
    };
    let items = if matches!(&function.code, Function::Projection(_)) {
        1
    } else {
        NODE_LIMIT
    };
    let _proof = resources::reserve_for::<[Scalar; 2]>(items).ok()?;
    let predicate = predicate(eval, callback, context.schema)?;
    // Filter tick + application tick per row + the checked maximum HIR
    // callback work. Do not hide the actual first failure when headroom
    // cannot be proved, including work owed by an earlier projection.
    let max_work = table
        .len()
        .checked_mul(predicate.max_work + 1)?
        .checked_add(1)?
        .checked_add(context.already_proven_work)?;
    if max_work > eval.fuel.remaining()
        || eval
            .depth
            .checked_add(predicate.depth.max(context.required_depth))?
            > eval.max_depth
    {
        return None;
    }
    let memory = resources::reserve_for::<usize>(table.len()).ok()?;
    let mut indices = Vec::new();
    indices.try_reserve_exact(table.len()).ok()?;
    let mut work = context.already_proven_work + 1;
    for row in 0..table.len() {
        work += 1;
        if as_bool(&predicate.value(table, row, context.slots, &mut work)?).ok()? {
            indices.push(row);
        }
    }
    Some(Selected {
        indices,
        memory,
        work,
    })
}

pub(super) fn filter(eval: &mut Eval<'_>, callback: &V, table: &Table, span: Span) -> Option<R<V>> {
    if !resources::optimized() || !table.columnar() {
        return None;
    }
    let selected = scan(
        eval,
        callback,
        table,
        Scan {
            schema: table.schema(),
            slots: None,
            already_proven_work: 0,
            required_depth: 0,
        },
    )?;
    Some(selected.finish(eval, table, span))
}

/// Only a total checked alias projection and a total scalar predicate may
/// be reordered. Resolve projected slots via original labels and read the
/// backing columns directly. Retain the projected view (not its boxed rows)
/// for output, and preflight both stages' work/depth and allocations.
pub(super) fn push_filter(
    eval: &mut Eval<'_>,
    table: &Table,
    projection: &V,
    target: &std::rc::Rc<TableSchema>,
    predicate: &V,
    span: Span,
) -> Option<R<V>> {
    if !resources::optimized() || !table.columnar() {
        return None;
    }
    let alias = Projection::lower(eval, projection, table, target)?;
    let _lineage = resources::reserve_for::<usize>(alias.slots.len()).ok()?;
    let mut slots = Vec::new();
    slots.try_reserve_exact(alias.slots.len()).ok()?;
    for label in &alias.slots {
        slots.push(slot(table.schema(), label)?.0);
    }
    let work = table.len().checked_mul(alias.work)?.checked_add(1)?;
    let V::Table(projected) = table.try_project_columns(target.clone(), &alias.slots)? else {
        return None;
    };
    let selected = scan(
        eval,
        predicate,
        table,
        Scan {
            schema: target,
            slots: Some(&slots),
            already_proven_work: work,
            required_depth: alias.depth,
        },
    )?;
    Some(selected.finish(eval, &projected, span))
}

#[cfg(test)]
mod tests {
    use super::{Expr, Lower, Prim, TableSchema, Type};
    use crate::{
        parser,
        semantic::{self, Mode, Policy},
    };

    #[test]
    fn conditional_column_proof_records_exact_roots_and_declines_partial_primitives() {
        let parsed = parser::parse_historical(
            r#"
good(x:.{ok:b; value:r;}):b := ?{
    .ok x : > (:r .value x) 0r;
    _ : 0b;
};
bad(x:.{ok:b; value:r;}):b := > (/ 1r .value x) 0r;
"#,
        )
        .unwrap();
        let prepared = semantic::prepare(&parsed, Mode::Script, Policy::TypedOnly).unwrap();
        let program = prepared.hir().unwrap();
        let schema = TableSchema::Named(vec![
            ("value".into(), Type::Prim(Prim::R)),
            ("ok".into(), Type::Prim(Prim::B)),
        ]);
        let mut admitted = 0;
        let mut declined = 0;
        for definition in program.groups.iter().flatten() {
            let [formal] = definition.formals.as_slice() else {
                continue;
            };
            let lowered = Lower {
                program,
                schema: &schema,
                formal: *formal,
                fuel: super::NODE_LIMIT,
            }
            .expr(definition.body, 0);
            if let Some(proof) = lowered {
                admitted += 1;
                assert!(matches!(proof.expr, Expr::Cases(..)));
                assert_eq!(proof.ty, Prim::B);
                assert_eq!((proof.depth, proof.max_work), (5, 11));
            } else {
                declined += 1;
            }
        }
        assert_eq!((admitted, declined), (1, 1));
    }
}
