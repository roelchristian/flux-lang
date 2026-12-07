//! Exact returned closures with checked table observations and closed captures.
use super::*;

struct CurriedReader {
    body: ExprId,
    variables: Vec<u32>,
    reads: FormalReads,
}

#[derive(Default)]
pub(super) struct ReturnedReaders {
    closed: HashSet<ExprId>,
    curried: HashMap<ExprId, CurriedReader>,
    omissions: HashMap<(ExprId, ExprId), Vec<u32>>,
}

impl ReturnedReaders {
    pub(super) fn derive(readers: &Readers<'_>, owners: &ReadOnlyTables) -> Self {
        let source = readers.ir.program();
        let parents = &readers.scopes.parents;
        let plain = std::cell::OnceCell::new();
        let mut candidates = ReadOnlyTables::default();
        let mut result = Self::default();
        for def in source.groups.iter().flatten() {
            if def.formals.is_empty()
                || !def.scheme.constraints.is_empty()
                || !def.scheme.row_lacks.is_empty()
            {
                continue;
            }
            let closure = plain_tail(source, def.body);
            let variables = template_variables(&def.scheme.ty);
            if variables.is_empty()
                || !matches!(source.node(closure).kind, ExprKind::Closure { .. })
            {
                continue;
            }
            let plain = plain.get_or_init(|| plain_regions(source, parents));
            if closure_tail(source, plain, def.body) != Some(closure) {
                continue;
            }
            let node = source.node(closure);
            let ExprKind::Closure { body, formals } = &node.kind else {
                continue;
            };
            let [formal] = formals.as_slice() else {
                continue;
            };
            let Type::Fun(input, output) = &node.ty else {
                continue;
            };
            if node.lift_mode.is_some()
                || node.callee_type.is_some()
                || node.evidence.is_some()
                || node.table_schema != source.instance_schema(&node.ty)
                || !plain[body.0]
                || !output.frame_free()
                || !closed_captures(readers, closure, *body)
            {
                continue;
            }
            if input.frame_free() && owners.direct_bodies.contains_key(&def.body) {
                result.closed.insert(def.body);
                result.omissions.insert((*body, def.body), variables);
                continue;
            }
            let Type::Fun(key, residual) = &def.scheme.ty else {
                continue;
            };
            if closure != def.body
                || def.formals.len() != 1
                || !key.frame_free()
                || !equivalent_type(residual, &node.ty)
                || !fixed_symbolic_table(input)
                || variables != template_variables(input)
            {
                continue;
            }
            let Some(reads) = readers.prove_reads(*body, *formal, input, None) else {
                continue;
            };
            candidates.record_reads(&reads);
            result.curried.insert(
                def.body,
                CurriedReader {
                    body: *body,
                    variables,
                    reads,
                },
            );
        }
        if !result.curried.is_empty() {
            let closed = candidates.closed_regions(source, parents);
            result
                .curried
                .retain(|_, candidate| closed[candidate.body.0]);
        }
        result
    }

    pub(super) fn closed_factory(&self, factory: ExprId) -> bool {
        self.closed.contains(&factory)
    }

    pub(super) fn curried_summary(&self, factory: ExprId) -> Option<ExprId> {
        self.curried.get(&factory).map(|reader| reader.body)
    }

    pub(super) fn activate_curried(
        &mut self,
        factory: ExprId,
        body: ExprId,
    ) -> Option<FormalReads> {
        let candidate = self.curried.get(&factory)?;
        if candidate.body != body || self.omissions.contains_key(&(body, factory)) {
            return None;
        }
        self.omissions
            .insert((body, factory), candidate.variables.clone());
        Some(candidate.reads.clone())
    }

    pub(super) fn omits_capture(&self, body: ExprId, owner: ExprId, variable: u32) -> bool {
        self.omissions
            .get(&(body, owner))
            .is_some_and(|variables| variables.binary_search(&variable).is_ok())
    }
}

fn closed_captures(readers: &Readers<'_>, closure: ExprId, body: ExprId) -> bool {
    let source = readers.ir.program();
    source.root_only_capture(closure)
        || source.with_capture_plan(CaptureSite::Expression(closure), |symbols| {
            symbols.iter().all(|symbol| {
                let Some(uses) = readers.loads.get(symbol) else {
                    return false;
                };
                let mut within = uses
                    .iter()
                    .copied()
                    .filter(|&read| owned_by(source, readers.scopes, &readers.owners, read, body));
                within.next().is_some_and(|first| {
                    source.node(first).ty.frame_free()
                        && within.all(|read| source.node(read).ty.frame_free())
                })
            })
        }) == Some(true)
}

fn plain_regions(source: &HirProgram, parents: &[Option<usize>]) -> Vec<bool> {
    let mut plain = vec![true; source.arena.len()];
    for (index, node) in source.arena.iter().enumerate() {
        let nested = match &node.kind {
            ExprKind::Closure { .. } | ExprKind::Match { .. } | ExprKind::Recover { .. } => true,
            ExprKind::Block {
                steps, suspended, ..
            } => *suspended || nested_callables(steps),
            ExprKind::Fallible { steps, .. } => nested_callables(steps),
            _ => false,
        };
        if nested || !plain[index] {
            plain[index] = false;
            if let Some(parent) = parents[index] {
                plain[parent] = false;
            }
        }
    }
    plain
}

fn closure_tail(source: &HirProgram, plain: &[bool], mut origin: ExprId) -> Option<ExprId> {
    loop {
        match &source.node(origin).kind {
            ExprKind::Closure { .. } => return Some(origin),
            ExprKind::Block {
                steps,
                suspended: false,
                tail: Some(tail),
                ..
            } if steps.iter().all(|step| match step {
                Step::Define(def) => def.formals.is_empty() && plain[def.body.0],
                Step::Evaluate { body, .. } => plain[body.0],
            }) =>
            {
                origin = *tail
            }
            _ => return None,
        }
    }
}

fn nested_callables(steps: &[Step]) -> bool {
    steps
        .iter()
        .any(|step| matches!(step, Step::Define(def) if !def.formals.is_empty()))
}
