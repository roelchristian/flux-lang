//! A symbolic table may enter an exact named body whose formal reads only
//! inspect the table as a whole.
use super::*;

#[derive(Default)]
pub(super) struct ReadOnlyTables {
    reads: HashSet<ExprId>,
    direct_bodies: HashSet<ExprId>,
    arguments: HashSet<ExprId>,
}

impl ReadOnlyTables {
    pub(super) fn derive(
        source: &HirProgram,
        scopes: &EvidenceScopes,
        definitions: &[&Definition],
    ) -> Self {
        let ir = ExecutionIr::from_prepared(source);
        let body_owners: HashSet<_> = definitions
            .iter()
            .filter(|def| !def.formals.is_empty())
            .map(|def| def.body)
            .collect();
        let mut loads: HashMap<SymbolId, Vec<ExprId>> = HashMap::new();
        for (index, node) in source.arena.iter().enumerate() {
            if let ExprKind::Load(symbol) = node.kind {
                loads.entry(symbol).or_default().push(ExprId(index));
            }
        }

        let mut proof = Self::default();
        for def in definitions {
            let ([formal], Type::Fun(input, output)) = (def.formals.as_slice(), &def.scheme.ty)
            else {
                continue;
            };
            if !fixed_symbolic_table(input)
                || !def.scheme.constraints.is_empty()
                || !def.scheme.row_lacks.is_empty()
            {
                continue;
            }
            let Some(reads) = loads.get(formal) else {
                continue;
            };
            let tail = plain_tail(source, def.body);
            let passthrough = equivalent_type(input, output)
                && matches!(source.node(tail).kind, ExprKind::Load(symbol) if symbol == *formal);
            let mut observed = Vec::new();
            let proved = reads.iter().copied().all(|read| {
                let node = source.node(read);
                if !equivalent_type(&node.ty, input)
                    || node.table_schema != source.instance_schema(&node.ty)
                    || node.lift_mode.is_some()
                    || node.callee_type.is_some()
                    || node.evidence.is_some()
                {
                    return false;
                }
                if passthrough && read == tail {
                    return true;
                }
                if !owned_by(source, scopes, &body_owners, read, def.body)
                    || !scopes.parents[read.0]
                        .is_some_and(|parent| exact_observer(ir, ExprId(parent), read))
                {
                    return false;
                }
                observed.push(read);
                true
            });
            if proved && !observed.is_empty() {
                proof.reads.extend(observed);
                if !passthrough && output.find_map(Type::variable_id).is_none() {
                    proof.direct_bodies.insert(def.body);
                }
            }
        }
        if !proof.direct_bodies.is_empty() {
            let closed = proof.closed_regions(source, &scopes.parents);
            proof.direct_bodies.retain(|body| closed[body.0]);
        }
        proof
    }

    pub(super) fn closed_regions(
        &self,
        source: &HirProgram,
        parents: &[Option<usize>],
    ) -> Vec<bool> {
        let mut closed = vec![true; source.arena.len()];
        for (index, node) in source.arena.iter().enumerate() {
            let layout_closed = node
                .table_schema
                .as_deref()
                .is_none_or(|schema| match schema {
                    crate::hir::TableSchema::Named(fields) => {
                        fields.iter().all(|(_, ty)| closed_type(ty))
                    }
                    crate::hir::TableSchema::Positional(items) => items.iter().all(closed_type),
                });
            let steps_closed = match &node.kind {
                ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } => {
                    steps.iter().all(|step| closed_table_step(step, &closed))
                }
                _ => true,
            };
            let read = self.reads(ExprId(index));
            if !closed[index]
                || !read && (!closed_type(&node.ty) || !layout_closed)
                || !node.callee_type.as_ref().is_none_or(closed_type)
                || !steps_closed
            {
                closed[index] = false;
                if let Some(parent) = parents[index] {
                    closed[parent] = false;
                }
            }
        }
        closed
    }

    pub(super) fn record_arguments(&mut self, arguments: HashSet<ExprId>) {
        self.arguments = arguments;
    }

    pub(super) fn reads(&self, origin: ExprId) -> bool {
        self.reads.contains(&origin)
    }

    pub(super) fn retains_argument(&self, origin: ExprId) -> bool {
        self.arguments.contains(&origin)
    }

    pub(super) fn is_direct_argument(
        &self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        call: ExprId,
        operand: ExprId,
    ) -> bool {
        let node = source.node(call);
        let ExprKind::Call(Target::Symbol(symbol), args) = &node.kind else {
            return false;
        };
        if args.as_slice() != [operand]
            || node.table_schema != source.instance_schema(&node.ty)
            || !fixed_symbolic_table(&source.node(operand).ty)
        {
            return false;
        }
        bindings
            .callable_body(*symbol)
            .filter(|body| self.direct_bodies.contains(body))
            .and_then(|body| source.callable_descriptor(body))
            .is_some_and(|descriptor| {
                descriptor.formals.len() == 1
                    && table_operand::checked_arguments_with(
                        source,
                        call,
                        &descriptor.declared,
                        args,
                        |_, _| true,
                    )
            })
    }
}

fn fixed_symbolic_table(ty: &Type) -> bool {
    matches!(ty, Type::Table(row) if matches!(row.as_ref(), Type::Record(row) if row.tail.is_none())
        || matches!(row.as_ref(), Type::Tuple(_)))
        && ty.find_map(Type::variable_id).is_some()
        && !has_residual_row(ty)
        && ty.find_map(Type::constructor_variable_id).is_none()
}

fn plain_tail(source: &HirProgram, mut origin: ExprId) -> ExprId {
    while let ExprKind::Block {
        suspended: false,
        tail: Some(tail),
        ..
    } = source.node(origin).kind
    {
        origin = tail;
    }
    origin
}

fn owned_by(
    source: &HirProgram,
    scopes: &EvidenceScopes,
    bodies: &HashSet<ExprId>,
    mut origin: ExprId,
    owner: ExprId,
) -> bool {
    loop {
        if matches!(
            source.node(origin).kind,
            ExprKind::Closure { .. }
                | ExprKind::Block {
                    suspended: true,
                    ..
                }
        ) {
            return false;
        }
        if origin == owner {
            return true;
        }
        let Some(parent) = scopes.parents[origin.0].filter(|_| !bodies.contains(&origin)) else {
            return false;
        };
        origin = ExprId(parent);
    }
}

fn exact_observer(ir: ExecutionIr<'_>, origin: ExprId, operand: ExprId) -> bool {
    let ExprKind::Call(Target::Builtin(operation), args) = &ir.program().node(origin).kind else {
        return table_layouts::passive_column_projection(ir.program(), origin, operand);
    };
    if args.as_slice() != [operand] {
        return false;
    }
    let site = match operation {
        CoreOp::Count => {
            crate::hir::NativeKernelSite::admit_layout_count(ir, origin, |arg| arg == operand)
        }
        CoreOp::TableSchemaInfo | CoreOp::TableDescribeInfo => {
            crate::hir::NativeKernelSite::admit_leaf(ir, origin)
        }
        _ => None,
    };
    site.is_some_and(|site| site.operation == *operation)
}

fn closed_type(ty: &Type) -> bool {
    ty.find_map(Type::variable_id).is_none() && ty.find_map(Type::constructor_variable_id).is_none()
}

pub(in crate::compiler::hir::executable) fn closed_table_step(
    step: &Step,
    closed: &[bool],
) -> bool {
    match step {
        Step::Define(def) => {
            def.formals.is_empty()
                && def.scheme.vars.is_empty()
                && def.scheme.constraints.is_empty()
                && def.scheme.row_lacks.is_empty()
                && closed_type(&def.scheme.ty)
                && closed[def.body.0]
        }
        Step::Evaluate { body, .. } => closed[body.0],
    }
}
