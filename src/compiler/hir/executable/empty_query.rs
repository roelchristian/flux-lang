//! Exact callback-free source plans over a certified empty table.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyQueryPlan {
    pub(crate) source: ExprId,
    pub(crate) depth: usize,
}

#[derive(Default)]
pub(super) struct EmptyQueries {
    constructors: HashMap<ExprId, CoreOp>,
    runs: HashMap<ExprId, EmptyQueryPlan>,
    values: HashMap<ExprId, EmptyQueryPlan>,
    tables: HashSet<ExprId>,
    rejected: HashSet<ExprId>,
}

impl EmptyQueries {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
        verified_empty: impl Fn(ExprId) -> bool,
    ) -> Self {
        let ir = ExecutionIr::from_prepared(source);
        let mut result = Self::default();
        for (index, node) in source.arena.iter().enumerate() {
            let ExprKind::Call(Target::Builtin(CoreOp::QueryFrom), args) = &node.kind else {
                continue;
            };
            let [table] = args.as_slice() else {
                continue;
            };
            let origin = ExprId(index);
            if verified_empty(*table) && admits_source(ir, origin, *table) {
                result.constructors.insert(origin, CoreOp::QueryFrom);
                result.values.insert(
                    origin,
                    EmptyQueryPlan {
                        source: origin,
                        depth: 1,
                    },
                );
            }
        }
        if result.constructors.is_empty() {
            return result;
        }
        let mut stages = HashMap::new();
        for (index, node) in source.arena.iter().enumerate() {
            if !symbolic_query(&node.ty) {
                continue;
            }
            let origin = ExprId(index);
            if let Some(child) = limit_input(ir, origin) {
                stages.insert(origin, child);
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            if !symbolic_query(&node.ty) {
                continue;
            }
            let origin = ExprId(index);
            if let Some(plan) = trace(source, bindings, origin, &result.values, &stages) {
                result.values.insert(origin, plan);
                if stages.contains_key(&origin) {
                    result.constructors.insert(origin, CoreOp::QueryLimit);
                }
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            let ExprKind::Call(Target::Builtin(CoreOp::QueryMaterialize), args) = &node.kind else {
                continue;
            };
            let [operand] = args.as_slice() else {
                continue;
            };
            let origin = ExprId(index);
            let Some(query) = result.values.get(operand).copied() else {
                continue;
            };
            if QuerySite::admit_generic(source, origin).is_some()
                && ir
                    .kernel_call(origin)
                    .is_some_and(|call| call.source_operation_matches(ir))
                && node.table_schema == source.instance_schema(&node.ty)
            {
                result.runs.insert(origin, query);
                result.tables.insert(origin);
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            if matches!(node.ty, Type::Table(_))
                && reaches(source, bindings, ExprId(index), &result.tables).is_some()
            {
                result.tables.insert(ExprId(index));
            }
        }
        let stored = table_layouts::monomorphic_bindings(source, definitions);
        for &origin in result.values.keys() {
            let exact_terminal = scopes.parents[origin.0].is_some_and(|parent| {
                result.runs.contains_key(&ExprId(parent))
                    && matches!(&source.arena[parent].kind, ExprKind::Call(_, args)
                        if args.as_slice() == [origin])
            });
            let exact_stage = scopes.parents[origin.0].is_some_and(|parent| {
                let parent = ExprId(parent);
                result.constructors.get(&parent) == Some(&CoreOp::QueryLimit)
                    && stages.get(&parent) == Some(&origin)
            });
            if !stored.contains(&origin) && !exact_terminal && !exact_stage {
                result.rejected.insert(origin);
            }
        }
        for &origin in &result.tables {
            if !stored.contains(&origin)
                && scopes.parents[origin.0].is_some_and(|parent| {
                    !table_layouts::passive_observation(
                        source,
                        bindings,
                        ExprId(parent),
                        origin,
                        TableValueKind::Empty,
                    )
                })
            {
                result.rejected.insert(origin);
            }
        }
        result
    }

    pub(super) fn constructor(&self, origin: ExprId) -> Option<CoreOp> {
        self.constructors.get(&origin).copied()
    }

    pub(super) fn run(&self, origin: ExprId) -> Option<EmptyQueryPlan> {
        self.runs.get(&origin).copied()
    }

    pub(super) fn retains_query(&self, origin: ExprId) -> bool {
        self.values.contains_key(&origin)
    }

    pub(super) fn retains_table(&self, origin: ExprId) -> bool {
        self.tables.contains(&origin)
    }

    pub(super) fn rejects(&self, origin: ExprId) -> bool {
        self.rejected.contains(&origin)
    }
}

fn symbolic_query(ty: &Type) -> bool {
    ty.query_row().is_some() && ty.find_map(Type::variable_id).is_some() && !has_residual_row(ty)
}

fn trace(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
    proved: &HashMap<ExprId, EmptyQueryPlan>,
    stages: &HashMap<ExprId, ExprId>,
) -> Option<EmptyQueryPlan> {
    let mut aliases = 32usize;
    let mut limits = 0;
    loop {
        if let Some(plan) = proved.get(&origin) {
            let depth = plan.depth + limits;
            return (depth <= QUERY_DEMAND_PLAN_LIMIT).then_some(EmptyQueryPlan {
                source: plan.source,
                depth,
            });
        }
        if let Some(input) = stages.get(&origin) {
            limits += 1;
            if limits >= QUERY_DEMAND_PLAN_LIMIT {
                return None;
            }
            origin = *input;
            continue;
        }
        aliases = aliases.checked_sub(1)?;
        origin = alias_input(source, bindings, origin)?;
    }
}

fn alias_input(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<ExprId> {
    let node = source.node(origin);
    let ExprKind::Load(symbol) = node.kind else {
        return None;
    };
    let next = bindings.immutable_value(symbol)?;
    equivalent_type(&node.ty, &source.node(next).ty).then_some(next)
}

fn reaches(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
    proved: &HashSet<ExprId>,
) -> Option<ExprId> {
    for _ in 0..32 {
        if proved.contains(&origin) {
            return Some(origin);
        }
        origin = alias_input(source, bindings, origin)?;
    }
    None
}

pub(super) fn admits_source(ir: ExecutionIr<'_>, origin: ExprId, table: ExprId) -> bool {
    let Some(call) = ir.kernel_call(origin) else {
        return false;
    };
    let node = ir.program().node(origin);
    let Type::Table(row) = &ir.program().node(table).ty else {
        return false;
    };
    call.operation() == CoreOp::QueryFrom
        && call.operands() == [table]
        && call.lift().is_none()
        && node.callee_type.is_none()
        && call.source_operation_matches(ir)
        && symbolic_query(&node.ty)
        && node
            .ty
            .query_row()
            .is_some_and(|output| equivalent_type(row, output))
        && node
            .table_schema
            .as_ref()
            .is_none_or(|layout| ir.program().instance_schema(&node.ty).as_ref() == Some(layout))
}

fn limit_input(ir: ExecutionIr<'_>, origin: ExprId) -> Option<ExprId> {
    let call = ir.kernel_call(origin)?;
    let [count, child] = call.operands() else {
        return None;
    };
    let source = ir.program();
    let node = source.node(origin);
    (call.operation() == CoreOp::QueryLimit
        && call.lift().is_none()
        && node.callee_type.is_none()
        && call.source_operation_matches(ir)
        && symbolic_query(&node.ty)
        && source.node(*count).ty == Type::Prim(Prim::N)
        && equivalent_type(&source.node(*child).ty, call.result())
        && node.table_schema == source.instance_schema(&node.ty))
    .then_some(*child)
}

pub(super) fn constructor_kernel(
    ir: ExecutionIr<'_>,
    origin: ExprId,
    operation: CoreOp,
) -> Option<super::super::NativeKernelSite> {
    let valid = match operation {
        CoreOp::QueryFrom => {
            let call = ir.kernel_call(origin)?;
            let [table] = call.operands() else {
                return None;
            };
            admits_source(ir, origin, *table)
        }
        CoreOp::QueryLimit => limit_input(ir, origin).is_some(),
        _ => false,
    };
    valid.then_some(super::super::NativeKernelSite {
        origin,
        operation,
        family: super::super::KernelFamily::DeferredConstructor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_run_requires_its_exact_source_and_declines_callback_plans() {
        let source = r#"<< df
<< query
empty(unit:()):#.{id:z,cell:~a} := #[]
!^ =>
    ! print "before"
    ! print (df.schema (query.run (query.limit 1n (query.from (empty ())))))
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_strict_actions(ir)
            .unwrap()
            .expect("verified callback-free empty source");
        let terminal = image
            .sites
            .iter_mut()
            .find(|call| matches!(call.callee, Callee::Query(site) if site.empty_plan.is_some()))
            .unwrap();
        let Callee::Query(site) = terminal.callee else {
            unreachable!("the selected call has a query terminal");
        };
        let plan = site.empty_plan.unwrap();
        assert_eq!(plan.depth, 2);
        terminal.callee = Callee::Query(QuerySite {
            empty_plan: Some(EmptyQueryPlan { depth: 1, ..plan }),
            ..site
        });
        assert!(verify::module(ir, &image).is_err());

        let callback = source.replace(
            "query.run (query.limit 1n (query.from (empty ())))",
            "query.run (query.select (\\row -> .{key := .id row}) (query.limit 1n (query.from (empty ()))))",
        );
        let syntax = crate::parser::parse(&callback).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        assert!(
            ExecutableModule::admit_strict_actions(prepared.execution_ir())
                .unwrap()
                .is_none()
        );
    }
}
