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
pub(in crate::hir_eval) mod demand;

/// A retained predicate has one remaining formal. Its existing arguments
/// were checked at their own applications and keep the same backing.
pub(in crate::hir_eval) fn checked_user_predicate(
    program: &crate::hir::HirProgram,
    callback: &crate::hir_eval::value::Fun,
    signature: &Type,
) -> bool {
    checked_user_callback(program, callback, signature, 1..=1)
}

fn checked_user_callback(
    program: &crate::hir::HirProgram,
    callback: &crate::hir_eval::value::Fun,
    signature: &Type,
    remaining_formals: std::ops::RangeInclusive<usize>,
) -> bool {
    use crate::hir::executable::{method_signature, signature_instance_in};
    use crate::hir_eval::value::Function;

    let Function::User { descriptor, .. } = &callback.code else {
        return false;
    };
    let full;
    let (bound, declared) = if let Some(prefix) = callback.bound.as_deref() {
        if prefix.types.is_empty()
            || prefix.types.len() != prefix.values.len()
            || prefix
                .types
                .iter()
                .any(|ty| ty.find_map(Type::variable_id).is_some())
        {
            return false;
        }
        full = method_signature(prefix.types.iter(), signature);
        (prefix.types.len(), &full)
    } else {
        (0, signature)
    };
    descriptor
        .formals
        .len()
        .checked_sub(bound)
        .is_some_and(|arity| remaining_formals.contains(&arity))
        && descriptor.shape_contract.is_none()
        && program
            .callable_descriptor(descriptor.body)
            .is_some_and(|checked| Rc::ptr_eq(&checked, descriptor))
        && signature_instance_in(Some(program), &descriptor.declared, declared)
        && callback
            .instance
            .as_ref()
            .is_none_or(|earlier| signature_instance_in(Some(program), earlier, signature))
}

/// Rebind an exact stamped filter prefix to the row supplied by its later
/// application. The original callback and its bound argument storage stay
/// shared. The materializer independently checks ownership of the callback.
pub(in crate::hir_eval) fn retained_filter_predicate(
    program: &crate::hir::HirProgram,
    function: &crate::hir_eval::value::Fun,
    signature: &Type,
) -> Option<Type> {
    use crate::hir::executable::{signature_instance_in, NativeCallableContract, NativePrefixSite};
    use crate::hir::{ExprKind, Target};
    use crate::hir_eval::value::{CallableOrigin, Function};

    let CallableOrigin::NativeTemplate(origin) = function.origin else {
        return None;
    };
    let Function::Core(CoreOp::QueryFilter, template, layout) = &function.code else {
        return None;
    };
    let source = program.arena.get(origin.0)?;
    if !matches!(
        source.kind,
        ExprKind::Reference(Target::Builtin(CoreOp::QueryFilter))
    ) || source.callee_type.is_some()
        || source.lift_mode.is_some()
        || source.ty != *template
        || source.table_schema != *layout
    {
        return None;
    }
    let bound = function.bound.as_deref()?;
    let ([V::Fun(callback)], [previous]) = (bound.values.as_slice(), bound.types.as_slice()) else {
        return None;
    };
    let earlier = function.instance.as_ref()?;
    let earlier_predicate = NativePrefixSite::query_filter_predicate(earlier)?;
    let predicate = NativePrefixSite::query_filter_predicate(signature)?;
    let Type::Fun(original_row, original_result) = previous else {
        return None;
    };
    if **original_result != Type::Prim(crate::types::Prim::B) {
        return None;
    }
    let original_query = Type::query(original_row.as_ref().clone());
    let original = Type::Fun(Box::new(original_query.clone()), Box::new(original_query));
    let full = |predicate: &Type, rest: &Type| {
        Type::Fun(Box::new(predicate.clone()), Box::new(rest.clone()))
    };
    let fits =
        |pattern: &Type, actual: &Type| signature_instance_in(Some(program), pattern, actual);
    if previous.find_map(Type::variable_id).is_none()
        || !fits(template, &full(previous, &original))
        || !fits(template, &full(&earlier_predicate, earlier))
        || !fits(previous, &earlier_predicate)
        || !fits(earlier, signature)
        || !fits(previous, &predicate)
        || !checked_user_predicate(program, callback, &predicate)
    {
        return None;
    }
    let instantiated = full(&predicate, signature);
    if !fits(template, &instantiated)
        || signature.find_map(Type::variable_id).is_none()
            && NativeCallableContract::admit_reference(
                Some(program),
                CoreOp::QueryFilter,
                &instantiated,
                program.instance_schema(&instantiated).as_deref(),
                false,
            ) != Some(NativeCallableContract::DeferredConstructor)
    {
        return None;
    }
    Some(predicate)
}

/// Bind an exact returned Sort key to the row supplied by a later application.
/// The retained callback and its argument storage remain shared until saturation.
pub(in crate::hir_eval) fn retained_sort_key(
    program: &crate::hir::HirProgram,
    function: &crate::hir_eval::value::Fun,
    signature: &Type,
) -> Option<Type> {
    use crate::hir::{
        executable::{
            equivalent_type, method_signature, signature_instance_in, NativeCallableContract,
        },
        ExprKind, Target,
    };
    use crate::hir_eval::value::{CallableOrigin, Function};

    let CallableOrigin::NativeTemplate(origin) = function.origin else {
        return None;
    };
    let Function::Core(CoreOp::QuerySort, template, schema) = &function.code else {
        return None;
    };
    let source = program.arena.get(origin.0)?;
    if !matches!(
        source.kind,
        ExprKind::Reference(Target::Builtin(CoreOp::QuerySort))
    ) || source.lift_mode.is_some()
        || source.callee_type.is_some()
        || source.ty != *template
        || source.table_schema != *schema
    {
        return None;
    }
    let bound = function.bound.as_deref()?;
    let (V::Fun(callback), Type::Fun(authored, key)) =
        (bound.values.first()?, bound.types.first()?)
    else {
        return None;
    };
    if callback.bound.is_some()
        || bound.types.len() != bound.values.len()
        || key.find_map(Type::variable_id).is_some()
    {
        return None;
    }
    let residual = match (&bound.values[..], &bound.types[..], signature) {
        ([_], [_], Type::Fun(direction, residual))
            if **direction == Type::Prim(crate::types::Prim::B) =>
        {
            residual.as_ref()
        }
        ([_, V::Bool(_)], [_, Type::Prim(crate::types::Prim::B)], _) => signature,
        _ => return None,
    };
    let Type::Fun(input, output) = residual else {
        return None;
    };
    let row = input.query_row()?;
    let fits =
        |pattern: &Type, actual: &Type| signature_instance_in(Some(program), pattern, actual);
    if !equivalent_type(row, output.query_row()?) || !fits(authored, row) || !fits(row, authored) {
        return None;
    }
    let key = Type::Fun(Box::new(row.clone()), key.clone());
    let whole = method_signature(std::iter::once(&key).chain(&bound.types[1..]), signature);
    let compatible_callback = match &callback.code {
        Function::User { .. } => checked_user_predicate(program, callback, &key),
        Function::Projection(..) => callback
            .instance
            .as_ref()
            .is_none_or(|earlier| fits(earlier, &key)),
        _ => false,
    };
    (compatible_callback
        && function
            .instance
            .as_ref()
            .is_some_and(|earlier| fits(earlier, signature))
        && fits(template, &whole)
        && NativeCallableContract::admit_reference(
            Some(program),
            CoreOp::QuerySort,
            &whole,
            None,
            true,
        ) == Some(NativeCallableContract::DeferredConstructor))
    .then_some(key)
}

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
    fn children(&self) -> [Option<&Child>; 2] {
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
    pub(in crate::hir_eval) fn row_type(&self) -> &Type {
        &self.row
    }

    pub(in crate::hir_eval) fn matches_row(&self, row: &Type) -> bool {
        crate::hir::executable::equivalent_type(&self.row, row)
    }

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

    pub(in crate::hir_eval) fn profile_result(
        &self,
        eval: &Eval<'_>,
        before: usize,
        table: V,
        span: Span,
    ) -> R<V> {
        let V::Table(rows) = &table else {
            return Err(invariant(span, "query profile materialized no table"));
        };
        let count = |count: usize| exact_i128(count as i128, Domain::Natural);
        Ok(V::named_record(SharedValues::from([
            (
                "plan".into(),
                V::String(
                    crate::hir_eval::value::Text::adopt(self.describe())
                        .map_err(|why| error(span, why))?,
                ),
            ),
            ("rows".into(), count(rows.len())),
            ("work".into(), count(before - eval.fuel.remaining())),
            ("table".into(), table),
        ])))
    }

    fn materialize(self: &Rc<Self>, eval: &mut Eval<'_>, span: Span) -> R<V> {
        let ticket = demand::Ticket::prepare(self, None).expect("unrestricted reference plan");
        let mut step = ticket.open(span)?.step(eval)?;
        loop {
            step = match step {
                demand::Step::Done(value) => return Ok(value),
                demand::Step::Call(call, pending) => {
                    let result = call.run_reference(eval)?;
                    pending.accept(eval, result)?
                }
                demand::Step::Rows(_) | demand::Step::Join(_) => {
                    return Err(invariant(
                        span,
                        "reference query cursor received VM row stage custody",
                    ))
                }
            };
        }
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
            Plan::Window(..) | Plan::Reshape(..) => unreachable!("whole table barrier demand"),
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
            input.profile_result(eval, before, table, span)
        }
        _ => Err(invariant(span, "invalid checked query operands")),
    }
}

#[cfg(test)]
mod tests;
