//! Lexical authority for ordinary type evidence, independently reconstructed
//! from the checked source tree. A body's own signature remains separate
//! from the evidence retained by its actual enclosing callable activations.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TypeEvidenceCapture {
    pub(crate) owner: ExprId,
    pub(crate) variable: u32,
}

struct Scope {
    owner: ExprId,
    variables: Vec<u32>,
    parent: Option<usize>,
}

pub(super) struct EvidenceScopes {
    pub(super) parents: Vec<Option<usize>>,
    active: Vec<Option<usize>>,
    introduced: Vec<Option<usize>>,
    scopes: Vec<Scope>,
}

impl EvidenceScopes {
    pub(super) fn derive(source: &HirProgram) -> Option<Self> {
        let mut parents = vec![None; source.arena.len()];
        let mut binders = vec![None; source.arena.len()];
        let mut bind = |body: ExprId, declared: &Type, quantified: Option<&[u32]>| {
            let slot = binders.get_mut(body.0)?;
            if slot.is_some() {
                return None;
            }
            *slot = Some((
                template_variables(declared),
                quantified.map(<[u32]>::to_vec),
            ));
            Some(())
        };
        for def in source
            .groups
            .iter()
            .flatten()
            .filter(|def| !def.formals.is_empty())
        {
            bind(def.body, &def.scheme.ty, Some(&def.scheme.vars))?;
        }
        for (index, node) in source.arena.iter().enumerate() {
            let mut child = |id: ExprId| {
                if id.0 >= index || parents.get_mut(id.0)?.replace(index).is_some() {
                    return None;
                }
                Some(())
            };
            match &node.kind {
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
                ExprKind::Closure { body, .. } => {
                    child(*body)?;
                    bind(*body, &node.ty, None)?;
                }
                ExprKind::Pipeline(stages) => {
                    for stage in stages {
                        child(stage.expr)?;
                    }
                }
                ExprKind::Block { steps, tail, .. } | ExprKind::Fallible { steps, tail, .. } => {
                    for step in steps {
                        match step {
                            Step::Define(def) => {
                                child(def.body)?;
                                if !def.formals.is_empty() {
                                    bind(def.body, &def.scheme.ty, Some(&def.scheme.vars))?;
                                }
                            }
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
                ExprKind::Literal(_) | ExprKind::Load(_) | ExprKind::Reference(_) => {}
            }
        }
        let mut active: Vec<Option<usize>> = vec![None; source.arena.len()];
        let mut introduced: Vec<Option<usize>> = vec![None; source.arena.len()];
        let mut scopes: Vec<Scope> = Vec::new();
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
            let variables = binders[index].take().map(|(variables, quantified)| {
                variables
                    .into_iter()
                    .filter(|variable| {
                        !inherited(*variable)
                            || quantified
                                .as_ref()
                                .is_some_and(|own| own.contains(variable))
                    })
                    .collect::<Vec<_>>()
            });
            active[index] = match variables.filter(|variables| !variables.is_empty()) {
                Some(variables) => {
                    let id = scopes.len();
                    scopes.push(Scope {
                        owner: ExprId(index),
                        variables,
                        parent,
                    });
                    introduced[index] = Some(id);
                    Some(id)
                }
                None => parent,
            };
        }
        Some(Self {
            parents,
            active,
            introduced,
            scopes,
        })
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
factory(x:~a):z -> z := =>
    local(y:~b):~b := y
    \z -> @ (\unused -> z) (local "inner")
!^ =>
    ! print (@ (factory 7z) 5z)
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let mut raw = prepared.hir().clone();
        let outer = raw.groups[0][0].scheme.vars[0];
        let inner = raw
            .arena
            .iter()
            .find_map(|node| match &node.kind {
                ExprKind::Block { steps, .. } => steps.iter().find_map(|step| match step {
                    Step::Define(def) if !def.formals.is_empty() => Some(def.scheme.vars[0]),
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
