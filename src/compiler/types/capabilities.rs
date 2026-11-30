//! Finite structural capability summaries. A nominal application contributes
//! only the argument positions which its stored representation actually uses.
use super::{Class, Constraint, NominalId, Row, Type};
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
                TraversalEffect | Foldable | Traversable => false,
            }
        })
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
                        && self.supports_nominal(owner, required) => {}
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

/// Check the exact independently quantified method template. A source
/// method cannot fix, equate, or qualify the input/output payloads.
pub(crate) fn valid_nominal_context_scheme(
    owner: &NominalId,
    role: ContextMethod,
    scheme: &super::Scheme,
) -> bool {
    use Type::*;
    if !scheme.constraints.is_empty() || !scheme.row_lacks.is_empty() {
        return false;
    }
    fn owner_arg<'a>(ty: &'a Type, owner: &NominalId) -> Option<&'a Type> {
        match ty {
            Applied(actual, args) if actual == owner => match args.as_slice() {
                [item] => Some(item),
                _ => None,
            },
            _ => None,
        }
    }
    let params = || {
        let Fun(first, rest) = &scheme.ty else {
            return None;
        };
        if role == ContextMethod::Pure {
            return Some((first.as_ref(), None, owner_arg(rest, owner)?));
        }
        let Fun(second, output) = rest.as_ref() else {
            return None;
        };
        Some((
            first.as_ref(),
            Some(owner_arg(second, owner)?),
            owner_arg(output, owner)?,
        ))
    };
    let Some((first, second, Var(output))) = params() else {
        return false;
    };
    if role == ContextMethod::Pure {
        return first == &Var(*output) && scheme.vars.as_slice() == [*output];
    }
    let Some(Var(input)) = second else {
        return false;
    };
    let f = |ty: Type| Fun(Box::new(Var(*input)), Box::new(ty));
    let valid_first = match role {
        ContextMethod::Pure => unreachable!("validated pure above"),
        ContextMethod::Map => *first == f(Var(*output)),
        ContextMethod::Apply => {
            owner_arg(first, owner).is_some_and(|item| *item == f(Var(*output)))
        }
        ContextMethod::Bind => *first == f(Applied(owner.clone(), vec![Var(*output)])),
    };
    valid_first
        && input != output
        && scheme.vars.len() == 2
        && scheme.vars.contains(input)
        && scheme.vars.contains(output)
}
