//! Type substitutions and unification context.
mod complexity;
mod constraints;
mod rows;
mod schemes;
pub(crate) use complexity::admissible_owned_type;

use super::{Constraint, ConstructorHead, ConstructorHeadRef, Row, Type};
use schemes::{free, map_type};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default)]
pub struct InferCtx {
    complexity: std::sync::Arc<complexity::TypeComplexity>,
    pub(crate) capabilities: std::sync::Arc<super::Capabilities>,
    next: u32,
    types: BTreeMap<u32, Type>,
    type_ids: BTreeSet<u32>,
    row_ids: BTreeSet<u32>,
    constructor_ids: BTreeSet<u32>,
    constructors: BTreeMap<u32, ConstructorHead>,
    rigid: BTreeSet<u32>,
    rows: BTreeMap<u32, Row>,
    lacks: BTreeMap<u32, BTreeSet<String>>,
    pending: Vec<Constraint>,
}

type R<T> = Result<T, String>;

#[derive(Clone, Copy)]
enum Kind {
    Type,
    Row,
    Constructor,
}

impl InferCtx {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fresh(&mut self) -> Type {
        let id = self.fresh_id();
        self.type_ids.insert(id);
        Type::Var(id)
    }

    /// Abstract variable from an explicitly quantified signature.
    pub fn fresh_rigid(&mut self) -> Type {
        let Type::Var(id) = self.fresh() else {
            unreachable!()
        };
        self.mark_rigid(id);
        Type::Var(id)
    }

    pub fn mark_rigid(&mut self, id: u32) {
        self.next = self.next.max(
            id.checked_add(1)
                .expect("type variable identifier space exhausted"),
        );
        self.rigid.insert(id);
    }

    pub fn unmark_rigid(&mut self, id: u32) {
        self.rigid.remove(&id);
    }

    pub fn fresh_row(&mut self) -> u32 {
        let id = self.fresh_id();
        self.row_ids.insert(id);
        id
    }

    pub(crate) fn fresh_constructor(&mut self) -> u32 {
        let id = self.fresh_id();
        self.constructor_ids.insert(id);
        id
    }

    fn fresh_id(&mut self) -> u32 {
        let id = self.next;
        self.next = self
            .next
            .checked_add(1)
            .expect("type variable identifier space exhausted");
        id
    }

    /// Whether a formerly unresolved ordinary or row variable acquired a
    /// substitution. Inference uses this to wake only dependent obligations.
    pub(crate) fn variable_linked(&self, id: u32) -> bool {
        self.types.contains_key(&id)
            || self.rows.contains_key(&id)
            || self.constructors.contains_key(&id)
    }

    /// Expand an already admitted type. Use [`Self::try_resolve`] for compiler
    /// input or external substitution graphs that have not passed admission.
    pub fn resolve(&self, ty: &Type) -> Type {
        map_type(
            ty,
            &|v| self.types.get(&v).map_or(Type::Var(v), |t| self.resolve(t)),
            &|id| self.resolve_constructor(id),
            &|row| Type::Record(self.resolve_row(row)),
        )
    }

    fn resolve_constructor(&self, mut id: u32) -> ConstructorHead {
        loop {
            match self.constructors.get(&id) {
                Some(ConstructorHead::Var(next)) => id = *next,
                Some(ConstructorHead::Result(err)) => {
                    return ConstructorHead::Result(Box::new(self.resolve(err)));
                }
                Some(ConstructorHead::ActRes(err)) => {
                    return ConstructorHead::ActRes(Box::new(self.resolve(err)));
                }
                Some(ConstructorHead::NamedFixed(head)) => {
                    return ConstructorHead::NamedFixed(Box::new(super::FixedNominalHead {
                        owner: head.owner.clone(),
                        position: head.position,
                        fixed: head.fixed.iter().map(|ty| self.resolve(ty)).collect(),
                    }));
                }
                Some(head) => return head.clone(),
                None => return ConstructorHead::Var(id),
            }
        }
    }

    fn resolve_row(&self, row: &Row) -> Row {
        let mut fields = row
            .fields
            .iter()
            .map(|(k, t)| (k.clone(), self.resolve(t)))
            .collect::<Vec<_>>();
        let mut tail = row.tail;
        while let Some(next) = tail.and_then(|id| self.rows.get(&id)) {
            fields.extend(
                next.fields
                    .iter()
                    .map(|(k, t)| (k.clone(), self.resolve(t))),
            );
            tail = next.tail;
        }
        Row { fields, tail }
    }

    pub fn unify(&mut self, a: &Type, b: &Type) -> R<()> {
        self.admit_type(a)?;
        self.admit_type(b)?;
        let before = self.clone();
        let result = self.unify_committing(a, b);
        if result.is_err() {
            *self = before;
        }
        result
    }

    /// Fast path when the caller abandons inference entirely on failure.
    /// A failed call may leave partial bindings; alternative branches must use `unify`.
    pub(crate) fn unify_committing(&mut self, a: &Type, b: &Type) -> R<()> {
        self.admit_type(a)?;
        self.admit_type(b)?;
        self.register(a)?;
        self.register(b)?;
        self.unify_inner(a, b)?;
        self.check_pending()
    }

    /// The inference engine has already resolved both arguments for its
    /// diagnostics and overload agenda. Register the original type syntax
    /// (which carries type and row kinds) but reuse the resolved operands.
    pub(crate) fn unify_committing_resolved(
        &mut self,
        a: &Type,
        b: &Type,
        resolved_a: &Type,
        resolved_b: &Type,
    ) -> R<()> {
        self.admit_type(a)?;
        self.admit_type(b)?;
        self.admit_type(resolved_a)?;
        self.admit_type(resolved_b)?;
        self.register(a)?;
        self.register(b)?;
        self.unify_resolved(resolved_a, resolved_b)?;
        self.check_pending()
    }

    fn register_kind(&mut self, id: u32, kind: Kind) -> R<()> {
        let (same, other1, other2) = match kind {
            Kind::Type => (&mut self.type_ids, &self.row_ids, &self.constructor_ids),
            Kind::Row => (&mut self.row_ids, &self.type_ids, &self.constructor_ids),
            Kind::Constructor => (&mut self.constructor_ids, &self.type_ids, &self.row_ids),
        };
        if other1.contains(&id) || other2.contains(&id) {
            let conflict = match kind {
                Kind::Type if other1.contains(&id) => "both type and row kind",
                Kind::Row if other1.contains(&id) => "both type and row kind",
                _ => "both constructor and non-constructor kind",
            };
            return Err(format!("variable {id} cannot have {conflict}"));
        }
        self.next = self.next.max(
            id.checked_add(1)
                .ok_or("type variable identifier space exhausted")?,
        );
        same.insert(id);
        Ok(())
    }

    pub(crate) fn register(&mut self, t: &Type) -> R<()> {
        t.try_visit(|t| match t {
            Type::Var(id) => self.register_kind(*id, Kind::Type),
            t if t.constructor_variable_id().is_some() => self.register_kind(
                t.constructor_variable_id().expect("constructor variable"),
                Kind::Constructor,
            ),
            Type::Record(row) => {
                if let Some(id) = row.tail {
                    self.register_kind(id, Kind::Row)?;
                }
                self.register_row(&self.try_resolve_row(row)?)
            }
            _ => Ok(()),
        })
    }

    fn unify_inner(&mut self, a: &Type, b: &Type) -> R<()> {
        let a = self.try_resolve(a)?;
        let b = self.try_resolve(b)?;
        self.unify_resolved(&a, &b)
    }

    fn unify_resolved(&mut self, a: &Type, b: &Type) -> R<()> {
        use Type::*;
        match (a, b) {
            (Constructor(a), Constructor(b)) => self.unify_heads(a.borrowed(), b.borrowed()),
            (Constructor(_), _) | (_, Constructor(_)) => Err(format!(
                "cannot unify an unapplied unary constructor with a value type: {a} and {b}"
            )),
            (Var(x), Var(y)) if x == y => Ok(()),
            (Var(x), Var(y)) if self.rigid.contains(x) && !self.rigid.contains(y) => {
                self.types.insert(*y, a.clone());
                Ok(())
            }
            (Var(v), t) | (t, Var(v)) => {
                if self.rigid.contains(v) {
                    return Err(format!("annotated type variable ~t{v} must remain distinct and general; cannot unify with {t}"));
                }
                let occurs = |ty: &Type| (ty.variable_id() == Some(*v)).then_some(());
                if t.find_map(occurs).is_some() {
                    return Err(format!("occurs check failed: ~t{v} occurs in {t}"));
                }
                self.types.insert(*v, t.clone());
                Ok(())
            }
            (ApplyCtor(..), _) | (_, ApplyCtor(..)) => self.unify_constructor_types(a, b),
            (Seq(x), Seq(y))
            | (Optional(x), Optional(y))
            | (Action(x), Action(y))
            | (Table(x), Table(y)) => self.unify_inner(x, y),
            (Dict(a, b), Dict(c, d)) | (Fun(a, b), Fun(c, d)) | (Result(a, b), Result(c, d)) => {
                self.unify_inner(a, c)?;
                self.unify_inner(b, d)
            }
            (Tuple(xs), Tuple(ys)) if xs.len() == ys.len() => {
                for (x, y) in xs.iter().zip(ys) {
                    self.unify_inner(x, y)?;
                }
                Ok(())
            }
            (Applied(x, xs), Applied(y, ys)) if x == y && xs.len() == ys.len() => {
                for (x, y) in xs.iter().zip(ys) {
                    self.unify_inner(x, y)?;
                }
                Ok(())
            }
            (Record(x), Record(y)) => self.unify_rows(x, y),
            (Nominal(x), Nominal(y)) | (Applied(x, _), Applied(y, _))
                if x != y && crate::visible_symbol(&x.name) == crate::visible_symbol(&y.name) =>
            {
                let left = crate::semantic::public_text(&x.name);
                let right = crate::semantic::public_text(&y.name);
                if left == right {
                    Err(format!(
                        "cannot unify distinct nominal declarations of {left}"
                    ))
                } else {
                    Err(format!(
                        "cannot unify distinct nominal types {left} and {right}"
                    ))
                }
            }
            _ if a == b => Ok(()),
            _ => Err(format!("cannot unify {a} with {b}")),
        }
    }

    fn unify_constructor_types(&mut self, a: &Type, b: &Type) -> R<()> {
        let payload_at = |owner: &super::NominalId| self.capabilities.payload_position(owner);
        let (Some((head_a, arg_a)), Some((head_b, arg_b))) = (
            a.constructor_parts(payload_at),
            b.constructor_parts(payload_at),
        ) else {
            return Err(format!(
                "cannot unify unary constructor application {a} with {b}"
            ));
        };
        self.unify_heads(head_a, head_b)?;
        self.unify_inner(arg_a, arg_b)
    }

    fn unify_heads(&mut self, a: ConstructorHeadRef<'_>, b: ConstructorHeadRef<'_>) -> R<()> {
        use ConstructorHeadRef::*;
        match (a, b) {
            (Var(a), Var(b)) if a == b => Ok(()),
            (Var(a), Var(b)) if self.rigid.contains(&a) && !self.rigid.contains(&b) => {
                self.bind_constructor(b, Var(a))
            }
            (Var(id), other) | (other, Var(id)) => self.bind_constructor(id, other),
            (Result(a), Result(b)) | (ActRes(a), ActRes(b)) => self.unify_inner(a, b),
            (NamedFixed(a, left1, right1), NamedFixed(b, left2, right2))
                if a == b && left1.len() == left2.len() && right1.len() == right2.len() =>
            {
                for (x, y) in left1.iter().chain(right1).zip(left2.iter().chain(right2)) {
                    self.unify_inner(x, y)?;
                }
                Ok(())
            }
            _ if a == b => Ok(()),
            _ => Err(format!(
                "cannot unify distinct unary constructor heads {a:?} and {b:?}"
            )),
        }
    }

    fn bind_constructor(&mut self, id: u32, target: ConstructorHeadRef<'_>) -> R<()> {
        if self.rigid.contains(&id) {
            return Err(format!(
                "annotated constructor variable ~m{id} must remain distinct and general"
            ));
        }
        // Result-like contexts each fix an error type which may itself contain
        // this head. Check it before making the substitution.
        if let ConstructorHeadRef::Result(err) | ConstructorHeadRef::ActRes(err) = target {
            if err
                .find_map(|t| (t.variable_id() == Some(id)).then_some(()))
                .is_some()
            {
                return Err(format!(
                    "occurs check failed: ~m{id} occurs in result error {err}"
                ));
            }
        }
        if let ConstructorHeadRef::NamedFixed(_, before, after) = target {
            for fixed in before.iter().chain(after) {
                if fixed
                    .find_map(|t| (t.variable_id() == Some(id)).then_some(()))
                    .is_some()
                {
                    return Err(format!(
                        "occurs check failed: ~m{id} occurs in nominal fixed argument {fixed}"
                    ));
                }
            }
        }
        self.constructors.insert(id, target.owned());
        Ok(())
    }
}
