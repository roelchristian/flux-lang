//! Public canonical types and the inference context.
mod capabilities;
mod constructors;
mod context;
mod json_schema;
mod nominal_traversal;
pub(crate) use capabilities::{
    minimal_requirements, nominal_context_requirements, valid_nominal_context_scheme, Capabilities,
    CapabilityMember, ContextRequirements,
};
pub(crate) use constructors::{checked_nominal_payload, ConstructorHeadRef};
pub use constructors::{ConstructorHead, FixedNominalHead};
pub(crate) use json_schema::json_decodable;
mod display;
mod lens;

pub(crate) use context::admissible_owned_type;
pub use context::InferCtx;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow::{self, Break, Continue};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Prim {
    N,
    Z,
    Q,
    D,
    R,
    B,
    S,
    C,
    Unit,
    Cx,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Type {
    Var(u32),
    Prim(Prim),
    Seq(Box<Type>),
    Tuple(Vec<Type>),
    Dict(Box<Type>, Box<Type>),
    Optional(Box<Type>),
    Result(Box<Type>, Box<Type>),
    /// Internal type for an expression that does not return normally.
    Never,
    Action(Box<Type>),
    Fun(Box<Type>, Box<Type>),
    Table(Box<Type>),
    Nominal(NominalId),
    /// A saturated application of a parameterized nominal type or builtin type constructor.
    Applied(NominalId, Vec<Type>),
    Record(Row),
    /// A saturated application of a unary constructor variable.
    ApplyCtor(u32, Box<Type>),
    /// An unapplied unary constructor. Admitted only in a designated nominal
    /// argument slot, never as a value type.
    Constructor(Box<ConstructorHead>),
}

/// Identity and user-facing spelling of a lexical schema declaration.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NominalId {
    pub id: usize,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Row {
    pub fields: Vec<(String, Type)>,
    pub tail: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    Num,
    Eq,
    Ord,
    Hash,
    /// The four exact scalar domains, independent of their representation.
    Exact,
    Functor,
    Applicative,
    Monad,
    Foldable,
    Traversable,
    TraversalEffect,
}

impl Class {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "num" => Self::Num,
            "eq" => Self::Eq,
            "ord" => Self::Ord,
            "hash" => Self::Hash,
            "exact" => Self::Exact,
            "functor" => Self::Functor,
            "applicative" => Self::Applicative,
            "monad" => Self::Monad,
            "foldable" => Self::Foldable,
            "traversable" => Self::Traversable,
            "traversal" => Self::TraversalEffect,
            _ => return None,
        })
    }

    pub(crate) fn contextual(self) -> Option<crate::core::operation::ContextCapability> {
        use crate::core::operation::ContextCapability;
        Some(match self {
            Self::Functor => ContextCapability::Functor,
            Self::Applicative => ContextCapability::Applicative,
            Self::Monad => ContextCapability::Monad,
            Self::Foldable => ContextCapability::Foldable,
            Self::Traversable => ContextCapability::Traversable,
            Self::TraversalEffect => ContextCapability::TraversalEffect,
            _ => return None,
        })
    }

    pub(crate) fn from_contextual(capability: crate::core::operation::ContextCapability) -> Self {
        use crate::core::operation::ContextCapability;
        match capability {
            ContextCapability::Functor => Self::Functor,
            ContextCapability::Applicative => Self::Applicative,
            ContextCapability::Monad => Self::Monad,
            ContextCapability::Foldable => Self::Foldable,
            ContextCapability::Traversable => Self::Traversable,
            ContextCapability::TraversalEffect => Self::TraversalEffect,
        }
    }

    /// Class qualification entailment is available to both the inference
    /// engine and the independent HIR admission pass.
    pub(crate) fn entails(self, other: Self) -> bool {
        self == other
            || (self == Self::Exact && other == Self::Num)
            || matches!((self.contextual(), other.contextual()),
                        (Some(have), Some(need)) if have.entails(need))
    }

    /// Qualify a constructor head, not its payload. Unit is the fixed marker
    /// in constraints so the ordinary scheme traversal sees the head ID.
    pub(crate) fn constructor_obligation(id: u32) -> Type {
        Type::ApplyCtor(id, Box::new(Type::Prim(Prim::Unit)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Constraint {
    pub class: Class,
    pub ty: Type,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scheme {
    pub vars: Vec<u32>,
    pub ty: Type,
    pub constraints: Vec<Constraint>,
    /// Quantified row IDs, with the field labels excluded from each tail.
    pub row_lacks: BTreeMap<u32, BTreeSet<String>>,
}

impl Scheme {
    pub fn mono(ty: Type) -> Self {
        Self {
            vars: vec![],
            ty,
            constraints: vec![],
            row_lacks: BTreeMap::new(),
        }
    }
}

impl Type {
    pub(crate) fn table_description() -> Self {
        let text = Self::Prim(Prim::S);
        let count = Self::Prim(Prim::N);
        Self::Table(Box::new(Self::Record(Row {
            fields: [
                ("column", text.clone()),
                ("type", text.clone()),
                ("rows", count.clone()),
                ("missing", count),
                ("mean", Self::Optional(Box::new(text))),
            ]
            .into_iter()
            .map(|(name, ty)| (name.into(), ty))
            .collect(),
            tail: None,
        })))
    }

    /// Declaration identity and positional actual arguments. Builtins also carry
    /// nominal identities; a schema catalogue lookup distinguishes record types.
    pub(crate) fn nominal_parts(&self) -> Option<(&NominalId, &[Type])> {
        match self {
            Self::Nominal(owner) => Some((owner, &[])),
            Self::Applied(owner, args) if !args.is_empty() => Some((owner, args)),
            _ => None,
        }
    }

    /// Canonical rank-independent dense array type.
    pub fn dense_array(element: Type) -> Self {
        Self::Applied(
            NominalId {
                id: usize::MAX,
                name: "array".into(),
            },
            vec![element],
        )
    }

    pub fn array_element(&self) -> Option<&Type> {
        match self {
            Self::Applied(id, args)
                if id.id == usize::MAX && id.name == "array" && args.len() == 1 =>
            {
                args.first()
            }
            _ => None,
        }
    }

    /// A deferred typed table plan, never interchangeable with a table value.
    pub fn query(row: Type) -> Self {
        Self::Applied(
            NominalId {
                id: usize::MAX - 128,
                name: "query".into(),
            },
            vec![row],
        )
    }

    pub fn query_row(&self) -> Option<&Type> {
        match self {
            Self::Applied(id, args)
                if id.id == usize::MAX - 128 && id.name == "query" && args.len() == 1 =>
            {
                args.first()
            }
            _ => None,
        }
    }

    /// A replayable plan that yields values of a checked element type.
    pub fn stream(element: Type) -> Self {
        Self::Applied(
            NominalId {
                id: usize::MAX - 130,
                name: "stream".into(),
            },
            vec![element],
        )
    }

    pub fn stream_element(&self) -> Option<&Type> {
        match self {
            Self::Applied(id, args)
                if id.id == usize::MAX - 130 && id.name == "stream" && args.len() == 1 =>
            {
                args.first()
            }
            _ => None,
        }
    }

    /// An identifier bound in an ordinary type, row or constructor position.
    pub(crate) fn constructor_variable_id(&self) -> Option<u32> {
        match self {
            Self::ApplyCtor(id, _) => Some(*id),
            Self::Constructor(head) => match head.as_ref() {
                ConstructorHead::Var(id) => Some(*id),
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn variable_id(&self) -> Option<u32> {
        match self {
            Self::Var(id) => Some(*id),
            Self::Record(row) => row.tail,
            _ => self.constructor_variable_id(),
        }
    }

    /// A built-in data shape cannot contain a lexical environment if its
    /// children are also frame-free. Visit both types in a Result.
    pub(crate) fn frame_free(&self) -> bool {
        self.find_map(|node| match node {
            Type::Prim(_)
            | Type::Never
            | Type::Seq(_)
            | Type::Tuple(_)
            | Type::Dict(..)
            | Type::Optional(_)
            | Type::Result(..)
            | Type::Table(_) => None,
            Type::Applied(..) if node.array_element().is_some() => None,
            Type::Record(row) if row.tail.is_none() => None,
            _ => Some(()),
        })
        .is_none()
    }

    /// Explicit short-circuiting Result action, distinct from an ordinary
    /// action returning a Result. Store the fixed error parameter first.
    pub fn actres(error: Type, item: Type) -> Self {
        Self::Applied(
            NominalId {
                id: usize::MAX - 131,
                name: "actres".into(),
            },
            vec![error, item],
        )
    }

    pub fn actres_parts(&self) -> Option<(&Type, &Type)> {
        if let Self::Applied(owner, args) = self {
            if let [error, item] = args.as_slice() {
                if owner.id == usize::MAX - 131 && owner.name == "actres" {
                    return Some((error, item));
                }
            }
        }
        None
    }

    /// Explicit short-circuiting Optional action, distinct from an ordinary
    /// action returning an Optional.
    pub fn actopt(item: Type) -> Self {
        Self::Applied(
            NominalId {
                id: usize::MAX - 132,
                name: "actopt".into(),
            },
            vec![item],
        )
    }

    pub fn actopt_item(&self) -> Option<&Type> {
        if let Self::Applied(owner, args) = self {
            if let [item] = args.as_slice() {
                if owner.id == usize::MAX - 132 && owner.name == "actopt" {
                    return Some(item);
                }
            }
        }
        None
    }

    /// Select the first matching node in preorder, including record fields.
    pub(crate) fn find_map<'a, B>(
        &'a self,
        mut select: impl FnMut(&'a Type) -> Option<B>,
    ) -> Option<B> {
        self.walk(&mut |t| select(t).map_or(Continue(()), Break))
            .break_value()
    }

    fn walk<'a, B>(&'a self, visit: &mut impl FnMut(&'a Type) -> ControlFlow<B>) -> ControlFlow<B> {
        visit(self)?;
        match self {
            Self::Seq(t)
            | Self::Optional(t)
            | Self::Action(t)
            | Self::Table(t)
            | Self::ApplyCtor(_, t) => t.walk(visit),
            Self::Dict(a, b) | Self::Fun(a, b) | Self::Result(a, b) => {
                a.walk(visit)?;
                b.walk(visit)
            }
            Self::Tuple(ts) | Self::Applied(_, ts) => ts.iter().try_for_each(|t| t.walk(visit)),
            Self::Constructor(head) => head
                .fixed_arguments()
                .iter()
                .try_for_each(|t| t.walk(visit)),
            Self::Record(row) => row.fields.iter().try_for_each(|(_, t)| t.walk(visit)),
            Self::Var(_) | Self::Prim(_) | Self::Nominal(_) | Self::Never => Continue(()),
        }
    }

    pub(crate) fn visit(&self, mut visit: impl FnMut(&Type)) {
        let _: ControlFlow<()> = self.walk(&mut |t| {
            visit(t);
            Continue(())
        });
    }

    fn try_visit<E>(&self, mut visit: impl FnMut(&Type) -> Result<(), E>) -> Result<(), E> {
        self.walk(&mut |t| match visit(t) {
            Ok(()) => Continue(()),
            Err(error) => Break(error),
        })
        .break_value()
        .map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests;
