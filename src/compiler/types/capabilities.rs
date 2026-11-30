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
    BTreeMap<NominalId, BTreeSet<usize>>,
);

type ResultSet = Result<BTreeSet<usize>, String>;

impl Capabilities {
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

    fn supports_nominal(&self, owner: &NominalId, required: ContextCapability) -> bool {
        use ContextCapability::*;
        use ContextMethod::*;
        self.1.get(owner).is_some_and(|methods| {
            let functor = methods.contains(&Map);
            let applicative = functor && methods.contains(&Pure) && methods.contains(&Apply);
            match required {
                Functor => functor,
                Applicative => applicative,
                Monad => applicative && methods.contains(&Bind),
                Foldable => methods.contains(&Fold),
                Traversable => functor && methods.contains(&Fold) && methods.contains(&Traverse),
                TraversalEffect => false,
            }
        })
    }

    pub(crate) fn register_functor_requirements(
        &mut self,
        owner: NominalId,
        slots: BTreeSet<usize>,
    ) {
        if !slots.is_empty() {
            self.3.insert(owner, slots);
        }
    }

    pub(crate) fn functor_requirements(&self, owner: &NominalId) -> Option<&BTreeSet<usize>> {
        self.3.get(owner)
    }

    fn nominal_functor_obligations<'a>(
        &self,
        owner: &NominalId,
        argument: impl Fn(usize) -> Option<&'a Type>,
        out: &mut Vec<Constraint>,
    ) -> Result<(), String> {
        let mut heads = Vec::new();
        if let Some(slots) = self.functor_requirements(owner) {
            for &slot in slots {
                let Some(Type::Constructor(head)) = argument(slot) else {
                    return Err(format!(
                        "invalid fixed constructor argument for {}",
                        owner.name
                    ));
                };
                heads.push(head.as_ref());
            }
        }
        while let Some(head) = heads.pop() {
            match head {
                ConstructorHead::Var(id) => out.push(Constraint {
                    class: Class::Functor,
                    ty: Class::constructor_obligation(*id),
                }),
                ConstructorHead::Named(id)
                    if self.supports_nominal(id, ContextCapability::Functor) => {}
                ConstructorHead::NamedFixed(head)
                    if self.supports_nominal(&head.owner, ContextCapability::Functor) =>
                {
                    if let Some(slots) = self.functor_requirements(&head.owner) {
                        for &slot in slots {
                            let fixed = if slot == head.position {
                                None
                            } else {
                                head.fixed.get(slot - usize::from(slot > head.position))
                            };
                            let Some(Type::Constructor(child)) = fixed else {
                                return Err(format!(
                                    "invalid fixed constructor argument for {}",
                                    head.owner.name
                                ));
                            };
                            heads.push(child.as_ref());
                        }
                    }
                }
                ConstructorHead::Optional
                | ConstructorHead::Seq
                | ConstructorHead::Action
                | ConstructorHead::Result(_)
                | ConstructorHead::ActRes(_)
                | ConstructorHead::ActOpt => {}
                _ => {
                    return Err(format!(
                        "fixed constructor {head:?} does not satisfy functor"
                    ))
                }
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
                    if self
                        .payload_position(owner)
                        .and_then(|position| args.get(position))
                        == Some(&marker)
                        && self.supports_nominal(owner, required) =>
                {
                    self.nominal_functor_obligations(owner, |slot| args.get(slot), out)?;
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
    if constructor_positions.is_some_and(|slots| slots.contains(&position))
        || (constructor_positions.is_some()
            && matches!(role, ContextMethod::Fold | ContextMethod::Traverse))
    {
        return false;
    }
    let slot = PayloadSlot {
        arity,
        index: position,
    };
    match role {
        ContextMethod::Fold => return slot.accepts_fold(owner, scheme),
        ContextMethod::Traverse => {
            return slot.accepts_traverse(owner, scheme, Class::TraversalEffect)
        }
        _ => {}
    }
    if !scheme.row_lacks.is_empty()
        || (role != ContextMethod::Map && !scheme.constraints.is_empty())
        || (role == ContextMethod::Map
            && nominal_functor_requirements(position, constructor_positions, scheme).is_none())
    {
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

/// Project the explicit constraints of a checked map method onto declaration
/// slots; never infer a requirement from the implementation or context tags.
pub(crate) fn nominal_functor_requirements(
    payload: usize,
    constructor_positions: Option<&BTreeSet<usize>>,
    scheme: &super::Scheme,
) -> Option<BTreeSet<usize>> {
    use Type::*;
    if scheme.constraints.is_empty() {
        return Some(BTreeSet::new());
    }
    let Fun(_, rest) = &scheme.ty else {
        return None;
    };
    let Fun(_, output) = rest.as_ref() else {
        return None;
    };
    let Applied(_, fixed) = output.as_ref() else {
        return None;
    };
    let mut slots = BTreeSet::new();
    for requirement in &scheme.constraints {
        let ApplyCtor(id, unit) = &requirement.ty else {
            return None;
        };
        if requirement.class != Class::Functor || **unit != Prim(super::Prim::Unit) {
            return None;
        }
        let slot = constructor_positions?.iter().copied().find(|&slot| {
            slot != payload
                && matches!(fixed.get(slot),
                Some(Constructor(head)) if **head == ConstructorHead::Var(*id))
        })?;
        slots.insert(slot);
    }
    Some(slots)
}
