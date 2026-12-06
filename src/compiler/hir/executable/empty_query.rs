//! Exact callback-free source plans over a certified empty table.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct EmptyQueries {
    sources: HashSet<ExprId>,
    runs: HashMap<ExprId, ExprId>,
    values: HashSet<ExprId>,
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
                result.sources.insert(origin);
            }
        }
        if result.sources.is_empty() {
            return result;
        }
        for (index, node) in source.arena.iter().enumerate() {
            if node.ty.query_row().is_none() {
                continue;
            }
            let origin = ExprId(index);
            if reaches(source, bindings, origin, &result.sources).is_some() {
                result.values.insert(origin);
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
            let Some(query) = reaches(source, bindings, *operand, &result.sources) else {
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
        for &origin in &result.values {
            let exact_terminal = scopes.parents[origin.0].is_some_and(|parent| {
                result.runs.contains_key(&ExprId(parent))
                    && matches!(&source.arena[parent].kind, ExprKind::Call(_, args)
                        if args.as_slice() == [origin])
            });
            if !stored.contains(&origin) && !exact_terminal {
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

    pub(super) fn source(&self, origin: ExprId) -> bool {
        self.sources.contains(&origin)
    }

    pub(super) fn run(&self, origin: ExprId) -> Option<ExprId> {
        self.runs.get(&origin).copied()
    }

    pub(super) fn retains_query(&self, origin: ExprId) -> bool {
        self.values.contains(&origin)
    }

    pub(super) fn retains_table(&self, origin: ExprId) -> bool {
        self.tables.contains(&origin)
    }

    pub(super) fn rejects(&self, origin: ExprId) -> bool {
        self.rejected.contains(&origin)
    }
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
        let node = source.node(origin);
        let ExprKind::Load(symbol) = node.kind else {
            return None;
        };
        let next = bindings.immutable_value(symbol)?;
        if !equivalent_type(&node.ty, &source.node(next).ty) {
            return None;
        }
        origin = next;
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
        && node.ty.find_map(Type::variable_id).is_some()
        && !has_residual_row(&node.ty)
        && node
            .ty
            .query_row()
            .is_some_and(|output| equivalent_type(row, output))
        && node
            .table_schema
            .as_ref()
            .is_none_or(|layout| ir.program().instance_schema(&node.ty).as_ref() == Some(layout))
}

pub(super) fn source_kernel(
    ir: ExecutionIr<'_>,
    origin: ExprId,
) -> Option<super::super::NativeKernelSite> {
    let call = ir.kernel_call(origin)?;
    let [table] = call.operands() else {
        return None;
    };
    admits_source(ir, origin, *table).then_some(super::super::NativeKernelSite {
        origin,
        operation: CoreOp::QueryFrom,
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
    ! print (df.schema (query.run (query.from (empty ()))))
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
            .find(|call| matches!(call.callee, Callee::Query(site) if site.empty_source.is_some()))
            .unwrap();
        let Callee::Query(site) = terminal.callee else {
            unreachable!("the selected call has a query terminal");
        };
        terminal.callee = Callee::Query(QuerySite {
            empty_source: None,
            ..site
        });
        assert!(verify::module(ir, &image).is_err());

        let callback = source.replace(
            "query.run (query.from (empty ()))",
            "query.run (query.select (\\row -> .{key := .id row}) (query.from (empty ())))",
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
