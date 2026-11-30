//! Checked types for deferred relational stages and their materialization.
use super::super::{b, f, p, Engine, Env, R};
use crate::parser::Expr;
use crate::types::{Class, Prim, Row, Type};

impl Engine<'_> {
    pub(super) fn query_collection_types(
        &mut self,
        op: crate::hir::CoreOp,
        inputs: &[Type],
    ) -> R<Type> {
        use crate::hir::CoreOp::*;
        let row = self.query_row(&inputs[1], "query collection stage")?;
        let result = if op == QueryFilter {
            p(Prim::B)
        } else {
            self.cx.fresh()
        };
        self.unify(&inputs[0], &f(row.clone(), result.clone()))?;
        if matches!(op, QuerySortAsc | QuerySortDesc) {
            self.req(Class::Ord, &result)?;
        }
        Ok(Type::query(row))
    }

    pub(super) fn query_collection_call(
        &mut self,
        env: &Env,
        op: crate::hir::CoreOp,
        callback: &Expr,
        source: Type,
        effect: bool,
    ) -> R<Type> {
        use crate::hir::CoreOp::*;
        let row = self.query_row(&source, "query collection stage")?;
        let result = if op == QueryFilter {
            p(Prim::B)
        } else {
            self.cx.fresh()
        };
        let expected = f(row, result);
        let callback = self.expr(env, callback, Some(&expected), effect)?;
        if callback == Type::Never {
            Ok(Type::Never)
        } else {
            self.query_collection_types(op, &[callback, source])
        }
    }

    fn query_row(&mut self, actual: &Type, op: &str) -> R<Type> {
        let actual = self.resolve(actual)?;
        if let Some(row) = actual.query_row() {
            return Ok(row.clone());
        }
        if matches!(actual, Type::Var(_)) {
            let row = self.cx.fresh();
            self.unify(&actual, &Type::query(row.clone()))?;
            return Ok(row);
        }
        Err(self.err(format!("{op} expects a deferred query, found {actual}")))
    }

    pub(super) fn query_call(
        &mut self,
        env: &Env,
        op: &str,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        let wanted = want.map(|ty| self.resolve(ty)).transpose()?;
        let out_row = wanted.as_ref().and_then(Type::query_row).cloned();
        if op == "query.from" {
            let context = out_row.map(|r| Type::Table(b(r)));
            let input = self.expr(env, &args[0], context.as_ref(), effect)?;
            return if input == Type::Never {
                Ok(Type::Never)
            } else {
                self.query_types(op, &[input], want)
            };
        }
        if is_join(op) {
            let left = self.expr(env, &args[2], None, effect)?;
            let right = self.expr(env, &args[3], None, effect)?;
            if left == Type::Never || right == Type::Never {
                return Ok(Type::Never);
            }
            let row_a = self.query_row(&left, op)?;
            let row_b = self.query_row(&right, op)?;
            let key = self.cx.fresh();
            let lf = self.expr(env, &args[0], Some(&f(row_a, key.clone())), effect)?;
            let rf = self.expr(env, &args[1], Some(&f(row_b, key)), effect)?;
            if lf == Type::Never || rf == Type::Never {
                return Ok(Type::Never);
            }
            return self.query_types(op, &[lf, rf, left, right], want);
        }
        let context = match (op, wanted) {
            ("query.run", Some(Type::Table(row))) => Some(Type::query(*row)),
            (
                "query.select" | "query.aggregate" | "query.window" | "query.reshape"
                | "query.explain" | "query.profile",
                _,
            ) => None,
            (_, wanted) => wanted.filter(|ty| ty.query_row().is_some()),
        };
        let source = self.expr(
            env,
            args.last().expect("checked query arity"),
            context.as_ref(),
            effect,
        )?;
        if source == Type::Never {
            return Ok(Type::Never);
        }
        let row = self.query_row(&source, op)?;
        let mut checked = Vec::with_capacity(args.len());
        match op {
            "query.select" | "query.filter" | "query.sort" => {
                let result = match op {
                    "query.select" => out_row.unwrap_or_else(|| self.cx.fresh()),
                    "query.filter" => p(Prim::B),
                    _ => self.cx.fresh(),
                };
                checked.push(self.expr(env, &args[0], Some(&f(row, result)), effect)?);
                if op == "query.sort" {
                    checked.push(self.expr(env, &args[1], Some(&p(Prim::B)), effect)?);
                }
            }
            "query.window" | "query.reshape" => {
                let mapped = if op == "query.reshape" {
                    Type::Table(b(out_row.unwrap_or_else(|| self.cx.fresh())))
                } else {
                    Type::Seq(b(self.cx.fresh()))
                };
                checked.push(self.expr(
                    env,
                    &args[0],
                    Some(&f(Type::Table(b(row)), mapped)),
                    effect,
                )?);
            }
            "query.aggregate" => {
                let key = self.cx.fresh();
                let result = out_row.unwrap_or_else(|| self.cx.fresh());
                checked.push(self.expr(
                    env,
                    &args[0],
                    Some(&f(row.clone(), key.clone())),
                    effect,
                )?);
                let reducer = f(key, f(Type::Table(b(row)), result));
                checked.push(self.expr(env, &args[1], Some(&reducer), effect)?);
            }
            "query.limit" => checked.push(self.expr(env, &args[0], Some(&p(Prim::N)), effect)?),
            "query.distinct" | "query.run" | "query.explain" | "query.profile" => {}
            _ => unreachable!("registered deferred query"),
        }
        checked.push(source);
        if checked.contains(&Type::Never) {
            Ok(Type::Never)
        } else {
            self.query_types(op, &checked, want)
        }
    }

    pub(super) fn query_types(
        &mut self,
        op: &str,
        inputs: &[Type],
        want: Option<&Type>,
    ) -> R<Type> {
        if op == "query.from" {
            return Ok(Type::query(self.table_row(&inputs[0], op)?));
        }
        if is_join(op) {
            use Type::Tuple;
            let left = self.query_row(&inputs[2], op)?;
            let right = self.query_row(&inputs[3], op)?;
            let key = self.cx.fresh();
            self.unify(&inputs[0], &f(left.clone(), key.clone()))?;
            self.unify(&inputs[1], &f(right.clone(), key.clone()))?;
            self.req(Class::Hash, &key)?;
            return Ok(Type::query(match op {
                "query.join" => Tuple(vec![left, right]),
                "query.left" => Tuple(vec![left, super::super::o(right)]),
                _ => left,
            }));
        }
        let row = self.query_row(inputs.last().expect("checked query arity"), op)?;
        match op {
            "query.select" => {
                let new_row = want
                    .map(|ty| self.resolve(ty))
                    .transpose()?
                    .and_then(|ty| ty.query_row().cloned())
                    .unwrap_or_else(|| self.cx.fresh());
                self.unify(&inputs[0], &f(row, new_row.clone()))?;
                self.selectable_row(&new_row)?;
                Ok(Type::query(new_row))
            }
            "query.filter" => {
                self.unify(&inputs[0], &f(row.clone(), p(Prim::B)))?;
                Ok(Type::query(row))
            }
            "query.sort" => {
                let key = self.cx.fresh();
                self.unify(&inputs[0], &f(row.clone(), key.clone()))?;
                self.unify(&inputs[1], &p(Prim::B))?;
                self.req(Class::Ord, &key)?;
                Ok(Type::query(row))
            }
            "query.limit" => {
                self.unify(&inputs[0], &p(Prim::N))?;
                Ok(Type::query(row))
            }
            "query.distinct" => {
                self.req(Class::Eq, &row)?;
                Ok(Type::query(row))
            }
            "query.aggregate" => {
                let key = self.cx.fresh();
                let result = want
                    .map(|ty| self.resolve(ty))
                    .transpose()?
                    .and_then(|ty| ty.query_row().cloned())
                    .unwrap_or_else(|| self.cx.fresh());
                self.unify(&inputs[0], &f(row.clone(), key.clone()))?;
                self.unify(
                    &inputs[1],
                    &f(key.clone(), f(Type::Table(b(row)), result.clone())),
                )?;
                self.req(Class::Hash, &key)?;
                self.selectable_row(&result)?;
                Ok(Type::query(result))
            }
            "query.window" => {
                let value = self.cx.fresh();
                self.unify(
                    &inputs[0],
                    &f(Type::Table(b(row.clone())), Type::Seq(b(value.clone()))),
                )?;
                Ok(Type::query(Type::Tuple(vec![row, value])))
            }
            "query.reshape" => {
                let value = want
                    .map(|ty| self.resolve(ty))
                    .transpose()?
                    .and_then(|ty| ty.query_row().cloned())
                    .unwrap_or_else(|| self.cx.fresh());
                self.unify(
                    &inputs[0],
                    &f(Type::Table(b(row)), Type::Table(b(value.clone()))),
                )?;
                self.selectable_row(&value)?;
                Ok(Type::query(value))
            }
            "query.profile" => Ok(Type::Record(Row {
                fields: [
                    ("plan", p(Prim::S)),
                    ("rows", p(Prim::N)),
                    ("work", p(Prim::N)),
                    ("table", Type::Table(b(row))),
                ]
                .into_iter()
                .map(|(name, ty)| (name.into(), ty))
                .collect(),
                tail: None,
            })),
            "query.explain" => Ok(p(Prim::S)),
            "query.run" => Ok(Type::Table(b(row))),
            _ => unreachable!("registered deferred query"),
        }
    }
}

fn is_join(op: &str) -> bool {
    matches!(
        op,
        "query.join" | "query.left" | "query.semi" | "query.anti"
    )
}
