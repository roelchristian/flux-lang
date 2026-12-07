//! A symbolic table may enter an exact named body whose formal reads only
//! inspect the table as a whole.
use super::*;

#[derive(Default)]
pub(super) struct ReadOnlyTables {
    reads: HashSet<ExprId>,
    native_reads: HashSet<ExprId>,
    observer_callees: HashSet<ExprId>,
    direct_bodies: HashSet<ExprId>,
    forwarding_bodies: HashSet<ExprId>,
    arguments: HashSet<ExprId>,
    reader_callees: HashSet<ExprId>,
}

impl ReadOnlyTables {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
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
        let mut forwarders: HashMap<ExprId, Vec<(ExprId, ExprId)>> = HashMap::new();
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
            if let Some((callee, read)) =
                exact_forwarder(source, bindings, def.body, input, output, reads)
            {
                forwarders.entry(callee).or_default().push((def.body, read));
                continue;
            }
            let tail = plain_tail(source, def.body);
            let passthrough = equivalent_type(input, output)
                && matches!(source.node(tail).kind, ExprKind::Load(symbol) if symbol == *formal);
            let mut observed = Vec::new();
            let proved = reads.iter().copied().all(|read| {
                if !checked_load(source, read, input) {
                    return false;
                }
                if passthrough && read == tail {
                    return true;
                }
                if !owned_by(source, scopes, &body_owners, read, def.body) {
                    return false;
                }
                let Some(callee) = scopes.parents[read.0]
                    .and_then(|parent| exact_observer(ir, bindings, ExprId(parent), read))
                else {
                    return false;
                };
                observed.push((read, callee));
                true
            });
            if proved && !observed.is_empty() {
                for (read, callee) in observed {
                    proof.reads.insert(read);
                    if let Some(callee) = callee {
                        proof.native_reads.insert(read);
                        proof.observer_callees.insert(callee);
                    }
                }
                if !passthrough && output.find_map(Type::variable_id).is_none() {
                    proof.direct_bodies.insert(def.body);
                }
            }
        }
        if !proof.direct_bodies.is_empty() {
            let closed = proof.closed_regions(source, &scopes.parents);
            proof.direct_bodies.retain(|body| closed[body.0]);
        }
        let mut available: Vec<_> = proof.direct_bodies.iter().copied().collect();
        while let Some(body) = available.pop() {
            if let Some(calls) = forwarders.remove(&body) {
                for (forwarder, read) in calls {
                    if proof.direct_bodies.insert(forwarder) {
                        proof.forwarding_bodies.insert(forwarder);
                        proof.reads.insert(read);
                        available.push(forwarder);
                    }
                }
            }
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
            let origin = ExprId(index);
            let read = self.reads(origin) || self.observer_callees.contains(&origin);
            if !closed[index]
                || !read && (!closed_type(&node.ty) || !layout_closed)
                || !self.forwarding_bodies.contains(&origin)
                    && !node.callee_type.as_ref().is_none_or(closed_type)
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

    pub(super) fn record_arguments(
        &mut self,
        arguments: HashSet<ExprId>,
        reader_callees: HashSet<ExprId>,
    ) {
        self.arguments = arguments;
        self.reader_callees = reader_callees;
    }

    pub(super) fn reads(&self, origin: ExprId) -> bool {
        self.reads.contains(&origin)
    }

    pub(super) fn native_reads(&self, origin: ExprId) -> bool {
        self.native_reads.contains(&origin)
    }

    pub(super) fn retains_argument(&self, origin: ExprId) -> bool {
        self.arguments.contains(&origin)
    }

    pub(super) fn retains_callee(&self, origin: ExprId) -> bool {
        self.reader_callees.contains(&origin)
    }

    pub(super) fn is_argument(
        &self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        call: ExprId,
        operand: ExprId,
    ) -> bool {
        let node = source.node(call);
        if node.table_schema != source.instance_schema(&node.ty)
            || node.lift_mode.is_some()
            || !fixed_symbolic_table(&source.node(operand).ty)
        {
            return false;
        }
        let ExprKind::Call(target, args) = &node.kind else {
            return false;
        };
        let (body, signature) = match (target, args.as_slice()) {
            (Target::Symbol(symbol), [argument]) if *argument == operand => {
                (bindings.callable_body(*symbol), None)
            }
            (Target::Builtin(CoreOp::Apply), [callee, argument])
                if *argument == operand && node.callee_type.is_none() =>
            {
                (
                    named_reader(source, bindings, *callee),
                    Some(&source.node(*callee).ty),
                )
            }
            _ => return false,
        };
        body.filter(|body| self.direct_bodies.contains(body))
            .and_then(|body| source.callable_descriptor(body))
            .is_some_and(|descriptor| {
                descriptor.formals.len() == 1
                    && match signature {
                        Some(signature @ Type::Fun(input, output)) => {
                            equivalent_type(input, &source.node(operand).ty)
                                && equivalent_type(output, &node.ty)
                                && signature_instance_in(
                                    Some(source),
                                    &descriptor.declared,
                                    signature,
                                )
                        }
                        None => table_operand::checked_arguments_with(
                            source,
                            call,
                            &descriptor.declared,
                            args,
                            |_, _| true,
                        ),
                        _ => false,
                    }
            })
    }
}

fn checked_load(source: &HirProgram, origin: ExprId, input: &Type) -> bool {
    let node = source.node(origin);
    equivalent_type(&node.ty, input)
        && node.table_schema == source.instance_schema(&node.ty)
        && node.lift_mode.is_none()
        && node.callee_type.is_none()
        && node.evidence.is_none()
}

fn exact_forwarder(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    body: ExprId,
    input: &Type,
    output: &Type,
    reads: &[ExprId],
) -> Option<(ExprId, ExprId)> {
    let [read] = reads else {
        return None;
    };
    let node = source.node(body);
    let ExprKind::Call(Target::Symbol(symbol), args) = &node.kind else {
        return None;
    };
    if args.as_slice() != [*read]
        || !closed_type(output)
        || !equivalent_type(output, &node.ty)
        || node.table_schema != source.instance_schema(&node.ty)
        || !checked_load(source, *read, input)
    {
        return None;
    }
    let callee = bindings.callable_body(*symbol)?;
    let descriptor = source.callable_descriptor(callee)?;
    (descriptor.formals.len() == 1
        && table_operand::checked_arguments_with(
            source,
            body,
            &descriptor.declared,
            args,
            |_, _| true,
        ))
    .then_some((callee, *read))
}

fn named_reader(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
) -> Option<ExprId> {
    let actual = &source.node(origin).ty;
    for _ in 0..32 {
        let node = source.node(origin);
        if node.lift_mode.is_some()
            || node.callee_type.is_some()
            || node.table_schema != source.instance_schema(&node.ty)
            || !signature_instance_in(Some(source), &node.ty, actual)
        {
            return None;
        }
        match node.kind {
            ExprKind::Reference(Target::Symbol(symbol)) => return bindings.callable_body(symbol),
            ExprKind::Load(symbol) => origin = bindings.immutable_value(symbol)?,
            _ => return None,
        }
    }
    None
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

fn exact_observer(
    ir: ExecutionIr<'_>,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
    operand: ExprId,
) -> Option<Option<ExprId>> {
    let source = ir.program();
    let ExprKind::Call(Target::Builtin(operation), args) = &source.node(origin).kind else {
        return table_layouts::passive_column_projection(source, origin, operand).then_some(None);
    };
    if *operation == CoreOp::Apply {
        let [callee, _] = args.as_slice() else {
            return None;
        };
        empty_table_observer::admit_for_formal(source, bindings, origin, operand)?;
        return Some(Some(*callee));
    }
    if args.as_slice() != [operand] {
        return None;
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
        .then_some(None)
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
