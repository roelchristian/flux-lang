//! Finite structural capability summaries. A nominal application contributes
//! only the argument positions which its stored representation actually uses.
use super::{checked_nominal_payload, Class, Constraint, ConstructorHead, NominalId, Row, Type};
use crate::core::operation::{ContextCapability, ContextMethod};
use std::collections::{BTreeMap, BTreeSet};

/// Each constructor has its own formal variable IDs; positions (not IDs)
/// correspond between constructors of a generic sum.
pub(crate) struct CapabilityMember {
    pub params: Vec<u32>,
    pub parts: Vec<(String, Type)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Summary {
    arity: usize,
    eq: ResultSet,
    hash: ResultSet,
}

#[derive(Clone, Default, Debug)]
pub(crate) struct Capabilities(
    BTreeMap<NominalId, Summary>,
    BTreeMap<NominalId, BTreeSet<ContextMethod>>,
    BTreeMap<NominalId, usize>,
    BTreeMap<(NominalId, ContextMethod), MethodRequirements>,
    BTreeSet<NominalId>,
);

pub(crate) type MethodRequirements = BTreeSet<(usize, Class)>;
pub(crate) type ContextRequirements = BTreeMap<(NominalId, ContextMethod), MethodRequirements>;

type ResultSet = Result<BTreeSet<usize>, String>;

impl Capabilities {
    pub(crate) fn register_ordered_effects(&mut self, owners: impl IntoIterator<Item = NominalId>) {
        self.4.extend(owners);
    }

    pub(crate) fn register_context_methods(
        &mut self,
        methods: impl IntoIterator<Item = (NominalId, ContextMethod)>,
    ) {
        for (owner, method) in methods {
            self.1.entry(owner).or_default().insert(method);
        }
    }

    pub(crate) fn register_nominal_payloads(
        &mut self,
        positions: impl IntoIterator<Item = (NominalId, usize)>,
    ) {
        self.2.extend(positions);
    }

    pub(crate) fn payload_position(&self, owner: &NominalId) -> Option<usize> {
        self.2.get(owner).copied()
    }

    fn capability_roles(required: ContextCapability) -> Option<&'static [ContextMethod]> {
        use ContextCapability::*;
        use ContextMethod::*;
        Some(match required {
            Functor => &[Map],
            Applicative => &[Map, Pure, Apply],
            Monad => &[Map, Pure, Apply, Bind],
            Foldable => &[Fold],
            Traversable => &[Map, Fold, Traverse],
            TraversalEffect => return None,
        })
    }

    fn supports_roles(&self, owner: &NominalId, roles: &[ContextMethod]) -> bool {
        self.1
            .get(owner)
            .is_some_and(|registered| roles.iter().all(|role| registered.contains(role)))
    }

    pub(crate) fn register_context_requirements(
        &mut self,
        owner: NominalId,
        role: ContextMethod,
        requirements: MethodRequirements,
    ) {
        if !requirements.is_empty() {
            self.3.insert((owner, role), requirements);
        }
    }

    pub(crate) fn context_requirements(
        &self,
        owner: &NominalId,
        role: ContextMethod,
    ) -> Option<&MethodRequirements> {
        self.3.get(&(owner.clone(), role))
    }

    pub(crate) fn nominal_role_obligations(
        &self,
        owner: &NominalId,
        role: ContextMethod,
        args: &[Type],
        out: &mut Vec<Constraint>,
    ) -> Result<(), String> {
        self.nominal_obligations(owner, &[role], args, out)
    }

    fn role_premises<'a>(
        &self,
        owner: &NominalId,
        roles: &[ContextMethod],
        argument: impl Fn(usize) -> Option<&'a Type>,
    ) -> Result<Vec<(&'a ConstructorHead, Class)>, String> {
        let mut premises = Vec::new();
        for &role in roles {
            if let Some(requirements) = self.3.get(&(owner.clone(), role)) {
                for &(slot, class) in requirements {
                    let Some(Type::Constructor(head)) = argument(slot) else {
                        return Err(format!(
                            "invalid fixed constructor argument for {}",
                            owner.name
                        ));
                    };
                    premises.push((head.as_ref(), class));
                }
            }
        }
        Ok(premises)
    }

    fn nominal_obligations(
        &self,
        owner: &NominalId,
        roles: &[ContextMethod],
        args: &[Type],
        out: &mut Vec<Constraint>,
    ) -> Result<(), String> {
        use crate::core::operation::ContextKind;
        if !self.supports_roles(owner, roles) {
            return Err(format!(
                "{} lacks the required contextual methods",
                owner.name
            ));
        }
        // Iterative proof traversal. Concrete premises descend only into
        // checked fixed arguments; abstract heads become lexical assumptions.
        const MAX_EVIDENCE_DEPTH: usize = 128;
        const MAX_EVIDENCE_WORK: usize = 16_384;
        enum Step<'a> {
            Enter(&'a ConstructorHead, Class, usize),
            Exit(&'a ConstructorHead, Class),
        }
        let mut todo = self
            .role_premises(owner, roles, |slot| args.get(slot))?
            .into_iter()
            .rev()
            .map(|(head, class)| Step::Enter(head, class, 0))
            .collect::<Vec<_>>();
        let mut active = BTreeSet::new();
        let mut complete = BTreeSet::new();
        let mut work = 0;
        while let Some(step) = todo.pop() {
            work += 1;
            if work > MAX_EVIDENCE_WORK {
                return Err("contextual evidence work limit exceeded".into());
            }
            let (head, class, depth) = match step {
                Step::Enter(head, class, depth) => (head, class, depth),
                Step::Exit(head, class) => {
                    active.remove(&(head, class));
                    complete.insert((head, class));
                    continue;
                }
            };
            if depth > MAX_EVIDENCE_DEPTH {
                return Err("contextual evidence depth limit exceeded".into());
            }
            if complete.contains(&(head, class)) {
                continue;
            }
            if !active.insert((head, class)) {
                return Err("cyclic contextual constructor evidence".into());
            }
            todo.push(Step::Exit(head, class));
            let required = class.contextual().expect("validated contextual premise");
            let unavailable = || format!("fixed constructor {head:?} does not satisfy {class}");
            let native = match head {
                ConstructorHead::Var(id) => {
                    out.push(Constraint {
                        class,
                        ty: Class::constructor_obligation(*id),
                    });
                    continue;
                }
                ConstructorHead::Named(owner) => {
                    if required == ContextCapability::TraversalEffect && self.4.contains(owner) {
                        continue;
                    }
                    let roles = Self::capability_roles(required).ok_or_else(unavailable)?;
                    if !self.supports_roles(owner, roles)
                        || self.payload_position(owner) != Some(0)
                        || !self.role_premises(owner, roles, |_| None)?.is_empty()
                    {
                        return Err(unavailable());
                    }
                    continue;
                }
                ConstructorHead::NamedFixed(head) => {
                    let roles = Self::capability_roles(required).ok_or_else(unavailable)?;
                    if self.payload_position(&head.owner) != Some(head.position)
                        || head.position > head.fixed.len()
                        || !self.supports_roles(&head.owner, roles)
                    {
                        return Err(unavailable());
                    }
                    let premises = self.role_premises(&head.owner, roles, |slot| {
                        (slot != head.position)
                            .then(|| head.fixed.get(slot - usize::from(slot > head.position)))
                            .flatten()
                    })?;
                    todo.extend(
                        premises
                            .into_iter()
                            .rev()
                            .map(|(child, need)| Step::Enter(child, need, depth + 1)),
                    );
                    continue;
                }
                ConstructorHead::Optional => ContextKind::Optional,
                ConstructorHead::Seq => ContextKind::Sequence,
                ConstructorHead::Action => ContextKind::Action,
                ConstructorHead::Result(_) => ContextKind::Result,
                ConstructorHead::ActRes(_) => ContextKind::ActRes,
                ConstructorHead::ActOpt => ContextKind::ActOpt,
            };
            if !native.supports(required) {
                return Err(unavailable());
            }
        }
        Ok(())
    }

    /// A monotone finite fixed point: every successful update adds a required
    /// formal, or changes the result to permanently unavailable. This also
    /// handles swapped and nested type arguments without unfolding recursive
    /// nominal types. A phantom argument is never visited.
    pub(crate) fn extend(&mut self, group: BTreeMap<NominalId, Vec<CapabilityMember>>) {
        let mut dependants: BTreeMap<NominalId, BTreeSet<NominalId>> = BTreeMap::new();
        for (id, members) in &group {
            self.0.insert(
                id.clone(),
                Summary {
                    arity: members.first().map_or(0, |m| m.params.len()),
                    eq: Ok(BTreeSet::new()),
                    hash: Ok(BTreeSet::new()),
                },
            );
            for member in members {
                for (_, ty) in &member.parts {
                    ty.visit(|t| {
                        if let Type::Nominal(n) | Type::Applied(n, _) = t {
                            if group.contains_key(n) {
                                dependants.entry(n.clone()).or_default().insert(id.clone());
                            }
                        }
                    });
                }
            }
        }
        for class in [Class::Eq, Class::Hash] {
            let mut todo: BTreeSet<_> = group.keys().cloned().collect();
            while let Some(id) = todo.pop_first() {
                let prior = &self.0[&id];
                let prior = if class == Class::Eq {
                    &prior.eq
                } else {
                    &prior.hash
                };
                if prior.is_err() {
                    continue;
                }
                let next = self.member_obligations(&group[&id], class);
                if *prior != next {
                    let entry = self.0.get_mut(&id).expect("registered summary");
                    if class == Class::Eq {
                        entry.eq = next
                    } else {
                        entry.hash = next
                    }
                    if let Some(d) = dependants.get(&id) {
                        todo.extend(d.iter().cloned());
                    }
                }
            }
        }
    }

    fn member_obligations(&self, members: &[CapabilityMember], class: Class) -> ResultSet {
        let mut required = BTreeSet::new();
        let arity = members.first().map_or(0, |m| m.params.len());
        for member in members {
            if member.params.len() != arity {
                return Err("inconsistent constructor type parameter count".into());
            }
            for (label, ty) in &member.parts {
                let mut obligations = vec![];
                // Keep negative summaries finite too (no diagnostic string
                // expansion through an entire chain of referenced schemas).
                if self.obligations(class, ty, &mut obligations).is_err() {
                    return Err(format!("{label}: {ty} does not satisfy {class}"));
                }
                for obligation in obligations {
                    let Type::Var(v) = obligation.ty else {
                        return Err(format!(
                            "{label}: open row capability is not a type parameter"
                        ));
                    };
                    let i = member
                        .params
                        .iter()
                        .position(|&p| p == v)
                        .ok_or_else(|| format!("{label}: undeclared capability parameter"))?;
                    required.insert(i);
                }
            }
        }
        Ok(required)
    }
    pub(crate) fn obligations(
        &self,
        class: Class,
        ty: &Type,
        out: &mut Vec<Constraint>,
    ) -> Result<(), String> {
        use Class::*;
        use Type::*;
        let fail = || Err(format!("{ty} does not satisfy {class}"));
        if let Some(required) = class.contextual() {
            use crate::core::operation::ContextKind;
            let marker = Type::Prim(crate::types::Prim::Unit);
            match ty {
                ApplyCtor(_, payload) if **payload == marker => out.push(Constraint {
                    class,
                    ty: ty.clone(),
                }),
                Applied(owner, args)
                    if class == TraversalEffect
                        && args.as_slice() == [marker.clone()]
                        && self.4.contains(owner) => {}
                Applied(owner, args)
                    if self
                        .payload_position(owner)
                        .and_then(|position| args.get(position))
                        == Some(&marker)
                        && Self::capability_roles(required)
                            .is_some_and(|roles| self.supports_roles(owner, roles)) =>
                {
                    self.nominal_obligations(
                        owner,
                        Self::capability_roles(required).expect("supported roles"),
                        args,
                        out,
                    )?;
                }
                _ if ContextKind::outer(ty)
                    .filter(|kind| kind.supports(required))
                    .and_then(|kind| kind.parts(ty))
                    .is_some_and(|(payload, _)| *payload == marker) => {}
                _ => return fail(),
            }
            return Ok(());
        }
        match ty {
            Var(_) => out.push(Constraint {
                class,
                ty: ty.clone(),
            }),
            Prim(
                crate::types::Prim::N
                | crate::types::Prim::Z
                | crate::types::Prim::D
                | crate::types::Prim::Q,
            ) if class == Exact => {}
            _ if class == Exact => return fail(),
            // Complex values have equality, but not ordering, hashing, or
            // the real/exact Num contract that statistics and Mathesis use.
            Prim(crate::types::Prim::Cx) if class == Eq => {}
            Prim(crate::types::Prim::Cx) => return fail(),
            Prim(p) if class == Ord => {
                if !matches!(
                    p,
                    crate::types::Prim::N
                        | crate::types::Prim::Z
                        | crate::types::Prim::Q
                        | crate::types::Prim::D
                        | crate::types::Prim::R
                        | crate::types::Prim::S
                        | crate::types::Prim::C
                ) {
                    return fail();
                }
            }
            Prim(p)
                if class != Num
                    || matches!(
                        p,
                        crate::types::Prim::N
                            | crate::types::Prim::Z
                            | crate::types::Prim::Q
                            | crate::types::Prim::D
                            | crate::types::Prim::R
                    ) => {}
            Prim(_) => return fail(),
            _ if matches!(class, Num | Ord) => return fail(),
            Optional(x) => self.obligations(class, x, out)?,
            Result(ok, err) if class == Eq => {
                self.obligations(class, ok, out)?;
                self.obligations(class, err, out)?;
            }
            Tuple(xs) => {
                for x in xs {
                    self.obligations(class, x, out)?;
                }
            }
            t if class == Eq && t.array_element().is_some() => {
                self.obligations(class, t.array_element().unwrap(), out)?;
            }
            Seq(x) if class == Eq => self.obligations(class, x, out)?,
            Table(x) if class == Eq => self.obligations(class, x, out)?,
            Dict(k, v) if class == Eq => {
                self.obligations(class, k, out)?;
                self.obligations(class, v, out)?;
            }
            Record(row) => {
                for (_, t) in &row.fields {
                    self.obligations(class, t, out)?;
                }
                if let Some(id) = row.tail {
                    out.push(Constraint {
                        class,
                        ty: Record(Row {
                            fields: vec![],
                            tail: Some(id),
                        }),
                    });
                }
            }
            Nominal(owner) | Applied(owner, _) => {
                let Some((_, args)) = ty.nominal_parts() else {
                    return fail();
                };
                let Some(caps) = self.0.get(owner) else {
                    return fail();
                };
                if args.len() != caps.arity {
                    return fail();
                }
                let summary = if class == Eq { &caps.eq } else { &caps.hash };
                match summary {
                    Ok(indices) => {
                        for &i in indices {
                            self.obligations(class, &args[i], out)?;
                        }
                    }
                    Err(member) => return Err(format!("{ty} does not satisfy {class}: {member}")),
                }
            }
            _ => return fail(),
        }
        Ok(())
    }
}

/// Check the exact method template before any use can choose concrete fixed
/// parameters. Fixed variables are independent of all of the payloads.
pub(crate) fn valid_nominal_context_scheme(
    owner: &NominalId,
    arity: usize,
    position: usize,
    constructor_positions: Option<&BTreeSet<usize>>,
    role: ContextMethod,
    scheme: &super::Scheme,
) -> bool {
    use super::nominal_traversal::PayloadSlot;
    use Type::*;
    if constructor_positions.is_some_and(|slots| slots.contains(&position)) {
        return false;
    }
    let slot = PayloadSlot {
        arity,
        index: position,
    };
    if nominal_context_requirements(position, constructor_positions, role, scheme).is_none() {
        return false;
    }
    match role {
        ContextMethod::Fold => return slot.accepts_fold(owner, constructor_positions, scheme),
        ContextMethod::Traverse => {
            return slot.accepts_traverse(
                owner,
                constructor_positions,
                scheme,
                Class::TraversalEffect,
            )
        }
        _ => {}
    }
    if !scheme.row_lacks.is_empty() {
        return false;
    }
    let Fun(first, rest) = &scheme.ty else {
        return false;
    };
    let (second, output) = if role == ContextMethod::Pure {
        (None, rest.as_ref())
    } else if let Fun(second, output) = rest.as_ref() {
        (Some(second.as_ref()), output.as_ref())
    } else {
        return false;
    };
    let Applied(result_owner, result_args) = output else {
        return false;
    };
    let Some(Var(result)) = result_args.get(position) else {
        return false;
    };
    if result_owner != owner || result_args.len() != arity {
        return false;
    }
    let mut variables = BTreeSet::from([*result]);
    if !result_args.iter().enumerate().all(|(index, arg)| {
        if index == position {
            return true;
        }
        if constructor_positions.is_some_and(|slots| slots.contains(&index)) {
            return matches!(arg, Constructor(head) if matches!(
                head.as_ref(), super::ConstructorHead::Var(v) if variables.insert(*v)
            ));
        }
        matches!(arg, Var(v) if variables.insert(*v))
    }) {
        return false;
    }
    let valid = if role == ContextMethod::Pure {
        *first.as_ref() == Var(*result)
    } else {
        let Some(Var(input)) = second.and_then(|ty| {
            checked_nominal_payload(ty, owner, position, result_args, PartialEq::eq)
        }) else {
            return false;
        };
        if !variables.insert(*input) {
            return false;
        }
        let is_mapper = |ty: &Type| {
            matches!(ty, Fun(from, to)
            if **from == Var(*input) && **to == Var(*result))
        };
        match role {
            ContextMethod::Pure | ContextMethod::Fold | ContextMethod::Traverse => {
                unreachable!("validated structural and pure methods above")
            }
            ContextMethod::Map => is_mapper(first),
            ContextMethod::Apply => {
                checked_nominal_payload(first, owner, position, result_args, PartialEq::eq)
                    .is_some_and(is_mapper)
            }
            ContextMethod::Bind => matches!(first.as_ref(), Fun(from, to)
                if **from == Var(*input) && to.as_ref() == output),
        }
    };
    valid
        && scheme.vars.len() == variables.len()
        && scheme.vars.iter().copied().collect::<BTreeSet<_>>() == variables
}

/// Project checked qualifiers onto positions of kinded fixed parameters.
pub(crate) fn nominal_context_requirements(
    payload: usize,
    constructor_positions: Option<&BTreeSet<usize>>,
    role: ContextMethod,
    scheme: &super::Scheme,
) -> Option<MethodRequirements> {
    use Type::*;
    let Fun(_, rest) = &scheme.ty else {
        return None;
    };
    let mut effect = None;
    let owner_type = match role {
        ContextMethod::Pure => rest.as_ref(),
        ContextMethod::Fold => {
            let Fun(_, rest) = rest.as_ref() else {
                return None;
            };
            let Fun(source, _) = rest.as_ref() else {
                return None;
            };
            source.as_ref()
        }
        ContextMethod::Traverse => {
            let Fun(source, output) = rest.as_ref() else {
                return None;
            };
            let ApplyCtor(head, _) = output.as_ref() else {
                return None;
            };
            effect = Some(*head);
            source.as_ref()
        }
        _ => {
            let Fun(_, output) = rest.as_ref() else {
                return None;
            };
            output.as_ref()
        }
    };
    let Applied(_, fixed) = owner_type else {
        return None;
    };
    let mut requirements = MethodRequirements::new();
    let mut effect_seen = false;
    for requirement in &scheme.constraints {
        let ApplyCtor(id, unit) = &requirement.ty else {
            return None;
        };
        if **unit != Prim(super::Prim::Unit) || requirement.class.contextual().is_none() {
            return None;
        }
        if effect == Some(*id) {
            if requirement.class == Class::TraversalEffect {
                effect_seen = true;
                continue;
            }
            // The independent effect may use requirements implied by its
            // checked ordered-traversal contract, but no stronger ones.
            if !Class::TraversalEffect.entails(requirement.class) {
                return None;
            }
            continue;
        }
        let slot = constructor_positions?.iter().copied().find(|&slot| {
            slot != payload
                && matches!(fixed.get(slot),
                Some(Constructor(head)) if **head == ConstructorHead::Var(*id))
        })?;
        requirements.insert((slot, requirement.class));
    }
    if effect.is_some() && !effect_seen {
        return None;
    }
    Some(minimal_requirements(requirements))
}

pub(crate) fn minimal_requirements(requirements: MethodRequirements) -> MethodRequirements {
    requirements
        .iter()
        .copied()
        .filter(|&(slot, class)| {
            !requirements
                .range((slot, Class::Functor)..=(slot, Class::TraversalEffect))
                .any(|&(_, other)| class != other && other.entails(class))
        })
        .collect()
}

#[cfg(test)]
mod context_proof_tests {
    use super::*;
    use crate::types::{FixedNominalHead, InferCtx, Prim};

    fn owner() -> NominalId {
        NominalId {
            id: 8,
            name: "wrapper".into(),
        }
    }

    fn kind(head: ConstructorHead) -> Type {
        Type::Constructor(Box::new(head))
    }

    #[test]
    fn contextual_proof_bounds_depth_without_rejecting_repeated_owners() {
        let owner = owner();
        let mut caps = Capabilities::default();
        caps.register_context_methods([(owner.clone(), ContextMethod::Map)]);
        caps.register_nominal_payloads([(owner.clone(), 1)]);
        caps.register_context_requirements(
            owner.clone(),
            ContextMethod::Map,
            [(0, Class::Functor)].into(),
        );
        let mut head = ConstructorHead::Optional;
        for _ in 0..16 {
            head = ConstructorHead::NamedFixed(Box::new(FixedNominalHead {
                owner: owner.clone(),
                position: 1,
                fixed: vec![kind(head)],
            }));
        }
        let mut out = Vec::new();
        let args = [kind(head.clone()), Type::Prim(Prim::Unit)];
        caps.nominal_role_obligations(&owner, ContextMethod::Map, &args, &mut out)
            .unwrap();
        assert!(out.is_empty());
        for _ in 16..130 {
            head = ConstructorHead::NamedFixed(Box::new(FixedNominalHead {
                owner: owner.clone(),
                position: 1,
                fixed: vec![kind(head)],
            }));
        }
        let args = [kind(head), Type::Prim(Prim::Unit)];
        assert!(caps
            .nominal_role_obligations(&owner, ContextMethod::Map, &args, &mut out)
            .unwrap_err()
            .contains("depth limit"));
    }

    #[test]
    fn contextual_proof_bounds_work_and_type_admission_rejects_recursive_aliases() {
        let owner = owner();
        let mut caps = Capabilities::default();
        caps.register_context_methods([(owner.clone(), ContextMethod::Map)]);
        caps.register_nominal_payloads([(owner.clone(), 16_385)]);
        caps.register_context_requirements(
            owner.clone(),
            ContextMethod::Map,
            (0..16_385).map(|i| (i, Class::Functor)).collect(),
        );
        let mut args = vec![kind(ConstructorHead::Optional); 16_385];
        args.push(Type::Prim(Prim::Unit));
        assert!(caps
            .nominal_role_obligations(&owner, ContextMethod::Map, &args, &mut Vec::new())
            .unwrap_err()
            .contains("work limit"));

        let mut cx = InferCtx::new();
        let head = cx.fresh_constructor();
        let leaf = kind(ConstructorHead::Var(head));
        let recursive = kind(ConstructorHead::NamedFixed(Box::new(FixedNominalHead {
            owner,
            position: 1,
            fixed: vec![leaf.clone()],
        })));
        assert!(cx
            .unify(&leaf, &recursive)
            .unwrap_err()
            .contains("occurs check"));
    }
}
