//! A symbolic table may enter an exact named body whose formal reads only
//! inspect the table as a whole.
use super::*;

mod calls;
mod returned;

#[derive(Default)]
pub(super) struct ReadOnlyTables {
    reads: HashSet<ExprId>,
    native_reads: HashSet<ExprId>,
    observer_callees: HashSet<ExprId>,
    alias_initializers: HashSet<ExprId>,
    direct_bodies: HashMap<ExprId, Vec<usize>>,
    forwarding_bodies: HashSet<ExprId>,
    arguments: HashSet<ExprId>,
    reader_values: HashSet<ExprId>,
    returned: returned::ReturnedReaders,
}

#[derive(Clone, Default)]
struct FormalReads {
    observed: Vec<(ExprId, Option<ExprId>)>,
    aliases: Vec<ExprId>,
}

struct Readers<'a> {
    ir: ExecutionIr<'a>,
    bindings: &'a captura::CapturaBindings,
    scopes: &'a EvidenceScopes,
    owners: HashSet<ExprId>,
    loads: HashMap<SymbolId, Vec<ExprId>>,
    aliases: HashMap<ExprId, &'a Definition>,
}

impl ReadOnlyTables {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &EvidenceScopes,
        definitions: &[&Definition],
    ) -> Self {
        let mut loads: HashMap<SymbolId, Vec<ExprId>> = HashMap::new();
        for (index, node) in source.arena.iter().enumerate() {
            if let ExprKind::Load(symbol) = node.kind {
                loads.entry(symbol).or_default().push(ExprId(index));
            }
        }
        let readers = Readers {
            ir: ExecutionIr::from_prepared(source),
            bindings,
            scopes,
            owners: definitions
                .iter()
                .filter(|def| !def.formals.is_empty())
                .map(|def| def.body)
                .collect(),
            loads,
            aliases: definitions
                .iter()
                .filter(|def| {
                    def.formals.is_empty()
                        && def.scheme.vars.is_empty()
                        && def.scheme.constraints.is_empty()
                        && def.scheme.row_lacks.is_empty()
                        && def.scheme.ty == source.node(def.body).ty
                })
                .map(|&def| (def.body, def))
                .collect(),
        };

        let mut proof = Self::default();
        let mut forwarders: HashMap<ExprId, Vec<(ExprId, ExprId)>> = HashMap::new();
        for def in definitions {
            if !def.scheme.constraints.is_empty() || !def.scheme.row_lacks.is_empty() {
                continue;
            }
            let inputs: Vec<_> = formal_argument_types(&def.scheme.ty, def.formals.len()).collect();
            if inputs.len() != def.formals.len()
                || inputs
                    .iter()
                    .any(|ty| !closed_type(ty) && !fixed_symbolic_table(ty))
            {
                continue;
            }
            let required: Vec<_> = inputs
                .into_iter()
                .enumerate()
                .filter(|(_, input)| fixed_symbolic_table(input))
                .collect();
            if required.is_empty() {
                continue;
            }
            let output = &source.node(def.body).ty;
            if let ([(0, input)], [formal]) = (required.as_slice(), def.formals.as_slice()) {
                if let Some((callee, read)) = exact_forwarder(
                    source,
                    bindings,
                    def.body,
                    input,
                    output,
                    readers.loads.get(formal).map_or(&[], Vec::as_slice),
                ) {
                    forwarders.entry(callee).or_default().push((def.body, read));
                    continue;
                }
            }
            let tail = plain_tail(source, def.body);
            let passthrough = matches!((required.as_slice(), def.formals.as_slice()),
                ([(0, input)], [formal]) if equivalent_type(input, output)
                    && matches!(source.node(tail).kind, ExprKind::Load(symbol) if symbol == *formal));
            let Some(reads) = required
                .iter()
                .map(|&(slot, input)| {
                    readers.prove_reads(
                        def.body,
                        def.formals[slot],
                        input,
                        passthrough.then_some(tail),
                    )
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            if reads.iter().all(|reads| reads.observed.is_empty()) {
                continue;
            }
            for reads in reads {
                proof.record_reads(&reads);
            }
            if !passthrough && closed_type(output) {
                proof.direct_bodies.insert(
                    def.body,
                    required.into_iter().map(|(slot, _)| slot).collect(),
                );
            }
        }
        if !proof.direct_bodies.is_empty() {
            let closed = proof.closed_regions(source, &scopes.parents);
            proof.direct_bodies.retain(|body, _| closed[body.0]);
        }
        let mut available: Vec<_> = proof.direct_bodies.keys().copied().collect();
        while let Some(body) = available.pop() {
            if let Some(calls) = forwarders.remove(&body) {
                for (forwarder, read) in calls {
                    if let std::collections::hash_map::Entry::Vacant(body) =
                        proof.direct_bodies.entry(forwarder)
                    {
                        body.insert(vec![0]);
                        proof.forwarding_bodies.insert(forwarder);
                        proof.reads.insert(read);
                        available.push(forwarder);
                    }
                }
            }
        }
        proof.returned = returned::ReturnedReaders::derive(&readers, &proof);
        proof
    }

    fn record_reads(&mut self, reads: &FormalReads) {
        self.alias_initializers
            .extend(reads.aliases.iter().copied());
        for &(read, callee) in &reads.observed {
            self.reads.insert(read);
            if let Some(callee) = callee {
                self.native_reads.insert(read);
                self.observer_callees.insert(callee);
            }
        }
    }

    pub(super) fn curried_summary(&self, factory: ExprId) -> Option<ExprId> {
        self.returned.curried_summary(factory)
    }

    pub(super) fn activate_curried(&mut self, factory: ExprId, body: ExprId) {
        if let Some(reads) = self.returned.activate_curried(factory, body) {
            self.record_reads(&reads);
        }
    }

    pub(super) fn omits_capture(&self, body: ExprId, owner: ExprId, variable: u32) -> bool {
        self.returned.omits_capture(body, owner, variable)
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
                    steps.iter().all(|step| self.closed_step(step, &closed))
                }
                _ => true,
            };
            let origin = ExprId(index);
            let read = self.reads(origin)
                || self.observer_callees.contains(&origin)
                || self.alias_initializers.contains(&origin);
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

    pub(super) fn closed_step(&self, step: &Step, closed: &[bool]) -> bool {
        closed_table_step(step, closed)
            || matches!(step, Step::Define(def) if self.alias_initializers.contains(&def.body)
                && closed[def.body.0])
    }

    pub(super) fn record_calls(&mut self, arguments: HashSet<ExprId>, values: HashSet<ExprId>) {
        self.arguments = arguments;
        self.reader_values = values;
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

    pub(super) fn retains_value(&self, origin: ExprId) -> bool {
        self.reader_values.contains(&origin)
    }
}

impl Readers<'_> {
    fn prove_reads(
        &self,
        owner: ExprId,
        formal: SymbolId,
        input: &Type,
        passthrough: Option<ExprId>,
    ) -> Option<FormalReads> {
        let source = self.ir.program();
        let mut proof = FormalReads::default();
        let mut pending = vec![formal];
        let mut seen = HashSet::new();
        while let Some(binding) = pending.pop() {
            if !seen.insert(binding) {
                return None;
            }
            for &read in self.loads.get(&binding).into_iter().flatten() {
                if !checked_load(source, read, input)
                    || !owned_by(source, self.scopes, &self.owners, read, owner)
                {
                    return None;
                }
                if binding == formal && passthrough == Some(read) {
                    continue;
                }
                if let Some(alias) = self.aliases.get(&read) {
                    proof.aliases.push(read);
                    pending.push(alias.symbol);
                    continue;
                }
                let parent = ExprId(self.scopes.parents[read.0]?);
                let callee = exact_observer(self.ir, self.bindings, parent, read)?;
                proof.observed.push((read, callee));
            }
        }
        Some(proof)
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

fn closed_table_step(step: &Step, closed: &[bool]) -> bool {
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
