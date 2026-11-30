//! Relational builtin signatures and ordered column schema inference.
use super::super::{b, f, o, p, s, Engine, Env, R};
use crate::parser::Expr;
use crate::types::{Class, Prim, Row, Type};

impl Engine<'_> {
    pub(super) fn table_row(&mut self, t: &Type, op: &str) -> R<Type> {
        match self.resolve(t)? {
            Type::Table(row) => Ok(*row),
            v @ Type::Var(_) => {
                let row = self.cx.fresh();
                self.unify(&v, &Type::Table(b(row.clone())))?;
                Ok(row)
            }
            x => Err(self.err(format!("{op} expects a table, found {x}"))),
        }
    }

    pub(super) fn selectable_row(&self, t: &Type) -> R<()> {
        match self.resolve(t)? {
            Type::Tuple(_) => Ok(()),
            Type::Record(_) => Ok(()),
            ref ty if self.is_record_schema(ty) => Ok(()),
            x => Err(self.err(format!(
                "df.select callback must return a record or tuple row, found {x}"
            ))),
        }
    }

    pub(super) fn grouped_output(key: Type, summary: Type) -> Type {
        Type::Table(b(Type::Record(Row {
            fields: vec![("key".into(), key), ("summary".into(), summary)],
            tail: None,
        })))
    }
    fn join_output(&self, op: &str, left: Type, right: Type) -> Type {
        Type::Table(b(match op {
            "*=" | "df.cross" => Type::Tuple(vec![left, right]),
            "*?" | "df.asof" => Type::Tuple(vec![left, o(right)]),
            "df.right" => Type::Tuple(vec![o(left), right]),
            "df.full" => Type::Tuple(vec![o(left), o(right)]),
            _ => left,
        }))
    }

    pub(super) fn relational_call(
        &mut self,
        env: &Env,
        op: &str,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        let wanted = want.map(|t| self.resolve(t)).transpose()?;
        match op {
            "df.cross" => {
                let left = self.expr(env, &args[0], None, effect)?;
                let right = self.expr(env, &args[1], None, effect)?;
                if left == Type::Never || right == Type::Never {
                    return Ok(Type::Never);
                }
                self.relational_types(op, &[left, right], want)
            }
            "*=" | "*?" | "df.semi" | "df.anti" | "df.right" | "df.full" | "df.asof" => {
                let asof = op == "df.asof";
                let offset = if asof { 4 } else { 2 };
                let (mut left_want, mut right_want) = (None, None);
                if let Some(Type::Table(result)) = wanted {
                    match (op, *result) {
                        ("df.semi" | "df.anti", t) => left_want = Some(Type::Table(b(t))),
                        (op, Type::Tuple(mut fields)) if fields.len() == 2 => {
                            let right = fields.pop().unwrap();
                            let left = fields.pop().unwrap();
                            left_want = match (op, left) {
                                ("df.right" | "df.full", Type::Optional(t)) => Some(Type::Table(t)),
                                ("df.right" | "df.full", _) => None,
                                (_, t) => Some(Type::Table(b(t))),
                            };
                            right_want = match (op, right) {
                                ("*?" | "df.full" | "df.asof", Type::Optional(t)) => {
                                    Some(Type::Table(t))
                                }
                                ("*?" | "df.full" | "df.asof", _) => None,
                                (_, t) => Some(Type::Table(b(t))),
                            };
                        }
                        _ => {}
                    }
                }
                let left = self.expr(env, &args[offset], left_want.as_ref(), effect)?;
                let right = self.expr(env, &args[offset + 1], right_want.as_ref(), effect)?;
                let row_a = if left == Type::Never {
                    self.cx.fresh()
                } else {
                    self.table_row(&left, op)?
                };
                let row_b = if right == Type::Never {
                    self.cx.fresh()
                } else {
                    self.table_row(&right, op)?
                };
                // A common checked key is identity, not implicit real promotion.
                let key = self.cx.fresh();
                let l = self.expr(env, &args[0], Some(&f(row_a.clone(), key.clone())), effect)?;
                let r = self.expr(env, &args[1], Some(&f(row_b.clone(), key.clone())), effect)?;
                let mut bottom = [l, r, left, right].contains(&Type::Never);
                if asof {
                    let direction = self.expr(env, &args[2], Some(&p(Prim::Z)), effect)?;
                    let tolerance = self.expr(env, &args[3], Some(&o(key.clone())), effect)?;
                    bottom |= [direction, tolerance].contains(&Type::Never);
                    self.req(Class::Num, &key)?;
                    self.req(Class::Ord, &key)?;
                } else {
                    self.req(Class::Hash, &key)?;
                }
                Ok(if bottom {
                    Type::Never
                } else {
                    self.join_output(op, row_a, row_b)
                })
            }
            "df.select" | "df.dropna" => {
                let input = self.expr(
                    env,
                    &args[1],
                    if op == "df.dropna" { want } else { None },
                    effect,
                )?;
                let row = if input == Type::Never {
                    self.cx.fresh()
                } else {
                    self.table_row(&input, op)?
                };
                let mapped = if op == "df.select" {
                    match wanted {
                        Some(Type::Table(t)) => *t,
                        _ => self.cx.fresh(),
                    }
                } else {
                    o(self.cx.fresh())
                };
                let selector = self.expr(env, &args[0], Some(&f(row, mapped.clone())), effect)?;
                if selector == Type::Never || input == Type::Never {
                    return Ok(Type::Never);
                }
                if op == "df.select" {
                    self.selectable_row(&mapped)?;
                    Ok(Type::Table(b(mapped)))
                } else {
                    Ok(input)
                }
            }
            "df.union" | "df.distinct" => {
                let row = self.cx.fresh();
                let result = Type::Table(b(row.clone()));
                if let Some(w) = want {
                    self.unify(&result, w)?;
                }
                let mut bottom = false;
                for x in args {
                    bottom |= self.expr(env, x, Some(&result), effect)? == Type::Never;
                }
                self.req(Class::Eq, &row)?;
                Ok(if bottom { Type::Never } else { result })
            }
            "df.fill" | "df.present" => {
                let item = match wanted {
                    Some(Type::Seq(t)) => *t,
                    _ => self.cx.fresh(),
                };
                let input =
                    self.expr(env, args.last().unwrap(), Some(&s(o(item.clone()))), effect)?;
                let fill = if op == "df.fill" {
                    self.expr(env, &args[0], Some(&item), effect)?
                } else {
                    item.clone()
                };
                Ok(if input == Type::Never || fill == Type::Never {
                    Type::Never
                } else {
                    s(item)
                })
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn relational_types(
        &mut self,
        op: &str,
        xs: &[Type],
        want: Option<&Type>,
    ) -> R<Type> {
        match op {
            "df.cross" => {
                let left = self.table_row(&xs[0], op)?;
                let right = self.table_row(&xs[1], op)?;
                Ok(self.join_output(op, left, right))
            }
            "*=" | "*?" | "df.semi" | "df.anti" | "df.right" | "df.full" | "df.asof" => {
                let asof = op == "df.asof";
                let offset = if asof { 4 } else { 2 };
                let row_a = self.table_row(&xs[offset], op)?;
                let row_b = self.table_row(&xs[offset + 1], op)?;
                let key = self.cx.fresh();
                self.unify(&xs[0], &f(row_a.clone(), key.clone()))?;
                self.unify(&xs[1], &f(row_b.clone(), key.clone()))?;
                if asof {
                    self.unify(&xs[2], &p(Prim::Z))?;
                    self.unify(&xs[3], &o(key.clone()))?;
                    self.req(Class::Num, &key)?;
                    self.req(Class::Ord, &key)?;
                } else {
                    self.req(Class::Hash, &key)?;
                }
                Ok(self.join_output(op, row_a, row_b))
            }
            "df.select" | "df.dropna" => {
                let row = self.table_row(&xs[1], op)?;
                let mapped = if op == "df.select" {
                    match want.map(|w| self.resolve(w)).transpose()? {
                        Some(Type::Table(t)) => *t,
                        _ => self.cx.fresh(),
                    }
                } else {
                    o(self.cx.fresh())
                };
                self.unify(&xs[0], &f(row.clone(), mapped.clone()))?;
                if op == "df.select" {
                    self.selectable_row(&mapped)?;
                    Ok(Type::Table(b(mapped)))
                } else {
                    Ok(Type::Table(b(row)))
                }
            }
            "df.union" | "df.distinct" => {
                let row = self.table_row(&xs[0], op)?;
                let out = Type::Table(b(row.clone()));
                if op == "df.union" {
                    self.unify(&xs[1], &out)?;
                }
                self.req(Class::Eq, &row)?;
                Ok(out)
            }
            "df.fill" | "df.present" => {
                let item = self.cx.fresh();
                self.unify(xs.last().unwrap(), &s(o(item.clone())))?;
                if op == "df.fill" {
                    self.unify(&xs[0], &item)?;
                }
                Ok(s(item))
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn extend_columns(&mut self, mut out: Row, source: &Type) -> R<Type> {
        let columns = self.row(source)?;
        if columns.tail.is_some() {
            return Err(self.err("df.extend requires a closed record of new columns"));
        }
        if columns.fields.is_empty() {
            return Err(self.err("df.extend requires at least one new column"));
        }
        for (name, t) in columns.fields {
            if out.fields.iter().any(|(k, _)| k == &name) {
                return Err(self.err(format!("df.extend cannot replace existing column {name}")));
            }
            out.fields.push((name, self.seq_element(&t)?));
        }
        let ty = Type::Table(b(Type::Record(out)));
        self.cx.register(&ty).map_err(|msg| self.err(msg))?;
        Ok(ty)
    }

    pub(super) fn column_record(&mut self, source: &Type) -> R<Type> {
        let columns = self.row(source)?;
        if columns.tail.is_some() {
            return Err(self.err("#: column records must have a closed schema; use a sequence of rows for an open row"));
        }
        if columns.fields.is_empty() {
            return Err(self.err("#: requires at least one column"));
        }
        let fields = columns
            .fields
            .into_iter()
            .map(|(name, t)| Ok((name, self.seq_element(&t)?)))
            .collect::<R<_>>()?;
        Ok(Type::Record(Row { fields, tail: None }))
    }
}
