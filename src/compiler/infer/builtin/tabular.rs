//! Shared direct/reference signatures for analytics and typed reshaping.
use super::super::{b, f, o, p, s, Engine, Env, R};
use crate::hir::CoreOp;
use crate::parser::Expr;
use crate::types::{Class, Prim, Row, Type};

struct Contract {
    params: Vec<Type>,
    output: Output,
    ordered_optional: Option<Type>,
}

enum Output {
    Fixed(Type),
    Summary(Type, Type),
    Rolling(Type),
}

fn named(fields: [(&str, Type); 2]) -> Type {
    Type::Table(b(Type::Record(Row {
        fields: fields
            .into_iter()
            .map(|(name, ty)| (name.to_owned(), ty))
            .collect(),
        tail: None,
    })))
}

impl Engine<'_> {
    fn tabular_contract(&mut self, op: CoreOp, row: Type) -> R<Contract> {
        use CoreOp::*;
        use Prim::*;
        let key = self.cx.fresh();
        let value = self.cx.fresh();
        let mut params = Vec::new();
        let mut ordered_optional = None;
        let output = if op.grouped_summary() {
            if op == GroupQuantile {
                params.push(self.cx.fresh());
            }
            params.push(f(row.clone(), key.clone()));
            self.req(Class::Hash, &key)?;
            let payload = if matches!(op, GroupAll | GroupAny) {
                p(B)
            } else {
                value.clone()
            };
            if op != GroupCount {
                params.push(f(row.clone(), payload.clone()));
            }
            if matches!(op, GroupCov | GroupCor) {
                params.push(f(row.clone(), payload.clone()));
            }
            match op {
                GroupDistinctCount => self.req(Class::Hash, &payload)?,
                GroupMin | GroupMax => self.req(Class::Ord, &payload)?,
                GroupSum | GroupProduct | GroupMean | GroupMedian | GroupQuantile
                | GroupVariance | GroupSd | GroupCov | GroupCor => {
                    self.req(Class::Num, &payload)?;
                    self.req(Class::Ord, &payload)?;
                }
                _ => {}
            }
            match op {
                GroupMean | GroupMedian | GroupQuantile | GroupVariance | GroupCov => {
                    Output::Summary(key, payload)
                }
                _ => Output::Fixed(named([
                    ("key", key),
                    (
                        "value",
                        match op {
                            GroupCount | GroupDistinctCount => p(N),
                            GroupSd | GroupCor => o(p(R)),
                            _ => payload,
                        },
                    ),
                ])),
            }
        } else {
            match op {
                WindowRownum | WindowRank | WindowDenseRank | WindowLag | WindowLead
                | WindowCumsum | WindowRollMean => {
                    if matches!(op, WindowLag | WindowLead | WindowRollMean) {
                        params.push(p(N));
                    }
                    params.push(f(row.clone(), key.clone()));
                    self.req(Class::Hash, &key)?;
                    let order = self.cx.fresh();
                    params.push(f(row.clone(), order.clone()));
                    ordered_optional = Some(order);
                    if matches!(op, WindowLag | WindowLead | WindowCumsum | WindowRollMean) {
                        params.push(f(row.clone(), value.clone()));
                    }
                    if matches!(op, WindowCumsum | WindowRollMean) {
                        self.req(Class::Num, &value)?;
                        self.req(Class::Ord, &value)?;
                    }
                    match op {
                        WindowLag | WindowLead => Output::Fixed(s(o(value))),
                        WindowCumsum => Output::Fixed(s(value)),
                        WindowRollMean => Output::Rolling(value),
                        _ => Output::Fixed(s(p(N))),
                    }
                }
                TableExplode => {
                    params.push(f(row.clone(), s(value.clone())));
                    Output::Fixed(Type::Table(b(Type::Tuple(vec![row.clone(), value]))))
                }
                TableUnpivot => {
                    params.push(f(row.clone(), s(Type::Tuple(vec![p(S), value.clone()]))));
                    Output::Fixed(Type::Table(b(Type::Tuple(vec![row.clone(), p(S), value]))))
                }
                TablePivot => {
                    self.req(Class::Hash, &key)?;
                    params.extend([
                        f(row.clone(), key.clone()),
                        f(row.clone(), p(S)),
                        f(row.clone(), value.clone()),
                    ]);
                    Output::Fixed(named([
                        ("key", key),
                        ("cells", Type::Dict(b(p(S)), b(value))),
                    ]))
                }
                _ => unreachable!("checked analytical operation"),
            }
        };
        params.push(Type::Table(b(row)));
        Ok(Contract {
            params,
            output,
            ordered_optional,
        })
    }

    fn finish_tabular(&mut self, op: CoreOp, contract: Contract) -> R<Type> {
        if let Some(order) = contract.ordered_optional {
            let mut scalar = self.cx.resolve(&order);
            while let Type::Optional(item) = scalar {
                scalar = *item;
            }
            self.req(Class::Ord, &scalar)?;
        }
        let (key, value) = match contract.output {
            Output::Fixed(ty) => return Ok(ty),
            Output::Summary(key, value) => (Some(key), value),
            Output::Rolling(value) => (None, value),
        };
        let mut domain = self.cx.resolve(&value);
        if matches!(domain, Type::Var(_)) {
            let label =
                crate::builtins::for_operation(op).map_or("statistics", |entry| entry.canonical);
            self.require_exact_numeric(&value, label)?;
            domain = self.cx.resolve(&value);
        }
        let quotient = p(if domain == p(Prim::R) {
            Prim::R
        } else {
            Prim::Q
        });
        if op == CoreOp::GroupQuantile {
            self.unify(&contract.params[0], &quotient)?;
        }
        let value = o(quotient);
        Ok(key.map_or_else(
            || s(value.clone()),
            |key| named([("key", key), ("value", value.clone())]),
        ))
    }

    pub(super) fn tabular_call(
        &mut self,
        env: &Env,
        op: CoreOp,
        args: &[Expr],
        effect: bool,
    ) -> R<Type> {
        let table = self.expr(
            env,
            args.last().expect("checked analytical arity"),
            None,
            effect,
        )?;
        if table == Type::Never {
            return Ok(Type::Never);
        }
        let row = self.table_row(&table, "tabular operation")?;
        let plan = self.tabular_contract(op, row)?;
        let mut bottom = false;
        for (node, wanted) in args[..args.len() - 1].iter().zip(&plan.params) {
            bottom |= self.expr(env, node, Some(wanted), effect)? == Type::Never;
        }
        if bottom {
            Ok(Type::Never)
        } else {
            self.finish_tabular(op, plan)
        }
    }

    pub(super) fn tabular_types(&mut self, op: CoreOp, inputs: &[Type]) -> R<Type> {
        let row = self.table_row(
            inputs.last().expect("checked analytical arity"),
            "tabular operation",
        )?;
        let plan = self.tabular_contract(op, row)?;
        for (actual, expected) in inputs.iter().zip(&plan.params) {
            self.unify(actual, expected)?;
        }
        self.finish_tabular(op, plan)
    }
}

impl Engine<'_> {
    pub(super) fn tabular_inspection(&mut self, op: &str, input: &Type) -> R<Type> {
        self.table_row(input, op)?;
        let string = p(Prim::S);
        if op == "df.schema" {
            return Ok(s(Type::Tuple(vec![string.clone(), string])));
        }
        Ok(Type::Table(b(Type::Record(Row {
            fields: [
                ("column", string.clone()),
                ("type", string.clone()),
                ("rows", p(Prim::N)),
                ("missing", p(Prim::N)),
                ("mean", o(string)),
            ]
            .into_iter()
            .map(|(name, ty)| (name.into(), ty))
            .collect(),
            tail: None,
        }))))
    }
}
