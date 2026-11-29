//! Finite structural capability summaries. A nominal application contributes
//! only the argument positions which its stored representation actually uses.
use super::{Class, Constraint, NominalId, Row, Type};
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
pub(crate) struct Capabilities(BTreeMap<NominalId, Summary>, BTreeSet<NominalId>);

type ResultSet = Result<BTreeSet<usize>, String>;

impl Capabilities {
    pub(crate) fn register_functors(&mut self, owners: impl IntoIterator<Item = NominalId>) {
        self.1.extend(owners);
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
                    if args.as_slice() == [marker.clone()]
                        && required == crate::core::operation::ContextCapability::Functor
                        && self.1.contains(owner) => {}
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

/// Only explicit rank-one polymorphism: no narrowing to one payload or
/// equalizing otherwise independent input and result payload types.
pub(crate) fn valid_nominal_map_scheme(owner: &NominalId, scheme: &super::Scheme) -> bool {
    use Type::*;
    let Fun(callback, rest) = &scheme.ty else {
        return false;
    };
    let (Fun(from, to), Fun(input, output)) = (callback.as_ref(), rest.as_ref()) else {
        return false;
    };
    let (Var(a), Var(b)) = (from.as_ref(), to.as_ref()) else {
        return false;
    };
    let has_owner = |ty: &Type, id| matches!(ty, Applied(candidate, args) if candidate == owner && args.as_slice() == [Var(id)]);
    a != b
        && scheme.vars.len() == 2
        && scheme.vars.contains(a)
        && scheme.vars.contains(b)
        && scheme.constraints.is_empty()
        && scheme.row_lacks.is_empty()
        && has_owner(input, *a)
        && has_owner(output, *b)
}
