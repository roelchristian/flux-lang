//! Explicit, immutable checked table plans. Construction captures values;
//! only materialization walks the inputs and invokes row callbacks.
use crate::hir_eval::resources::SharedValues;
use crate::{
    hir::{CoreOp, Span, TableSchema},
    hir_eval::{
        error, exact_i128, invariant, joins, relations, resources, Domain, Eval, Table, R, V,
    },
    types::Type,
};
use std::{mem::size_of, rc::Rc};

mod barriers;
mod column;

pub(in crate::hir_eval) struct Query {
    row: Type,
    schema: Rc<TableSchema>,
    span: Span,
    depth: u16,
    kind: Plan,
    _memory: resources::MemoryReservation,
}

type Child = Rc<Query>;

struct Mapper {
    callback: V,
    ty: Type,
}

enum Plan {
    Source(Rc<Table>),
    Project(Mapper, Child),
    Filter(Mapper, Child),
    Sort(Mapper, bool, Child),
    Limit(V, Child),
    Distinct(Child),
    Join {
        op: CoreOp,
        left_key: Mapper,
        right_key: Mapper,
        left: Child,
        right: Child,
    },
    Aggregate(Mapper, Mapper, Child),
    Window(Mapper, Child),
    Reshape(Mapper, Child),
}

impl Plan {
    fn children(&self) -> [Option<&Query>; 2] {
        let input = match self {
            Self::Source(_) => return [None, None],
            Self::Join { left, right, .. } => return [Some(left), Some(right)],
            Self::Project(_, input)
            | Self::Filter(_, input)
            | Self::Sort(_, _, input)
            | Self::Limit(_, input)
            | Self::Distinct(input)
            | Self::Window(_, input)
            | Self::Reshape(_, input)
            | Self::Aggregate(_, _, input) => input,
        };
        [Some(input), None]
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Source(_) => "Source",
            Self::Project(..) => "Project",
            Self::Filter(..) => "Filter",
            Self::Sort(_, false, _) => "Sort asc",
            Self::Sort(_, true, _) => "Sort desc",
            Self::Limit(..) => "Limit",
            Self::Distinct(_) => "Distinct",
            Self::Join {
                op: CoreOp::InnerJoin,
                ..
            } => "Inner join",
            Self::Join {
                op: CoreOp::LeftJoin,
                ..
            } => "Left join",
            Self::Join {
                op: CoreOp::SemiJoin,
                ..
            } => "Semi join",
            Self::Join {
                op: CoreOp::AntiJoin,
                ..
            } => "Anti join",
            Self::Join { .. } => "Join",
            Self::Aggregate(..) => "Group aggregate",
            Self::Window(..) => "Window",
            Self::Reshape(..) => "Reshape",
        }
    }

    fn witnesses(&self) -> [Option<&Type>; 2] {
        match self {
            Self::Project(mapper, _)
            | Self::Filter(mapper, _)
            | Self::Sort(mapper, _, _)
            | Self::Window(mapper, _)
            | Self::Reshape(mapper, _) => [Some(&mapper.ty), None],
            Self::Join {
                left_key,
                right_key,
                ..
            }
            | Self::Aggregate(left_key, right_key, _) => [Some(&left_key.ty), Some(&right_key.ty)],
            _ => [None, None],
        }
    }
}

impl Query {
    pub(in crate::hir_eval) fn schema(&self) -> &Rc<TableSchema> {
        &self.schema
    }

    /// Deterministic, bounded plan text. Never forces a query or inspects rows.
    pub(in crate::hir_eval) fn describe(&self) -> String {
        const NODES: usize = 24;
        let mut text = String::new();
        // Indent and close binary branches so two differently shaped DAGs
        // don't render as the same linear string. Fixed visit cap even on
        // deeply shared plans.
        enum Part<'a> {
            Node(&'a Query),
            Close,
            Separator,
        }
        let mut stack = vec![Part::Node(self)];
        let mut seen = 0;
        while let Some(part) = stack.pop() {
            match part {
                Part::Node(node) if seen < NODES => {
                    seen += 1;
                    text.push_str(node.kind.label());
                    match node.kind.children() {
                        [Some(left), Some(right)] => {
                            text.push('(');
                            stack.extend([
                                Part::Close,
                                Part::Node(right),
                                Part::Separator,
                                Part::Node(left),
                            ]);
                        }
                        [Some(input), None] => {
                            text.push_str(" <- ");
                            stack.push(Part::Node(input));
                        }
                        _ => {}
                    }
                }
                Part::Node(_) => {
                    text.push_str("...");
                    break;
                }
                Part::Close => text.push(')'),
                Part::Separator => text.push_str(", "),
            }
        }
        text
    }

    fn make(row: &Type, schema: Rc<TableSchema>, kind: Plan, span: Span) -> R<V> {
        let depth = 1 + kind
            .children()
            .into_iter()
            .flatten()
            .map(|c| c.depth)
            .max()
            .unwrap_or(0);
        if depth > resources::limits().max_depth {
            return Err(error(span, "query plan nesting limit exceeded"));
        }
        // Keep plan metadata independent from table size, accounting for
        // retained owned type witnesses as well as the plan node itself.
        let mut bytes = size_of::<Self>();
        for ty in std::iter::once(row).chain(kind.witnesses().into_iter().flatten()) {
            ty.find_map(|part| {
                let extra = match part {
                    Type::Record(record) => {
                        record.fields.iter().try_fold(0usize, |bytes, (label, _)| {
                            bytes
                                .checked_add(size_of::<String>())?
                                .checked_add(label.len())
                        })
                    }
                    Type::Nominal(id) | Type::Applied(id, _) => Some(id.name.len()),
                    _ => Some(0),
                };
                match extra
                    .and_then(|extra| bytes.checked_add(size_of::<Type>())?.checked_add(extra))
                {
                    Some(next) => {
                        bytes = next;
                        None
                    }
                    None => Some(()),
                }
            })
            .map_or(Ok(()), |()| {
                Err(error(span, "query metadata exceeds addressable size"))
            })?;
        }
        let memory = resources::reserve(bytes).map_err(|why| error(span, why))?;
        Ok(V::Query(Rc::new(Self {
            row: row.clone(),
            schema,
            span,
            depth,
            kind,
            _memory: memory,
        })))
    }

    fn materialize(&self, eval: &mut Eval<'_>, span: Span) -> R<V> {
        // Stable postorder evaluation, independently of DAG sharing. The
        // depth bound also limits the native Rc destructor chain.
        enum Visit<'a> {
            Enter(&'a Query),
            Execute(&'a Query),
            FilterProject {
                filter: &'a Query,
                project: &'a Query,
            },
        }
        let bound = usize::from(self.depth);
        let _stack =
            resources::reserve_for::<Visit<'_>>(2 * bound).map_err(|why| error(span, why))?;
        let _values = resources::reserve_for::<V>(bound).map_err(|why| error(span, why))?;
        let mut tasks = Vec::new();
        let mut values = Vec::new();
        let allocation = |_| error(span, "cannot allocate query execution stack");
        tasks.try_reserve_exact(2 * bound).map_err(allocation)?;
        values.try_reserve_exact(bound).map_err(allocation)?;
        tasks.push(Visit::Enter(self));
        while let Some(visit) = tasks.pop() {
            match visit {
                Visit::Enter(node) => {
                    if resources::optimized() {
                        if let Plan::Filter(_, project) = &node.kind {
                            if let Plan::Project(_, source) = &project.kind {
                                tasks.push(Visit::FilterProject {
                                    filter: node,
                                    project,
                                });
                                tasks.push(Visit::Enter(source));
                                continue;
                            }
                        }
                    }
                    match node.kind.children() {
                        [Some(left), right] => {
                            tasks.push(Visit::Execute(node));
                            if let Some(right) = right {
                                tasks.push(Visit::Enter(right));
                            }
                            tasks.push(Visit::Enter(left));
                        }
                        _ => {
                            let Plan::Source(table) = &node.kind else {
                                unreachable!("query leaf")
                            };
                            eval.tick(node.span)?;
                            values.push(V::Table(table.clone()));
                        }
                    }
                }
                Visit::FilterProject { filter, project } => {
                    let value = values.pop().expect("checked query projection input");
                    let (Plan::Project(mapper, _), Plan::Filter(predicate, _)) =
                        (&project.kind, &filter.kind)
                    else {
                        unreachable!("checked query pushdown")
                    };
                    if let V::Table(table) = &value {
                        if let Some(fast) = column::push_filter(
                            eval,
                            table,
                            &mapper.callback,
                            project.schema(),
                            &predicate.callback,
                            filter.span,
                        ) {
                            values.push(fast?);
                            continue;
                        }
                    }
                    // Leaf already evaluated, no rollback/re-evaluation.
                    let projected = project.evaluate_stage(eval, value, None)?;
                    values.push(filter.evaluate_stage(eval, projected, None)?);
                }
                Visit::Execute(node) => {
                    let pop =
                        |values: &mut Vec<V>| values.pop().expect("checked query stack balance");
                    let right = node.kind.children()[1].map(|_| pop(&mut values));
                    let left = pop(&mut values);
                    values.push(node.evaluate_stage(eval, left, right)?);
                }
            }
        }
        Ok(values.pop().expect("checked query root"))
    }

    fn evaluate_stage(&self, eval: &mut Eval<'_>, value: V, right: Option<V>) -> R<V> {
        let span = self.span;
        let input = self.kind.children()[0].expect("non-source stage");
        let input_type = Type::Table(Box::new(input.row.clone()));
        let out = Type::Table(Box::new(self.row.clone()));
        let schema = Some(self.schema());
        match &self.kind {
            Plan::Source(_) => unreachable!("source handled by query walk"),
            Plan::Project(mapper, _) => {
                eval.tick(span)?;
                relations::apply(
                    CoreOp::TableSelect,
                    &[mapper.callback.clone(), value],
                    &[mapper.ty.clone(), input_type],
                    schema,
                    eval,
                    span,
                )
            }
            Plan::Filter(mapper, _) => {
                if let V::Table(table) = &value {
                    if let Some(fast) = column::filter(eval, &mapper.callback, table, span) {
                        return fast;
                    }
                }
                eval.core(
                    CoreOp::Filter,
                    vec![mapper.callback.clone(), value],
                    &out,
                    schema,
                    None,
                    span,
                )
            }
            Plan::Sort(mapper, descending, _) => eval.core(
                if *descending {
                    CoreOp::SortDesc
                } else {
                    CoreOp::SortAsc
                },
                vec![mapper.callback.clone(), value],
                &out,
                schema,
                None,
                span,
            ),
            Plan::Limit(count, _) => eval.core(
                CoreOp::Take,
                vec![count.clone(), value],
                &out,
                schema,
                None,
                span,
            ),
            Plan::Join {
                op,
                left_key,
                right_key,
                right: child,
                ..
            } => joins::apply(
                *op,
                vec![
                    left_key.callback.clone(),
                    right_key.callback.clone(),
                    value,
                    right
                        .ok_or_else(|| invariant(span, "checked query join right input missing"))?,
                ],
                &[
                    left_key.ty.clone(),
                    right_key.ty.clone(),
                    input_type,
                    Type::Table(Box::new(child.row.clone())),
                ],
                &out,
                schema,
                eval,
                span,
            ),
            Plan::Aggregate(key, summarize, _) => eval.core(
                CoreOp::Aggregate,
                vec![key.callback.clone(), summarize.callback.clone(), value],
                &out,
                schema,
                None,
                span,
            ),
            Plan::Window(mapper, _) => {
                barriers::window(mapper, value, input_type, self.schema(), eval, span)
            }
            Plan::Reshape(mapper, _) => barriers::reshape(mapper, value, input_type, eval, span),
            Plan::Distinct(_) => {
                eval.tick(span)?;
                relations::apply(
                    CoreOp::TableDistinct,
                    &[value],
                    &[input_type],
                    schema,
                    eval,
                    span,
                )
            }
        }
    }
}

pub(in crate::hir_eval) fn apply(
    op: CoreOp,
    args: Vec<V>,
    types: &[Type],
    output: &Type,
    schema: Option<&Rc<TableSchema>>,
    eval: &mut Eval<'_>,
    span: Span,
) -> R<V> {
    use CoreOp::*;
    eval.tick(span)?;
    let checked_row = || {
        output
            .query_row()
            .ok_or_else(|| invariant(span, "checked query row witness missing"))
    };
    let mapper = |callback: &V, index: usize| -> R<Mapper> {
        let Some(ty @ Type::Fun(..)) = types.get(index) else {
            return Err(invariant(span, "checked query callback witness missing"));
        };
        Ok(Mapper {
            callback: callback.clone(),
            ty: ty.clone(),
        })
    };
    match (op, args.as_slice()) {
        (QueryFrom, [V::Table(source)]) => Query::make(
            checked_row()?,
            source.schema().clone(),
            Plan::Source(source.clone()),
            span,
        ),
        (QuerySelect, [callback, V::Query(input)]) => {
            let row = checked_row()?;
            let table = Type::Table(Box::new(row.clone()));
            let schema = eval
                .p
                .instance_schema(&table)
                .or_else(|| schema.cloned())
                .ok_or_else(|| invariant(span, "query projection needs a closed checked row"))?;
            Query::make(
                row,
                schema,
                Plan::Project(mapper(callback, 0)?, input.clone()),
                span,
            )
        }
        (QueryFilter, [callback, V::Query(input)]) => Query::make(
            checked_row()?,
            input.schema().clone(),
            Plan::Filter(mapper(callback, 0)?, input.clone()),
            span,
        ),
        (QuerySort, [callback, V::Bool(descending), V::Query(input)]) => Query::make(
            checked_row()?,
            input.schema().clone(),
            Plan::Sort(mapper(callback, 0)?, *descending, input.clone()),
            span,
        ),
        (QuerySortAsc | QuerySortDesc, [callback, V::Query(input)]) => Query::make(
            checked_row()?,
            input.schema().clone(),
            Plan::Sort(mapper(callback, 0)?, op == QuerySortDesc, input.clone()),
            span,
        ),
        (QueryLimit, [count, V::Query(input)]) => Query::make(
            checked_row()?,
            input.schema().clone(),
            Plan::Limit(count.clone(), input.clone()),
            span,
        ),
        (QueryDistinct, [V::Query(input)]) => Query::make(
            checked_row()?,
            input.schema().clone(),
            Plan::Distinct(input.clone()),
            span,
        ),
        (
            QueryJoin | QueryLeft | QuerySemi | QueryAnti,
            [left_key, right_key, V::Query(left), V::Query(right)],
        ) => {
            let row = checked_row()?;
            let (eager, schema) = match op {
                QueryJoin | QueryLeft => {
                    let table = Type::Table(Box::new(row.clone()));
                    let schema = eval
                        .p
                        .instance_schema(&table)
                        .or_else(|| schema.cloned())
                        .ok_or_else(|| invariant(span, "query join needs a closed checked row"))?;
                    (if op == QueryJoin { InnerJoin } else { LeftJoin }, schema)
                }
                QuerySemi | QueryAnti => (
                    if op == QuerySemi { SemiJoin } else { AntiJoin },
                    left.schema().clone(),
                ),
                _ => unreachable!("query join"),
            };
            Query::make(
                row,
                schema,
                Plan::Join {
                    op: eager,
                    left_key: mapper(left_key, 0)?,
                    right_key: mapper(right_key, 1)?,
                    left: left.clone(),
                    right: right.clone(),
                },
                span,
            )
        }
        (QueryAggregate, [key, summarize, V::Query(input)]) => {
            let row = checked_row()?;
            let table = Type::Table(Box::new(row.clone()));
            let schema = eval
                .p
                .instance_schema(&table)
                .or_else(|| schema.cloned())
                .ok_or_else(|| invariant(span, "query aggregate needs a closed checked row"))?;
            Query::make(
                row,
                schema,
                Plan::Aggregate(mapper(key, 0)?, mapper(summarize, 1)?, input.clone()),
                span,
            )
        }
        (QueryWindow | QueryReshape, [callback, V::Query(input)]) => {
            let row = checked_row()?;
            let table = Type::Table(Box::new(row.clone()));
            let schema = eval
                .p
                .instance_schema(&table)
                .or_else(|| schema.cloned())
                .ok_or_else(|| invariant(span, "query barrier needs a closed checked row"))?;
            let mapper = mapper(callback, 0)?;
            let plan = if op == QueryWindow {
                Plan::Window(mapper, input.clone())
            } else {
                Plan::Reshape(mapper, input.clone())
            };
            Query::make(row, schema, plan, span)
        }
        (QueryMaterialize, [V::Query(input)]) => input.materialize(eval, span),
        (QueryExplain, [V::Query(input)]) => crate::hir_eval::value::Text::adopt(input.describe())
            .map(V::String)
            .map_err(|why| error(span, why)),
        (QueryProfile, [V::Query(input)]) => {
            let before = eval.fuel.remaining();
            let table = input.materialize(eval, span)?;
            let V::Table(rows) = &table else {
                return Err(invariant(span, "query profile materialized no table"));
            };
            let count = |count: usize| exact_i128(count as i128, Domain::Natural);
            Ok(V::named_record(SharedValues::from([
                (
                    "plan".into(),
                    V::String(
                        crate::hir_eval::value::Text::adopt(input.describe())
                            .map_err(|why| error(span, why))?,
                    ),
                ),
                ("rows".into(), count(rows.len())),
                ("work".into(), count(before - eval.fuel.remaining())),
                ("table".into(), table),
            ])))
        }
        _ => Err(invariant(span, "invalid checked query operands")),
    }
}

#[cfg(test)]
mod tests;
