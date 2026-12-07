//! Exact ordinary construction edges used by a mixed query join. Ordinary
//! plans elsewhere still use their existing admission.
use super::*;
use crate::hir::{NativeKernelSite, TableSchema};

fn concrete_type(ty: &Type) -> bool {
    ty.find_map(Type::variable_id).is_none()
        && ty.find_map(Type::constructor_variable_id).is_none()
        && !has_residual_row(ty)
}

/// Admit a concrete row without replacing a nominal type by its fields.
/// The declaration supplies layout evidence for the same nominal instance.
pub(crate) fn closed_query_row<'a>(source: &HirProgram, query: &'a Type) -> Option<&'a Type> {
    let row = query.query_row()?;
    if !concrete_type(row) || !value_transport_type(row) {
        return None;
    }
    let layout = source.instance_schema(query)?;
    let concrete_layout = match layout.as_ref() {
        TableSchema::Named(fields) => {
            let mut labels = HashSet::new();
            fields.iter().all(|(label, ty)| {
                labels.insert(label) && concrete_type(ty) && value_transport_type(ty)
            })
        }
        TableSchema::Positional(_) => true,
    };
    concrete_layout.then_some(row)
}

pub(crate) fn admit_closed_query_construction(
    ir: ExecutionIr<'_>,
    origin: ExprId,
) -> Option<NativeKernelSite> {
    let call = ir.kernel_call(origin)?;
    let source = ir.program();
    closed_query_row(source, call.result())?;
    if !call.operation().deferred_query()
        || call.schema() != Some(&source.instance_schema(call.result())?)
        || !call
            .operands()
            .iter()
            .all(|id| concrete_type(&source.node(*id).ty))
    {
        return None;
    }
    NativeKernelSite::admit_deferred_constructor(ir, origin)
        .or_else(|| NativeKernelSite::admit_typed_deferred(ir, origin, Default::default()))
}

fn closed_query_source(ir: ExecutionIr<'_>, origin: ExprId) -> bool {
    let Some(call) = ir.kernel_call(origin) else {
        return false;
    };
    let [operand] = call.operands() else {
        return false;
    };
    let source = ir.program();
    let Type::Table(row) = &source.node(*operand).ty else {
        return false;
    };
    call.operation() == CoreOp::QueryFrom
        && call
            .result()
            .query_row()
            .is_some_and(|actual| equivalent_type(row, actual))
        && admit_closed_query_construction(ir, origin).is_some()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OrdinaryQueryPlan {
    pub(crate) origin: ExprId,
    pub(crate) depth: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OrdinaryQueryLink {
    pub(crate) plan: OrdinaryQueryPlan,
    pub(crate) inputs: [Option<OrdinaryQueryPlan>; 2],
    pub(crate) mappers: [Option<EmptyQueryMapper>; 2],
}

pub(crate) struct OrdinaryQueryCall {
    pub(crate) operation: CoreOp,
    pub(crate) inputs: [Option<ExprId>; 2],
    pub(crate) callbacks: [Option<ExprId>; 2],
}

impl OrdinaryQueryCall {
    pub(crate) fn check(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        use CoreOp::*;

        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        if operation == QueryFrom && closed_query_source(ir, origin) {
            return Some(Self {
                operation,
                inputs: [None, None],
                callbacks: [None, None],
            });
        }
        if matches!(operation, QueryJoin | QueryLeft | QuerySemi | QueryAnti) {
            let join = QueryJoinSite::check(ir, origin)?;
            return Some(Self {
                operation,
                inputs: join.inputs.map(Some),
                callbacks: join.callbacks.map(Some),
            });
        }
        let (input, callbacks) = match (operation, call.operands()) {
            (QueryLimit, [_, input]) | (QueryDistinct, [input]) => (*input, [None, None]),
            (QuerySort, [mapper, _, input])
            | (
                QuerySelect | QueryFilter | QuerySortAsc | QuerySortDesc | QueryWindow
                | QueryReshape,
                [mapper, input],
            ) => (*input, [Some(*mapper), None]),
            (QueryAggregate, [key, summary, input]) => (*input, [Some(*key), Some(*summary)]),
            _ => return None,
        };
        let source = ir.program();
        let input_ty = &source.node(input).ty;
        let input_row = closed_query_row(source, input_ty)?;
        admit_closed_query_construction(ir, origin)?;
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &source.node(*id).ty)
            .collect();
        if !validate::deferred_signature(Some(source), operation, &inputs, call.result()) {
            return None;
        }
        let key_class = match operation {
            QuerySort | QuerySortAsc | QuerySortDesc => Some(Class::Ord),
            QueryAggregate => Some(Class::Hash),
            _ => None,
        };
        if let Some(class) = key_class {
            let Type::Fun(_, key) = &source.node(callbacks[0]?).ty else {
                return None;
            };
            if !validate::closed_capability(source, class, key) {
                return None;
            }
        }
        if operation == QueryDistinct && !validate::closed_capability(source, Class::Eq, input_row)
        {
            return None;
        }
        Some(Self {
            operation,
            inputs: [Some(input), None],
            callbacks,
        })
    }
}

#[derive(Default)]
pub(in crate::compiler::hir::executable::empty_query) struct OrdinaryQueries {
    values: HashMap<ExprId, Option<OrdinaryQueryPlan>>,
    links: HashMap<ExprId, OrdinaryQueryLink>,
}

impl OrdinaryQueries {
    pub(super) fn prove(
        &mut self,
        ir: ExecutionIr<'_>,
        bindings: &captura::CapturaBindings,
        origin: ExprId,
    ) -> Option<OrdinaryQueryPlan> {
        enum Visit {
            Inspect(ExprId),
            Alias(ExprId, ExprId),
            Link(ExprId, OrdinaryQueryCall),
        }

        let source = ir.program();
        let mut work = vec![Visit::Inspect(origin)];
        while let Some(task) = work.pop() {
            match task {
                Visit::Inspect(value) => {
                    if self.values.contains_key(&value) {
                        continue;
                    }
                    self.values.insert(value, None);
                    if let Some(alias) = alias_input(source, bindings, value) {
                        work.push(Visit::Alias(value, alias));
                        work.push(Visit::Inspect(alias));
                    } else if let Some(call) = OrdinaryQueryCall::check(ir, value) {
                        let inputs = call.inputs;
                        work.push(Visit::Link(value, call));
                        work.extend(inputs.into_iter().rev().flatten().map(Visit::Inspect));
                    }
                }
                Visit::Alias(value, alias) => {
                    self.values.insert(value, self.values[&alias]);
                }
                Visit::Link(value, call) => {
                    if let Some(link) = self.link(source, bindings, value, &call) {
                        self.values.insert(value, Some(link.plan));
                        self.links.insert(value, link);
                    }
                }
            }
        }
        self.values.get(&origin).copied().flatten()
    }

    fn link(
        &self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        origin: ExprId,
        call: &OrdinaryQueryCall,
    ) -> Option<OrdinaryQueryLink> {
        let mut inputs = [None; 2];
        let mut mappers = [None; 2];
        let mut depth = 0;
        for (index, input) in call.inputs.iter().copied().enumerate() {
            if let Some(input) = input {
                let plan = self.values[&input]?;
                inputs[index] = Some(plan);
                depth = depth.max(plan.depth);
            }
        }
        for (index, callback) in call.callbacks.iter().copied().enumerate() {
            if let Some(callback) = callback {
                let maximum_arity = if call.operation == CoreOp::QueryAggregate && index == 1 {
                    2
                } else {
                    1
                };
                mappers[index] =
                    Some(checked_mapper_arity(source, bindings, callback, maximum_arity)?.1);
            }
        }
        Some(OrdinaryQueryLink {
            plan: OrdinaryQueryPlan {
                origin,
                depth: depth.checked_add(1)?,
            },
            inputs,
            mappers,
        })
    }

    pub(in crate::compiler::hir::executable::empty_query) fn used_links(
        &self,
        joins: &[EmptyQueryJoin],
    ) -> Vec<OrdinaryQueryLink> {
        let mut reached = HashSet::new();
        let mut links = Vec::new();
        let mut path: Vec<_> = joins
            .iter()
            .flat_map(|join| join.inputs)
            .filter_map(|input| match input {
                QueryJoinInput::Ordinary(plan) => Some(plan),
                QueryJoinInput::Signed(_) => None,
            })
            .collect();
        while let Some(plan) = path.pop() {
            if reached.insert(plan.origin) {
                let link = self.links[&plan.origin];
                links.push(link);
                path.extend(link.inputs.into_iter().flatten());
            }
        }
        links.sort_unstable_by_key(|link| link.plan.origin.0);
        links
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nominal_query_sources_keep_the_declared_instance_across_identical_layouts() {
        for (declarations, entries, sites) in [
            (
                "reading ::\n    key : z\n    note : s\nstation ::\n    key : z\n    note : s",
                "reading",
                "station",
            ),
            (
                "tagged[~a] ::\n    key : z\n    note : s",
                "tagged[s]",
                "tagged[z]",
            ),
        ] {
            let syntax = crate::parser::parse(&format!(
                r#"<< query
{declarations}
entries:#{entries} := #[]
sites:#{sites} := #[]
left := query.from entries
right := query.from sites
!^ =>
    ! print (query.run left, query.run right)
"#
            ))
            .unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let ir = prepared.execution_ir();
            let source = ir.program();
            let calls: Vec<_> = (0..source.arena.len())
                .map(ExprId)
                .filter(|id| {
                    ir.kernel_call(*id)
                        .is_some_and(|call| call.operation() == CoreOp::QueryFrom)
                })
                .collect();
            let &[left, right] = calls.as_slice() else {
                panic!("two nominal Source calls");
            };
            for id in [left, right] {
                assert!(OrdinaryQueryCall::check(ir, id).is_some());
            }
            let left_node = source.node(left);
            let right_node = source.node(right);
            assert_ne!(left_node.ty, right_node.ty);
            assert_eq!(left_node.table_schema, right_node.table_schema);
            let mut forged = source.clone();
            forged.arena[left.0].ty = right_node.ty.clone();
            assert!(OrdinaryQueryCall::check(ExecutionIr::from_prepared(&forged), left).is_none());
        }
    }

    #[test]
    fn ordinary_composed_peers_authenticate_each_stage_and_mapper() {
        let syntax = crate::parser::parse(
            r#"<< query
vacant(unit:()):#.{id:z,hole:?~a} := #[.{id := 3z, hole := ?0}]
pick(row:.{id:z,hole:?~a}):.{key:z} := .{key := .id row}
convert(row:.{position:z}):.{key:z} := .{key := .position row}
!^ =>
    left := query.select &pick (query.from (vacant ()))
    mapped := query.select &convert (query.from #[.{position := 3z}])
    peer := query.sort &.key 0b mapped
    ! print (query.run (query.join &.key &.key left peer))
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified ordinary peer");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let [source, project, sort] = image.ordinary_query_links.as_slice() else {
            panic!("expected the three exact ordinary links");
        };
        let (source, project, sort) = (*source, *project, *sort);
        assert_eq!(source.plan.depth, 1);
        assert_eq!(sort.plan.depth, 3);
        assert_eq!(sort.inputs, [Some(project.plan), None]);
        for invalid in [
            OrdinaryQueryLink {
                inputs: [Some(source.plan), None],
                ..sort
            },
            OrdinaryQueryLink {
                mappers: project.mappers,
                ..sort
            },
            OrdinaryQueryLink {
                mappers: [None, None],
                ..sort
            },
            OrdinaryQueryLink {
                plan: OrdinaryQueryPlan {
                    depth: sort.plan.depth + 1,
                    ..sort.plan
                },
                ..sort
            },
        ] {
            image.ordinary_query_links[2] = invalid;
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
        image.ordinary_query_links[2] = sort;
        verify::module_with_seeded_choices(ir, &image).unwrap();
    }
}
