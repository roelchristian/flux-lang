//! Canonical unary constructor heads; only a fixed payload slot can vary.
use super::{NominalId, Type};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConstructorHead {
    Var(u32),
    Optional,
    Seq,
    Action,
    Result(Box<Type>),
    ActRes(Box<Type>),
    ActOpt,
    Named(NominalId),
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
        }
    }
}

impl ConstructorHead {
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
        }
    }
}

impl Type {
    pub(crate) fn contains_abstract_constructor(&self) -> bool {
        self.find_map(|t| matches!(t, Self::ApplyCtor(..)).then_some(()))
            .is_some()
    }

    /// No arbitrary type lambdas or guessing which argument of a multi-parameter
    /// nominal constructor is abstracted. Result and the native Result action
    /// each have one designated payload and one fixed error parameter.
    pub(crate) fn constructor_parts(&self) -> Option<(ConstructorHeadRef<'_>, &Type)> {
        use ConstructorHeadRef as H;
        Some(match self {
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
            _ => return None,
        })
    }
}
