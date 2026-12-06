//! Lexical authority for ordinary type evidence, independently reconstructed
//! from the checked source tree. A body's own signature remains separate
//! from the evidence retained by its actual enclosing callable activations.
use super::*;
use crate::types::{Class, Scheme};
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TypeEvidenceCapture {
    pub(crate) owner: ExprId,
    pub(crate) variable: u32,
}

struct Scope {
    owner: ExprId,
    variables: Vec<u32>,
    scalar_classes: Vec<(u32, Class)>,
    parent: Option<usize>,
}

#[derive(Clone, Copy)]
enum LocalValueTemplate {
    Value,
    NumericReference,
}

pub(super) struct EvidenceScopes {
    pub(super) parents: Vec<Option<usize>>,
    active: Vec<Option<usize>>,
    introduced: Vec<Option<usize>>,
    scopes: Vec<Scope>,
    local_values: HashMap<ExprId, LocalValueTemplate>,
}

impl EvidenceScopes {
    pub(super) fn derive(source: &HirProgram, bindings: &captura::CapturaBindings) -> Option<Self> {
        let mut parents = vec![None; source.arena.len()];
        let mut binders = vec![None; source.arena.len()];
        let mut bind = |body: ExprId, declared: &Type, scheme: Option<&Scheme>, arity| {
            let slot = binders.get_mut(body.0)?;
            if slot.is_some() {
                return None;
            }
            let scalar_classes = scheme
                .filter(|scheme| scalar_evidence::signature_for(declared, scheme, arity))
                .map_or_else(Vec::new, |scheme| {
                    scheme
                        .constraints
                        .iter()
                        .filter_map(|constraint| {
                            let Type::Var(variable) = constraint.ty else {
                                return None;
                            };
                            Some((variable, constraint.class))
                        })
                        .collect()
                });
            *slot = Some((
                template_variables(declared),
                scheme.map(|scheme| scheme.vars.clone()),
                scalar_classes,
            ));
            Some(())
        };
        let mut value_schemes = HashMap::new();
        let mut local_values = HashMap::new();
        let local_definitions = source.arena.iter().flat_map(|node| {
            let steps = match &node.kind {
                ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } => {
                    steps.as_slice()
                }
                _ => &[],
            };
            steps.iter().filter_map(|step| match step {
                Step::Define(def) => Some(def),
                _ => None,
            })
        });
        let global_definitions = source.groups.iter().flatten().map(|def| (def, true));
        for (def, global) in global_definitions.chain(local_definitions.map(|def| (def, false))) {
            if def.formals.is_empty() {
                let closure = scalar_evidence::closure_block(source, def);
                if !global && startup::initializer_template(source, def) {
                    let kind = if scalar_evidence::numeric_reference_definition(
                        def,
                        source.node(def.body),
                    ) {
                        LocalValueTemplate::NumericReference
                    } else {
                        LocalValueTemplate::Value
                    };
                    local_values.insert(def.body, kind);
                    if let Some(returned) = closure {
                        local_values.insert(returned, LocalValueTemplate::Value);
                    }
                }
                if let Some(factory) = global
                    .then(|| scalar_evidence::closure_factory(source, def))
                    .flatten()
                {
                    value_schemes.insert(factory.returned, &def.scheme);
                    for &argument in factory.arguments {
                        if matches!(source.node(argument).kind, ExprKind::Closure { .. }) {
                            value_schemes.insert(argument, &def.scheme);
                        }
                    }
                } else if let Some(returned) = closure {
                    value_schemes.insert(returned, &def.scheme);
                } else if scalar_evidence::value_definition(source, def) {
                    value_schemes.insert(def.body, &def.scheme);
                }
            } else {
                bind(
                    def.body,
                    &def.scheme.ty,
                    Some(&def.scheme),
                    def.formals.len(),
                )?;
            }
        }
        let mut aliases: HashMap<ExprId, Vec<ExprId>> = HashMap::new();
        let mut absences = Vec::new();
        let ir = ExecutionIr::from_prepared(source);
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            let mut child = |id: ExprId| {
                if id.0 >= index || parents.get_mut(id.0)?.replace(index).is_some() {
                    return None;
                }
                Some(())
            };
            match &node.kind {
                ExprKind::Call(Target::Builtin(CoreOp::Absent), arguments)
                    if arguments.is_empty()
                        && node.ty.find_map(Type::variable_id).is_some()
                        && crate::hir::NativeKernelSite::admit_generic_value_transport(
                            ir, origin,
                        )
                        .is_some() =>
                {
                    absences.push(origin);
                }
                ExprKind::Call(_, children)
                | ExprKind::Tuple(children)
                | ExprKind::Sequence(children) => {
                    for &id in children {
                        child(id)?;
                    }
                }
                ExprKind::Dictionary(entries) => {
                    for &(key, value) in entries {
                        child(key)?;
                        child(value)?;
                    }
                }
                ExprKind::Record(fields) => {
                    for (_, id) in fields {
                        child(*id)?;
                    }
                }
                ExprKind::Cases {
                    branches,
                    otherwise,
                } => {
                    for &(condition, body) in branches {
                        child(condition)?;
                        child(body)?;
                    }
                    child(*otherwise)?;
                }
                ExprKind::Closure { body, formals } => {
                    child(*body)?;
                    bind(
                        *body,
                        &node.ty,
                        value_schemes.get(&ExprId(index)).copied(),
                        formals.len(),
                    )?;
                }
                ExprKind::Pipeline(stages) => {
                    for stage in stages {
                        child(stage.expr)?;
                    }
                }
                ExprKind::Block { steps, tail, .. } | ExprKind::Fallible { steps, tail, .. } => {
                    for step in steps {
                        match step {
                            Step::Define(def) => child(def.body)?,
                            Step::Evaluate { body, .. } => {
                                child(*body)?;
                            }
                        }
                    }
                    if let Some(tail) = tail {
                        child(*tail)?;
                    }
                }
                ExprKind::Raise { payload, .. } => {
                    child(*payload)?;
                }
                ExprKind::Propagate { result, .. } => {
                    child(*result)?;
                }
                ExprKind::Match { value, arms } => {
                    child(*value)?;
                    // A sole wildcard consumes the function value without
                    // publishing or calling it. Keep its evaluation and
                    // charges without requiring an invocation witness.
                    if matches!(arms.as_slice(), [arm]
                        if matches!(arm.pattern.kind, crate::hir::ValuePatternKind::Wildcard))
                        && scalar_evidence::numeric_reference(source.node(*value), |_| true)
                    {
                        local_values.insert(*value, LocalValueTemplate::NumericReference);
                    }
                    for arm in arms {
                        child(arm.body)?;
                    }
                }
                ExprKind::Recover { result, arms } => {
                    child(*result)?;
                    for arm in arms {
                        child(arm.body)?;
                    }
                }
                ExprKind::Load(symbol) if node.ty.find_map(Type::variable_id).is_some() => {
                    if let Some(body) = bindings
                        .immutable_value(*symbol)
                        .filter(|&body| source.node(body).ty == node.ty)
                    {
                        aliases.entry(body).or_default().push(origin);
                    }
                }
                ExprKind::Literal(_) | ExprKind::Load(_) | ExprKind::Reference(_) => {}
            }
        }
        let mut active: Vec<Option<usize>> = vec![None; source.arena.len()];
        let mut introduced: Vec<Option<usize>> = vec![None; source.arena.len()];
        let mut scopes: Vec<Scope> = Vec::new();
        let mut closures = Vec::new();
        for index in (0..source.arena.len()).rev() {
            let parent = parents[index].and_then(|parent| active[parent]);
            let inherited = |variable| {
                let mut current = parent;
                while let Some(scope) = current {
                    let scope = &scopes[scope];
                    if scope.variables.contains(&variable) {
                        return true;
                    }
                    current = scope.parent;
                }
                false
            };
            let binder =
                binders[index]
                    .take()
                    .and_then(|(variables, quantified, scalar_classes)| {
                        let variables = variables
                            .into_iter()
                            .filter(|variable| {
                                !inherited(*variable)
                                    || quantified
                                        .as_ref()
                                        .is_some_and(|own| own.contains(variable))
                            })
                            .collect::<Vec<_>>();
                        (!variables.is_empty()).then_some((variables, scalar_classes))
                    });
            active[index] = match binder {
                Some((variables, scalar_classes)) => {
                    let id = scopes.len();
                    scopes.push(Scope {
                        owner: ExprId(index),
                        variables,
                        scalar_classes,
                        parent,
                    });
                    introduced[index] = Some(id);
                    if let Some(closure) = parents[index].filter(|&parent| {
                        matches!(source.arena[parent].kind,
                            ExprKind::Closure { body, .. } if body.0 == index)
                    }) {
                        closures.push((closure, id));
                    }
                    Some(id)
                }
                None => parent,
            };
        }
        let mut result = Self {
            parents,
            active,
            introduced,
            scopes,
            local_values,
        };
        result.record_value_templates(source, bindings, closures, absences, aliases);
        Some(result)
    }

    fn record_value_templates(
        &mut self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        closures: Vec<(usize, usize)>,
        absences: Vec<ExprId>,
        aliases: HashMap<ExprId, Vec<ExprId>>,
    ) {
        let mut pending = Vec::new();
        for (index, scope) in closures {
            if generic_value_template(&source.arena[index].ty) {
                pending.extend(
                    self.scopes[scope]
                        .variables
                        .iter()
                        .map(|&id| (ExprId(index), id)),
                );
            }
        }
        for origin in absences {
            // Absence carries no value from its element type. The original
            // checked type still travels with this value and its exact aliases.
            pending.extend(
                template_variables(&source.node(origin).ty)
                    .into_iter()
                    .map(|id| (origin, id)),
            );
        }
        let mut retained = HashMap::<ExprId, BTreeSet<u32>>::new();
        while let Some((origin, variable)) = pending.pop() {
            if !retained.entry(origin).or_default().insert(variable) {
                continue;
            }
            if let Some(parent) =
                self.parents[origin.0].filter(|&parent| match &source.arena[parent].kind {
                    ExprKind::Tuple(_)
                    | ExprKind::Record(_)
                    | ExprKind::Sequence(_)
                    | ExprKind::Dictionary(_)
                    | ExprKind::Call(
                        Target::Builtin(CoreOp::Present)
                        | Target::Constructor(_)
                        | Target::Projection(_),
                        _,
                    ) => true,
                    ExprKind::Block {
                        suspended: false,
                        tail: Some(tail),
                        ..
                    } => *tail == origin,
                    ExprKind::Call(Target::Builtin(CoreOp::Apply), args) => {
                        matches!(args.as_slice(), [callee, _] if *callee == origin)
                            && bindings
                                .application_flows(source, origin)
                                .is_some_and(|flows| {
                                    flows
                                        .into_iter()
                                        .flatten()
                                        .all(|flow| flow.bound + 1 < flow.arity)
                                })
                    }
                    _ => false,
                })
            {
                pending.push((ExprId(parent), variable));
            }
            if let Some(aliases) = aliases.get(&origin) {
                pending.extend(aliases.iter().map(|&alias| (alias, variable)));
            }
        }
        for (origin, retained) in retained {
            let ty = &source.node(origin).ty;
            // Check each variable against the enclosing scopes and the
            // producers reached through these value transfers.
            if generic_value_template(ty)
                && template_variables(ty).into_iter().all(|id| {
                    retained.contains(&id)
                        || std::iter::successors(self.active[origin.0], |&i| self.scopes[i].parent)
                            .any(|i| self.scopes[i].variables.contains(&id))
                })
            {
                self.local_values
                    .entry(origin)
                    .or_insert(LocalValueTemplate::Value);
            }
        }
    }

    pub(super) fn local_value(&self, origin: ExprId) -> bool {
        self.local_values.contains_key(&origin)
    }

    pub(super) fn local_numeric_reference(&self, origin: ExprId) -> bool {
        matches!(
            self.local_values.get(&origin),
            Some(LocalValueTemplate::NumericReference)
        )
    }

    /// A reused numeric variable ID gets its authority from its nearest binder.
    pub(super) fn scalar_permits(&self, body: ExprId, variable: u32, required: Class) -> bool {
        let mut current = self.active.get(body.0).copied().flatten();
        while let Some(index) = current {
            let scope = &self.scopes[index];
            if scope.variables.contains(&variable) {
                return scope
                    .scalar_classes
                    .iter()
                    .any(|&(id, class)| id == variable && class.entails(required));
            }
            current = scope.parent;
        }
        false
    }

    pub(super) fn inherited(
        &self,
        body: ExprId,
        callable: bool,
    ) -> Option<Vec<TypeEvidenceCapture>> {
        let mut seen = BTreeSet::new();
        let mut current = *self.active.get(body.0)?;
        if callable {
            if let Some(index) = *self.introduced.get(body.0)? {
                let scope = self.scopes.get(index)?;
                seen.extend(scope.variables.iter().copied());
                current = scope.parent;
            }
        }
        let mut captures = Vec::new();
        while let Some(index) = current {
            let scope = self.scopes.get(index)?;
            for &variable in &scope.variables {
                if seen.insert(variable) {
                    captures.push(TypeEvidenceCapture {
                        owner: scope.owner,
                        variable,
                    });
                }
            }
            current = scope.parent;
        }
        captures.sort_unstable_by_key(|capture| capture.variable);
        Some(captures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_evidence_distinguishes_reused_numeric_ids_in_fresh_lexical_binders() {
        let source = r#"
factory(x:~a):z -> z | num ~a := =>
    local(y:~b):~b := y
    \z -> @ (\unused -> z) (local "inner")
!^ =>
    ! print (@ (factory 7z) 5z)
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let mut raw = prepared.hir().clone();
        let outer = raw.groups[0][0].scheme.vars[0];
        let (inner, inner_body) = raw
            .arena
            .iter()
            .find_map(|node| match &node.kind {
                ExprKind::Block { steps, .. } => steps.iter().find_map(|step| match step {
                    Step::Define(def) if !def.formals.is_empty() => {
                        Some((def.scheme.vars[0], def.body))
                    }
                    _ => None,
                }),
                _ => None,
            })
            .unwrap();
        assert_ne!(outer, inner);
        let replace = |ty: &Type| {
            Type::instantiate_templates(std::slice::from_ref(ty), &[inner], &[Type::Var(outer)])
                .unwrap()
                .pop()
                .unwrap()
        };
        for node in &mut raw.arena {
            node.ty = replace(&node.ty);
            node.callee_type = node.callee_type.as_ref().map(replace);
            if let ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } = &mut node.kind
            {
                for step in steps {
                    if let Step::Define(def) = step {
                        def.scheme.ty = replace(&def.scheme.ty);
                        for variable in &mut def.scheme.vars {
                            if *variable == inner {
                                *variable = outer;
                            }
                        }
                    }
                }
            }
        }
        ExecutionIr::admit(&raw).expect("ordinary quantified IDs are local to their binder");
        let scopes =
            EvidenceScopes::derive(&raw, &captura::CapturaBindings::new(&raw, true)).unwrap();
        assert!(scopes.scalar_permits(raw.groups[0][0].body, outer, Class::Num));
        assert!(!scopes.scalar_permits(inner_body, outer, Class::Num));
        for optimize in [false, true] {
            for backend in [crate::ExecutionBackend::Hir, crate::ExecutionBackend::Vm] {
                let output = backend
                    .during(|| {
                        crate::hir_eval::run_with_options(
                            &raw,
                            crate::RuntimeOptions {
                                optimize,
                                ..Default::default()
                            },
                        )
                    })
                    .unwrap();
                assert_eq!(output.stdout, "5\n");
                assert_eq!(output.status, 0);
            }
        }
    }

    #[test]
    fn inherited_evidence_rederives_exact_binder_ids_and_overlapping_signature_authority() {
        let source =
            include_str!("../../../../tests/fixtures/consummatio/inherited-evidence-closures.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let admit = || lower::actions(ir).expect("checked inherited evidence lowers");
        let image = admit();
        verify::module(ir, &image).unwrap();
        let index = image
            .functions
            .iter()
            .position(|function| {
                function
                    .inherited
                    .iter()
                    .any(|capture| function.variables.contains(&capture.variable))
            })
            .expect("captured outer variable also present in residual signature");
        let original = &image.functions[index];
        let capture = original.inherited[0];
        let foreign = image
            .functions
            .iter()
            .find_map(|function| {
                function
                    .inherited
                    .iter()
                    .copied()
                    .find(|candidate| candidate.owner != capture.owner)
            })
            .expect("different generic factory source binder");
        for alteration in 0..4 {
            let mut changed = admit();
            let inherited = &mut changed.functions[index].inherited;
            match alteration {
                0 => inherited[0].variable = u32::MAX,
                1 => inherited[0].owner = foreign.owner,
                2 => *inherited = Box::new([]),
                3 => inherited[0].owner = ExprId(usize::MAX),
                _ => unreachable!(),
            }
            assert!(
                verify::module(ir, &changed).is_err(),
                "accepted forged inheritance {alteration}"
            );
        }
    }
}
