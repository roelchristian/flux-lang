//! Capture-aware quantification, scheme instantiation, and type substitution.
use super::super::{Constraint, ConstructorHead, Row, Scheme, Type};
use super::InferCtx;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn free(t: &Type, out: &mut BTreeSet<u32>) {
    t.visit(|t| {
        if let Some(id) = t.variable_id() {
            out.insert(id);
        }
    });
}

fn row_labels(t: &Type, out: &mut BTreeMap<u32, BTreeSet<String>>) {
    t.visit(|t| {
        if let Type::Record(Row {
            fields,
            tail: Some(id),
        }) = t
        {
            out.entry(*id)
                .or_default()
                .extend(fields.iter().map(|(name, _)| name.clone()));
        }
    });
}

fn remap(t: &Type, ids: &BTreeMap<u32, u32>) -> Type {
    map_type(
        t,
        &|v| Type::Var(ids.get(&v).copied().unwrap_or(v)),
        &|v| ConstructorHead::Var(ids.get(&v).copied().unwrap_or(v)),
        &|row| {
            Type::Record(Row {
                fields: row
                    .fields
                    .iter()
                    .map(|(name, t)| (name.clone(), remap(t, ids)))
                    .collect(),
                tail: row.tail.map(|id| ids.get(&id).copied().unwrap_or(id)),
            })
        },
    )
}
pub(super) fn map_type(
    t: &Type,
    var: &impl Fn(u32) -> Type,
    ctor: &impl Fn(u32) -> ConstructorHead,
    row: &impl Fn(&Row) -> Type,
) -> Type {
    let inner = |t: &Type| Box::new(map_type(t, var, ctor, row));
    match t {
        Type::Var(v) => var(*v),
        Type::ApplyCtor(id, item) => ctor(*id).apply(map_type(item, var, ctor, row)),
        Type::Constructor(head) => Type::Constructor(Box::new(match head.as_ref() {
            ConstructorHead::Var(id) => ctor(*id),
            head => head.map_fixed(|ty| map_type(ty, var, ctor, row)),
        })),
        Type::Record(r) => row(r),
        Type::Prim(_) | Type::Nominal(_) | Type::Never => t.clone(),
        Type::Seq(x) => Type::Seq(inner(x)),
        Type::Optional(x) => Type::Optional(inner(x)),
        Type::Result(x, y) => Type::Result(inner(x), inner(y)),
        Type::Action(x) => Type::Action(inner(x)),
        Type::Table(x) => Type::Table(inner(x)),
        Type::Dict(a, b) => Type::Dict(inner(a), inner(b)),
        Type::Fun(a, b) => Type::Fun(inner(a), inner(b)),
        Type::Tuple(ts) => Type::Tuple(ts.iter().map(|x| map_type(x, var, ctor, row)).collect()),
        Type::Applied(n, ts) => Type::Applied(
            n.clone(),
            ts.iter().map(|x| map_type(x, var, ctor, row)).collect(),
        ),
    }
}

fn template_application<'a>(
    params: &[u32],
    args: &'a [Type],
) -> Option<impl Fn(&Type) -> Type + 'a> {
    if args.len() != params.len() {
        return None;
    }
    let actual: BTreeMap<_, _> = params.iter().copied().zip(args).collect();
    fn apply(t: &Type, actual: &BTreeMap<u32, &Type>) -> Type {
        map_type(
            t,
            &|id| actual.get(&id).map_or(Type::Var(id), |ty| (**ty).clone()),
            &|id| match actual.get(&id).copied() {
                Some(Type::Constructor(head)) => (**head).clone(),
                _ => ConstructorHead::Var(id),
            },
            &|row| {
                Type::Record(Row {
                    fields: row
                        .fields
                        .iter()
                        .map(|(n, ty)| (n.clone(), apply(ty, actual)))
                        .collect(),
                    tail: row.tail,
                })
            },
        )
    }
    Some(move |ty: &Type| apply(ty, &actual))
}

impl Type {
    /// Instantiate ordered payload templates with the subject's checked type arguments.
    pub(crate) fn instantiate_templates(
        fields: &[Self],
        params: &[u32],
        args: &[Self],
    ) -> Option<Vec<Self>> {
        InferCtx::new()
            .admit_instantiation(fields, params, args)
            .ok()?;
        if params.is_empty() && args.is_empty() {
            return Some(fields.to_vec());
        }
        let instantiate = template_application(params, args)?;
        Some(fields.iter().map(instantiate).collect())
    }
}

impl Row {
    /// Substitute actual type arguments simultaneously in a checked, closed
    /// schema template. Arguments can themselves contain lexical type variables:
    /// never recursively substitute inside the inserted argument.
    pub(crate) fn instantiate(&self, params: &[u32], args: &[Type]) -> Option<Self> {
        if args.len() != params.len() || self.tail.is_some() {
            return None;
        }
        InferCtx::new()
            .admit_instantiation(self.fields.iter().map(|(_, ty)| ty), params, args)
            .ok()?;
        if params.is_empty() {
            return Some(self.clone());
        }
        let instantiate = template_application(params, args)?;
        Some(Row {
            fields: self
                .fields
                .iter()
                .map(|(n, ty)| (n.clone(), instantiate(ty)))
                .collect(),
            tail: None,
        })
    }
}

impl InferCtx {
    pub fn free_vars(&self, t: &Type) -> BTreeSet<u32> {
        let mut vars = BTreeSet::new();
        free(&self.resolve(t), &mut vars);
        vars
    }

    /// Look for skolems in pre-existing bindings after checking a nested signature.
    /// Quantified variables in an existing scheme are abstract, not outer captures.
    pub fn rigid_escapes(&self, ids: &[u32], outer: &[Scheme]) -> bool {
        outer.iter().any(|s| {
            let vars = self.free_vars(&s.ty);
            let leaked = |v: &u32| !s.vars.contains(v) && ids.contains(v);
            vars.iter().any(leaked)
                || s.constraints
                    .iter()
                    .any(|c| self.free_vars(&c.ty).iter().any(leaked))
        })
    }

    /// Generalize variables free in this type, excluding variables free in the environment.
    /// Constraints belong to a scheme when they refer to one of its quantified variables.
    /// Use [`Self::try_generalize`] to admit externally supplied type graphs first.
    pub fn generalize(&self, ty: &Type, env: &[Scheme], constraints: &[Constraint]) -> Scheme {
        let ty = self.resolve(ty);
        let mut vars = BTreeSet::new();
        free(&ty, &mut vars);
        for s in env {
            let mut env_vars = BTreeSet::new();
            free(&self.resolve(&s.ty), &mut env_vars);
            for c in &s.constraints {
                free(&self.resolve(&c.ty), &mut env_vars);
            }
            for id in &s.vars {
                env_vars.remove(id);
            }
            vars.retain(|id| !env_vars.contains(id));
        }
        let mut constraints = constraints
            .iter()
            .map(|c| Constraint {
                class: c.class,
                ty: self.resolve(&c.ty),
            })
            .filter(|c| {
                let mut cv = BTreeSet::new();
                free(&c.ty, &mut cv);
                !cv.is_disjoint(&vars)
            })
            .collect::<Vec<_>>();
        constraints.sort();
        constraints.dedup();
        // A constructor can carry both computation and structural
        // evidence. Keep incomparable requirements (e.g. Monad and
        // Traversable) while omitting their implied superclasses.
        let mut contextual_classes = BTreeMap::<_, Vec<_>>::new();
        for c in constraints
            .iter()
            .filter(|c| c.class.contextual().is_some())
        {
            contextual_classes
                .entry(c.ty.clone())
                .or_default()
                .push(c.class);
        }
        let exact_types = constraints
            .iter()
            .filter(|c| c.class == super::super::Class::Exact)
            .map(|c| c.ty.clone())
            .collect::<BTreeSet<_>>();
        constraints.retain(|c| {
            if c.class.contextual().is_some() {
                !contextual_classes[&c.ty]
                    .iter()
                    .any(|&other| other != c.class && other.entails(c.class))
            } else {
                c.class != super::super::Class::Num || !exact_types.contains(&c.ty)
            }
        });
        let mut row_lacks = BTreeMap::new();
        row_labels(&ty, &mut row_lacks);
        for c in &constraints {
            row_labels(&c.ty, &mut row_lacks);
        }
        row_lacks.retain(|id, labels| {
            if let Some(known) = self.lacks.get(id) {
                labels.extend(known.iter().cloned());
            }
            vars.contains(id)
        });
        Scheme {
            vars: vars.into_iter().collect(),
            ty,
            constraints,
            row_lacks,
        }
    }

    /// Return a freshly renamed type and constraints for the caller to enforce.
    /// Use [`Self::try_instantiate`] before copying externally supplied schemes.
    pub fn instantiate(&mut self, scheme: &Scheme) -> (Type, Vec<Constraint>) {
        if scheme.vars.is_empty() {
            // Unquantified schemes need no remapping or row-label cloning, but
            // callers may supply an external scheme mentioning new IDs.
            let mut max = None;
            for ty in std::iter::once(&scheme.ty).chain(scheme.constraints.iter().map(|c| &c.ty)) {
                ty.visit(|ty| {
                    max = max.max(ty.variable_id());
                });
            }
            if let Some(max) = max {
                self.next = self.next.max(
                    max.checked_add(1)
                        .expect("type variable identifier space exhausted"),
                );
            }
            return (scheme.ty.clone(), scheme.constraints.clone());
        }
        let mut vars = BTreeSet::new();
        free(&scheme.ty, &mut vars);
        for c in &scheme.constraints {
            free(&c.ty, &mut vars);
        }
        vars.extend(scheme.vars.iter().copied());
        if let Some(max) = vars.last() {
            self.next = self.next.max(
                max.checked_add(1)
                    .expect("type variable identifier space exhausted"),
            );
        }
        let mut rows = scheme.row_lacks.clone();
        row_labels(&scheme.ty, &mut rows);
        for c in &scheme.constraints {
            row_labels(&c.ty, &mut rows);
        }
        let mut constructors = BTreeSet::new();
        for ty in std::iter::once(&scheme.ty).chain(scheme.constraints.iter().map(|c| &c.ty)) {
            ty.visit(|t| {
                if let Some(id) = t.constructor_variable_id() {
                    constructors.insert(id);
                }
            });
        }
        let ids = scheme
            .vars
            .iter()
            .map(|&v| {
                let id = self.fresh_id();
                if let Some(labels) = rows.remove(&v) {
                    self.row_ids.insert(id);
                    self.lacks.insert(id, labels);
                } else if constructors.contains(&v) {
                    self.constructor_ids.insert(id);
                } else {
                    self.type_ids.insert(id);
                }
                (v, id)
            })
            .collect::<BTreeMap<_, _>>();
        let ty = remap(&scheme.ty, &ids);
        let constraints = scheme
            .constraints
            .iter()
            .map(|c| Constraint {
                class: c.class,
                ty: remap(&c.ty, &ids),
            })
            .collect();
        (ty, constraints)
    }
}
