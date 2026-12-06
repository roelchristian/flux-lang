//! Source-scoped constructor representations and capability grants.
use super::*;
use crate::core::operation::ContextCapability;
use crate::types::{Class, ConstructorHead};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ConstructorEvidence {
    pub(crate) owner: ExprId,
    pub(crate) head: u32,
    pub(crate) capabilities: ConstructorCapabilities,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ConstructorCapabilities(u8);

impl ConstructorCapabilities {
    pub(super) fn insert(&mut self, capability: ContextCapability) {
        self.0 |= 1 << capability as u8;
    }

    pub(crate) fn iter(self) -> impl Iterator<Item = ContextCapability> {
        [
            ContextCapability::Functor,
            ContextCapability::Applicative,
            ContextCapability::Monad,
            ContextCapability::Foldable,
            ContextCapability::Traversable,
            ContextCapability::TraversalEffect,
        ]
        .into_iter()
        .filter(move |capability| self.0 & (1 << *capability as u8) != 0)
    }
}

impl ConstructorEvidence {
    pub(super) fn entails(self, required: Class) -> bool {
        required
            .contextual()
            .is_some_and(|required| self.capabilities.iter().any(|have| have.entails(required)))
    }
}

pub(super) fn heads(ty: &Type) -> Vec<u32> {
    let mut heads = BTreeSet::new();
    ty.visit(|part| {
        if let Some(head) = part.constructor_variable_id() {
            heads.insert(head);
        }
    });
    heads.into_iter().collect()
}

pub(super) fn definition(def: &Definition) -> Option<Vec<ConstructorEvidence>> {
    let heads = heads(&def.scheme.ty);
    let mut granted: BTreeMap<u32, ConstructorCapabilities> = BTreeMap::new();
    for constraint in &def.scheme.constraints {
        let capability = constraint.class.contextual()?;
        let Type::ApplyCtor(head, payload) = &constraint.ty else {
            return None;
        };
        if **payload != Type::Prim(Prim::Unit)
            || !def.scheme.vars.contains(head)
            || !heads.contains(head)
        {
            return None;
        }
        granted.entry(*head).or_default().insert(capability);
    }
    Some(
        heads
            .into_iter()
            .filter(|head| def.scheme.vars.contains(head))
            .map(|head| ConstructorEvidence {
                owner: def.body,
                head,
                capabilities: granted.get(&head).copied().unwrap_or_default(),
            })
            .collect(),
    )
}

struct Scope {
    own: Vec<ConstructorEvidence>,
    parent: Option<usize>,
}

pub(super) struct ConstructorScopes {
    active: Vec<Option<usize>>,
    introduced: Vec<Option<usize>>,
    scopes: Vec<Scope>,
}

impl ConstructorScopes {
    pub(super) fn derive(
        source: &HirProgram,
        parents: &[Option<usize>],
        strict: bool,
    ) -> Option<Self> {
        let mut binders = vec![None; source.arena.len()];
        let mut include = |def: &Definition| {
            if def.formals.is_empty() || strict && scalar_evidence::definition(def) {
                return Some(());
            }
            let own = definition(def)?;
            if !own.is_empty() {
                *binders.get_mut(def.body.0)? = Some(own);
            }
            Some(())
        };
        for def in source.groups.iter().flatten() {
            include(def)?;
        }
        for node in &source.arena {
            if let ExprKind::Block { steps, .. } | ExprKind::Fallible { steps, .. } = &node.kind {
                for step in steps {
                    if let Step::Define(def) = step {
                        include(def)?;
                    }
                }
            }
        }
        let mut active: Vec<Option<usize>> = vec![None; source.arena.len()];
        let mut introduced = vec![None; source.arena.len()];
        let mut scopes = Vec::new();
        for at in (0..source.arena.len()).rev() {
            let parent = parents.get(at).copied()?.and_then(|parent| active[parent]);
            active[at] = match binders[at].take() {
                Some(own) => {
                    let index = scopes.len();
                    scopes.push(Scope { own, parent });
                    introduced[at] = Some(index);
                    Some(index)
                }
                None => parent,
            };
        }
        Some(Self {
            active,
            introduced,
            scopes,
        })
    }

    pub(super) fn authority(
        &self,
        body: ExprId,
        callable: bool,
    ) -> Option<(Vec<ConstructorEvidence>, Vec<ConstructorEvidence>)> {
        let mut current = *self.active.get(body.0)?;
        let mut own = Vec::new();
        let mut seen = BTreeSet::new();
        if callable {
            if let Some(index) = *self.introduced.get(body.0)? {
                let scope = self.scopes.get(index)?;
                own = scope.own.clone();
                seen.extend(own.iter().map(|entry| entry.head));
                current = scope.parent;
            }
        }
        let mut inherited = Vec::new();
        while let Some(index) = current {
            let scope = self.scopes.get(index)?;
            for &entry in &scope.own {
                if seen.insert(entry.head) {
                    inherited.push(entry);
                }
            }
            current = scope.parent;
        }
        inherited.sort_unstable_by_key(|entry| entry.head);
        Some((own, inherited))
    }
}

/// The pool may describe a symbolic slot. Every owner and use must still
/// prove each head against its independently derived source authority.
pub(super) fn carrier_template(ty: &Type) -> bool {
    if !crate::types::admissible_owned_type(ty) {
        return false;
    }
    let heads = heads(ty);
    if heads.is_empty()
        || ty
            .find_map(|part| {
                matches!(part, Type::Record(crate::types::Row { tail: Some(_), .. })).then_some(())
            })
            .is_some()
    {
        return false;
    }
    let mut variables = template_variables(ty);
    if variables.iter().any(|variable| heads.contains(variable)) {
        return false;
    }
    let mut values = vec![Type::Prim(Prim::Unit); variables.len()];
    variables.extend(heads);
    values.extend(
        (values.len()..variables.len()).map(|_| Type::Constructor(Box::new(ConstructorHead::Seq))),
    );
    Type::instantiate_templates(std::slice::from_ref(ty), &variables, &values)
        .is_some_and(|closed| vm_whole_type(&closed[0], true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nominal_constructor_slot_and_applied_payload_share_one_witness() {
        let syntax = crate::parser::parse(
            "box[~m/1, ~a] ::\n    value : ~m[~a]\nwrap(x:~m[~a]):box[~m, ~a] := box { value := x }\nsaved := wrap [1z]",
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let definition = source
            .groups
            .iter()
            .flatten()
            .find(|definition| !definition.formals.is_empty())
            .unwrap();
        let mut instance = source
            .arena
            .iter()
            .find(|node| {
                matches!(node.kind, ExprKind::Call(Target::Symbol(symbol), _)
                if symbol == definition.symbol)
            })
            .and_then(|node| node.callee_type.clone())
            .unwrap();
        let matches =
            |instance: &Type| signature_instance_in(Some(source), &definition.scheme.ty, instance);
        assert!(matches(&instance));
        let Type::Fun(_, output) = &mut instance else {
            panic!("checked arrow");
        };
        assert!(vm_whole_type(output, true));
        let Type::Applied(_, arguments) = output.as_mut() else {
            panic!("checked nominal wrapper");
        };
        assert!(!vm_whole_type(&arguments[0], true));
        arguments[0] = Type::Constructor(Box::new(ConstructorHead::Optional));
        assert!(!matches(&instance));
    }

    #[test]
    fn constructor_map_distinguishes_equal_numeric_heads_in_independent_lexical_binders() {
        let source = r#"
inc(x:z):z := + x 1z
outer(seed:~m[z]):n | functor ~m := =>
    local(x:~f[z]):~f[z] | functor ~f := @: &inc x
    after := local [1z 2z]
    ignored := @: &inc seed
    # after
!^ =>
    ! print (outer (?1 4z))
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let mut raw = prepared.hir().clone();
        let outer = raw
            .groups
            .iter()
            .flatten()
            .find(|def| !def.scheme.constraints.is_empty())
            .unwrap()
            .scheme
            .vars[0];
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
            Type::instantiate_templates(
                std::slice::from_ref(ty),
                &[inner],
                &[Type::Constructor(Box::new(ConstructorHead::Var(outer)))],
            )
            .unwrap()
            .pop()
            .unwrap()
        };
        for node in &mut raw.arena {
            node.ty = replace(&node.ty);
            node.callee_type = node.callee_type.as_ref().map(replace);
            if let ExprKind::Call(Target::Contextual(_, head), _) = &mut node.kind {
                if *head == inner {
                    *head = outer;
                }
            }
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
                        for constraint in &mut def.scheme.constraints {
                            constraint.ty = replace(&constraint.ty);
                        }
                    }
                }
            }
        }
        ExecutionIr::admit(&raw).expect("source constructor binders retain their own identity");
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
                assert_eq!(output.stdout, "2\n");
            }
        }
    }

    #[test]
    fn constructor_map_signature_instances_preserve_head_payload_and_fixed_error_substitutions() {
        let a = Type::Var(1);
        let b = Type::Var(2);
        let arrow = |a, b| Type::Fun(Box::new(a), Box::new(b));
        let apply = |a| Type::ApplyCtor(3, Box::new(a));
        let template = arrow(arrow(a.clone(), b.clone()), arrow(apply(a), apply(b)));
        let z = Type::Prim(Prim::Z);
        let string = Type::Prim(Prim::S);
        let boolean = Type::Prim(Prim::B);
        let signature =
            |input, output| arrow(arrow(z.clone(), string.clone()), arrow(input, output));
        let optional = |ty| Type::Optional(Box::new(ty));
        let sequence = |ty| Type::Seq(Box::new(ty));
        let result = |ty, error| Type::Result(Box::new(ty), Box::new(error));
        assert!(signature_instance(
            &template,
            &signature(optional(z.clone()), optional(string.clone()))
        ));
        assert!(!signature_instance(
            &template,
            &signature(sequence(z.clone()), optional(string.clone()))
        ));
        assert!(!signature_instance(
            &template,
            &signature(optional(string.clone()), optional(string.clone()))
        ));
        assert!(signature_instance(
            &template,
            &signature(
                result(z.clone(), boolean.clone()),
                result(string.clone(), boolean.clone())
            )
        ));
        assert!(!signature_instance(
            &template,
            &signature(
                result(z.clone(), boolean),
                result(string.clone(), z.clone())
            )
        ));
        let action = |ty| Type::Action(Box::new(ty));
        assert!(signature_instance(
            &template,
            &signature(action(z.clone()), action(string.clone()))
        ));
        assert!(!signature_instance(
            &template,
            &signature(action(z.clone()), Type::Optional(Box::new(string.clone())))
        ));
        assert!(!signature_instance(
            &template,
            &signature(
                Type::ApplyCtor(7, Box::new(z.clone())),
                Type::ApplyCtor(8, Box::new(string.clone()))
            )
        ));
    }

    #[test]
    fn constructor_map_rejects_forged_source_head_class_owner_and_descriptor() {
        let source = include_str!("../../../../tests/fixtures/consummatio/constructor-map.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::actions(ir).expect("source-scoped Functor image");
        verify::module(ir, &image).unwrap();
        let index = image
            .functions
            .iter()
            .position(|function| !function.constructors.is_empty())
            .unwrap();
        let original = image.functions[index].constructors[0];
        let foreign = image
            .functions
            .iter()
            .flat_map(|function| &function.constructors)
            .find(|entry| entry.owner != original.owner)
            .copied()
            .unwrap();
        for alteration in 0..6 {
            let mut changed = lower::actions(ir).unwrap();
            let function = &mut changed.functions[index];
            match alteration {
                0 => function.constructors[0].head = u32::MAX,
                1 => function.constructors[0].owner = foreign.owner,
                2 => function.constructors[0]
                    .capabilities
                    .insert(ContextCapability::Applicative),
                3 => function.constructors = Box::new([]),
                4 => function.constructor_variables = Box::new([]),
                5 => function.constructors[0] = foreign,
                _ => unreachable!(),
            }
            assert!(
                verify::module(ir, &changed).is_err(),
                "accepted constructor authority forgery {alteration}"
            );
        }
        let at = image
            .sites
            .iter()
            .position(|site| matches!(site.callee, Callee::Map(MapSite { head: Some(_), .. })))
            .unwrap();
        let Callee::Map(original) = image.sites[at].callee else {
            unreachable!()
        };
        for head in [None, Some(u32::MAX), Some(foreign.head)] {
            let mut changed = lower::actions(ir).unwrap();
            changed.sites[at].callee = Callee::Map(MapSite { head, ..original });
            assert!(verify::module(ir, &changed).is_err());
        }
        let mut raw = prepared.hir().clone();
        let ExprKind::Call(target, _) = &mut raw.arena[original.origin.0].kind else {
            unreachable!()
        };
        *target = Target::Contextual(CoreOp::Map, u32::MAX);
        assert!(MapSite::admit(&raw, original.origin).is_none());
        let mut raw = prepared.hir().clone();
        let def = raw
            .groups
            .iter_mut()
            .flatten()
            .find(|def| {
                def.body
                    == image.functions[index]
                        .origin
                        .definition(ir.program())
                        .unwrap()
                        .body
            })
            .unwrap();
        def.scheme.constraints[0].class = Class::Foldable;
        let grants = definition(def).expect("Foldable is a structural capability");
        assert!(grants.iter().any(|entry| entry.entails(Class::Foldable)));
        assert!(grants.iter().all(|entry| !entry.entails(Class::Functor)));
        assert!(ExecutionIr::admit(&raw).is_err());
    }
}
