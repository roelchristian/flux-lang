//! Canonical unary constructor heads; only a fixed payload slot can vary.
use super::{NominalId, Type};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConstructorHead {
    Var(u32),
    Optional,
    Seq,
    Action,
    Result(Box<Type>),
    ActRes(Box<Type>),
    ActOpt,
    Named(NominalId),
    /// Non-payload type arguments are stored in declaration order.
    NamedFixed(Box<FixedNominalHead>),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FixedNominalHead {
    pub(crate) owner: NominalId,
    pub(crate) position: usize,
    pub(crate) fixed: Vec<Type>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConstructorHeadRef<'a> {
    Var(u32),
    Optional,
    Seq,
    Action,
    Result(&'a Type),
    ActRes(&'a Type),
    ActOpt,
    Named(&'a NominalId),
    /// Split around the designated slot without cloning or comparing its payload.
    NamedFixed(&'a NominalId, &'a [Type], &'a [Type]),
}

impl ConstructorHeadRef<'_> {
    pub(crate) fn owned(self) -> ConstructorHead {
        use ConstructorHead as H;
        match self {
            Self::Var(id) => H::Var(id),
            Self::Optional => H::Optional,
            Self::Seq => H::Seq,
            Self::Action => H::Action,
            Self::Result(err) => H::Result(Box::new(err.clone())),
            Self::ActRes(err) => H::ActRes(Box::new(err.clone())),
            Self::ActOpt => H::ActOpt,
            Self::Named(id) => H::Named(id.clone()),
            Self::NamedFixed(id, before, after) => H::NamedFixed(Box::new(FixedNominalHead {
                owner: id.clone(),
                position: before.len(),
                fixed: before.iter().chain(after).cloned().collect(),
            })),
        }
    }
}

impl ConstructorHead {
    pub(crate) fn borrowed(&self) -> ConstructorHeadRef<'_> {
        use ConstructorHeadRef as H;
        match self {
            Self::Var(id) => H::Var(*id),
            Self::Optional => H::Optional,
            Self::Seq => H::Seq,
            Self::Action => H::Action,
            Self::Result(err) => H::Result(err),
            Self::ActRes(err) => H::ActRes(err),
            Self::ActOpt => H::ActOpt,
            Self::Named(owner) => H::Named(owner),
            Self::NamedFixed(head) => {
                let (before, after) = head.fixed.split_at(head.position);
                H::NamedFixed(&head.owner, before, after)
            }
        }
    }

    pub(crate) fn fixed_arguments(&self) -> &[Type] {
        match self {
            Self::Result(err) | Self::ActRes(err) => std::slice::from_ref(err.as_ref()),
            Self::NamedFixed(head) => &head.fixed,
            _ => &[],
        }
    }

    pub(crate) fn map_fixed(&self, f: impl Fn(&Type) -> Type) -> Self {
        match self {
            Self::Result(err) => Self::Result(Box::new(f(err))),
            Self::ActRes(err) => Self::ActRes(Box::new(f(err))),
            Self::NamedFixed(head) => Self::NamedFixed(Box::new(FixedNominalHead {
                owner: head.owner.clone(),
                position: head.position,
                fixed: head.fixed.iter().map(f).collect(),
            })),
            other => other.clone(),
        }
    }

    pub(crate) fn apply(self, payload: Type) -> Type {
        match self {
            Self::Var(id) => Type::ApplyCtor(id, Box::new(payload)),
            Self::Optional => Type::Optional(Box::new(payload)),
            Self::Seq => Type::Seq(Box::new(payload)),
            Self::Action => Type::Action(Box::new(payload)),
            Self::Result(err) => Type::Result(Box::new(payload), err),
            Self::ActRes(err) => Type::actres(*err, payload),
            Self::ActOpt => Type::actopt(payload),
            Self::Named(id) => Type::Applied(id, vec![payload]),
            Self::NamedFixed(head) => {
                let FixedNominalHead {
                    owner,
                    position,
                    fixed,
                } = *head;
                let mut fixed = fixed.into_iter();
                let mut args = Vec::with_capacity(fixed.len() + 1);
                args.extend(fixed.by_ref().take(position));
                args.push(payload);
                args.extend(fixed);
                Type::Applied(owner, args)
            }
        }
    }
}

/// Extract a payload without allowing its surrounding nominal identity or
/// any fixed type arguments to change. `same` may ignore structural record order.
pub(crate) fn checked_nominal_payload<'a>(
    ty: &'a Type,
    owner: &NominalId,
    position: usize,
    template: &[Type],
    same: impl Fn(&Type, &Type) -> bool,
) -> Option<&'a Type> {
    let (candidate, args) = ty.nominal_parts()?;
    (candidate == owner
        && args.len() == template.len()
        && args
            .iter()
            .zip(template)
            .enumerate()
            .all(|(index, (actual, fixed))| index == position || same(actual, fixed)))
    .then(|| args.get(position))
    .flatten()
}

impl Type {
    pub(crate) fn contains_abstract_constructor(&self) -> bool {
        self.find_map(Type::constructor_variable_id).is_some()
    }

    /// Never infer a payload position from unification. Multi-argument nominal
    /// constructors can be abstracted only with a lexically declared position.
    pub(crate) fn constructor_parts(
        &self,
        payload_at: impl FnOnce(&NominalId) -> Option<usize>,
    ) -> Option<(ConstructorHeadRef<'_>, &Type)> {
        use ConstructorHeadRef as H;
        let (head, value): (ConstructorHeadRef<'_>, &Type) = match self {
            Self::ApplyCtor(id, value) => (H::Var(*id), value),
            Self::Optional(value) => (H::Optional, value),
            Self::Seq(value) => (H::Seq, value),
            Self::Action(value) => (H::Action, value),
            Self::Result(value, err) => (H::Result(err), value),
            ty if ty.actres_parts().is_some() => {
                let (err, value) = ty.actres_parts()?;
                (H::ActRes(err), value)
            }
            ty if ty.actopt_item().is_some() => (H::ActOpt, ty.actopt_item()?),
            Self::Applied(id, args) if args.len() == 1 => (H::Named(id), &args[0]),
            Self::Applied(id, args) => {
                let position = payload_at(id)?;
                let (payload, after) = args.get(position..)?.split_first()?;
                (H::NamedFixed(id, &args[..position], after), payload)
            }
            _ => return None,
        };
        // A constructor must accept a value type, not another constructor.
        (!matches!(value, Self::Constructor(_))).then_some((head, value))
    }
}
