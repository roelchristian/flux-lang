//! Whole-table callbacks are barriers, not row expressions. Keep the checked
//! request and its single result consumer separate without another evaluator.
use super::{demand::VerifiedReshape, Child, Mapper, Plan, Query};
use crate::hir_eval::resources::SharedValues;
use crate::{
    hir::{executable::QueryTableClass, CallableDescriptor, ExprId, Span, TableSchema},
    hir_eval::{error, invariant, resources, value::Function, Eval, Table, R, V},
    types::Type,
};
use std::rc::Rc;

pub(in crate::hir_eval) struct Demand {
    owner: Child,
    pub(in crate::hir_eval) argument: V,
}

#[must_use = "the matching barrier result must be consumed or abandoned"]
pub(super) enum Returned {
    Reshape(Span),
    CheckedReshape(Child),
    VerifiedReshape {
        proof: VerifiedReshape,
        preserved: Option<Rc<Table>>,
    },
    Window {
        table: Rc<Table>,
        schema: Rc<TableSchema>,
        span: Span,
    },
}

const _: () = assert!(
    std::mem::size_of::<(VerifiedReshape, Option<Rc<Table>>)>()
        <= std::mem::size_of::<(Rc<Table>, Rc<TableSchema>, Span)>()
);

impl Demand {
    pub(super) fn prepare(
        owner: Child,
        input: V,
        eval: &mut Eval<'_>,
        checked: bool,
    ) -> R<(Self, Returned)> {
        let span = owner.span;
        if checked {
            let child = owner.kind.children()[0].expect("checked barrier input");
            if !matches!(&input, V::Table(table)
                if super::demand::checked_plan_schema(eval.p, &child.row, table.schema()))
            {
                return Err(invariant(
                    span,
                    "query barrier received a foreign input schema",
                ));
            }
        }
        eval.tick(span)?;
        let returned = match &owner.kind {
            Plan::Reshape(..) if checked => Returned::CheckedReshape(owner.clone()),
            Plan::Reshape(..) => Returned::Reshape(span),
            Plan::Window(..) => {
                let V::Table(table) = &input else {
                    return Err(invariant(span, "query window input is not a checked table"));
                };
                Returned::Window {
                    table: table.clone(),
                    schema: owner.schema.clone(),
                    span,
                }
            }
            _ => return Err(invariant(span, "invalid whole-table query barrier")),
        };
        Self::with_return(owner, input, returned)
    }

    pub(super) fn prepare_verified_reshape(
        proof: VerifiedReshape,
        input: V,
        eval: &mut Eval<'_>,
    ) -> R<(Self, Returned)> {
        let owner = proof.owner().clone();
        let span = owner.span;
        eval.tick(span)?;
        let Plan::Reshape(_, child) = &owner.kind else {
            return Err(invariant(span, "verified query reshape lost its barrier"));
        };
        let V::Table(table) = &input else {
            return Err(invariant(
                span,
                "verified query reshape lost its input table",
            ));
        };
        if !proof.accepts_input(eval, table, &child.row) {
            return Err(invariant(
                span,
                "verified query reshape received a foreign input schema or extent",
            ));
        }
        let preserved = proof.preserves_input().then(|| table.clone());
        Self::with_return(owner, input, Returned::VerifiedReshape { proof, preserved })
    }

    fn with_return(owner: Child, input: V, returned: Returned) -> R<(Self, Returned)> {
        let span = owner.span;
        let call = Self {
            owner,
            argument: input,
        };
        if !matches!(call.signature(), Type::Fun(..)) {
            return Err(invariant(span, "checked query callback witness missing"));
        }
        Ok((call, returned))
    }

    fn mapper(&self) -> &Mapper {
        match &self.owner.kind {
            Plan::Reshape(mapper, _) | Plan::Window(mapper, _) => mapper,
            _ => unreachable!("checked barrier request"),
        }
    }

    pub(in crate::hir_eval) fn signature(&self) -> &Type {
        &self.mapper().ty
    }

    pub(in crate::hir_eval) fn callback(&self) -> &V {
        &self.mapper().callback
    }

    pub(in crate::hir_eval) fn span(&self) -> Span {
        self.owner.span
    }

    pub(super) fn run_reference(self, eval: &mut Eval<'_>) -> R<V> {
        let Type::Fun(_, result) = self.signature() else {
            unreachable!("checked barrier callback witness")
        };
        let input = self.owner.kind.children()[0].expect("checked query barrier input");
        let input = Type::Table(Box::new(input.row.clone()));
        let result = result.as_ref().clone();
        let callback = self.callback().clone();
        let span = self.span();
        eval.apply_unary(callback, self.argument, input, result, span)
    }
}

fn reshape_descriptor(owner: &Query) -> Option<&CallableDescriptor> {
    let Plan::Reshape(mapper, _) = &owner.kind else {
        return None;
    };
    let V::Fun(callback) = &mapper.callback else {
        return None;
    };
    let Function::User { descriptor, .. } = &callback.code else {
        return None;
    };
    Some(descriptor.as_ref())
}

impl Returned {
    pub(super) fn symbolic_reshape_body(&self) -> Option<ExprId> {
        let Self::VerifiedReshape { proof, .. } = self else {
            return None;
        };
        match proof.output() {
            QueryTableClass::Empty | QueryTableClass::AbsentOptionals => {
                Some(reshape_descriptor(proof.owner())?.body)
            }
            QueryTableClass::Closed => None,
        }
    }

    pub(super) fn accept(self, eval: &mut Eval<'_>, output: V) -> R<V> {
        let (table, schema, span) = match self {
            Self::Reshape(span) => {
                if !matches!(output, V::Table(_)) {
                    return Err(invariant(span, "query reshape callback returned no table"));
                }
                return Ok(output);
            }
            Self::CheckedReshape(owner) => {
                if !matches!(&output, V::Table(table)
                    if super::demand::checked_plan_schema(eval.p, &owner.row, table.schema()))
                {
                    return Err(invariant(
                        owner.span,
                        "query reshape returned a foreign schema",
                    ));
                }
                // Preserve the callback's physical column order.
                return Ok(output);
            }
            Self::VerifiedReshape { proof, preserved } => {
                let owner = proof.owner();
                let span = owner.span;
                let V::Table(table) = &output else {
                    return Err(invariant(
                        span,
                        "verified query reshape callback returned no table",
                    ));
                };
                let matches = table.matches_schema_instance(eval.p, &owner.row)
                    && match preserved {
                        Some(input) => Rc::ptr_eq(&input, table),
                        None => match proof.output() {
                            QueryTableClass::Empty => table.len() == 0,
                            QueryTableClass::AbsentOptionals => reshape_descriptor(owner)
                                .is_some_and(|descriptor| {
                                    let Type::Fun(_, output) = &descriptor.declared else {
                                        return false;
                                    };
                                    matches!(output.as_ref(), Type::Table(row)
                                        if table.matches_absent_optionals(row))
                                }),
                            QueryTableClass::Closed => true,
                        },
                    };
                if !matches {
                    return Err(invariant(
                        span,
                        "verified query reshape returned a foreign schema or extent",
                    ));
                }
                return Ok(output);
            }
            Self::Window {
                table,
                schema,
                span,
            } => (table, schema, span),
        };
        let V::Sequence(values) = output else {
            return Err(invariant(
                span,
                "query window callback returned no sequence",
            ));
        };
        if values.len() != table.len() {
            return Err(error(
                span,
                "query window length differs from input row count",
            ));
        }
        if values.len() > resources::limits().max_elements {
            return Err(error(span, "query window result exceeds the row limit"));
        }
        eval.charge_work(values.len(), span)?;
        let rows = SharedValues::try_collect(
            values.len(),
            span,
            table
                .iter_tracked(span)
                .zip(values.iter())
                .map(|(row, value)| {
                    SharedValues::try_collect(2, span, [row, Ok(value.clone())]).map(V::Tuple)
                }),
        )?;
        Table::try_from_rows(rows, schema, span)
    }
}
