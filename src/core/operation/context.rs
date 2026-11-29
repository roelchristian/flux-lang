//! Concrete contextual capabilities shared by selection, inference and checked HIR.
use super::{CoreOp, Type};

/// A context constructor and, for Result, its fixed error parameter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContextKind {
    Optional,
    Result,
    Action,
    Sequence,
    /// Explicit qualified operations on an action that returns a Result.
    ActionResult,
}

impl ContextKind {
    /// The ordinary symbolic calculus selects only the *outer* context.
    pub(crate) const fn outer(ty: &Type) -> Option<Self> {
        match ty {
            Type::Optional(_) => Some(Self::Optional),
            Type::Result(..) => Some(Self::Result),
            Type::Action(_) => Some(Self::Action),
            Type::Seq(_) => Some(Self::Sequence),
            _ => None,
        }
    }

    pub(crate) const fn has_error(self) -> bool {
        matches!(self, Self::Result | Self::ActionResult)
    }

    /// Algebraic instances of the *outer* constructors. Explicit policies on
    /// nested actions are not instances of an unwrapped nested type.
    pub(crate) const fn capability(self) -> Option<ContextCapability> {
        match self {
            Self::Optional | Self::Result | Self::Action | Self::Sequence => {
                Some(ContextCapability::Monad)
            }
            Self::ActionResult => None,
        }
    }

    pub(crate) fn parts(self, ty: &Type) -> Option<(&Type, Option<&Type>)> {
        match (self, ty) {
            (Self::Optional, Type::Optional(item))
            | (Self::Action, Type::Action(item))
            | (Self::Sequence, Type::Seq(item)) => Some((item, None)),
            (Self::Result, Type::Result(item, error)) => Some((item, Some(error))),
            (Self::ActionResult, Type::Action(inner)) => Self::Result.parts(inner),
            _ => None,
        }
    }

    pub(crate) fn wrap(self, item: Type, error: Option<&Type>) -> Type {
        let item = Box::new(item);
        match self {
            Self::Optional => Type::Optional(item),
            Self::Action => Type::Action(item),
            Self::Sequence => Type::Seq(item),
            Self::Result | Self::ActionResult => {
                let result = Type::Result(
                    item,
                    Box::new(
                        error
                            .expect("result context has a fixed error type")
                            .clone(),
                    ),
                );
                if self == Self::ActionResult {
                    Type::Action(Box::new(result))
                } else {
                    result
                }
            }
        }
    }
}

/// Closed capabilities for the built-in contextual calculus. The order is
/// superclasses first: every Monad supplies Applicative and Functor evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContextCapability {
    Functor,
    Applicative,
    Monad,
}

impl ContextCapability {
    pub(crate) const fn entails(self, required: Self) -> bool {
        match required {
            Self::Functor => true,
            Self::Applicative => matches!(self, Self::Applicative | Self::Monad),
            Self::Monad => matches!(self, Self::Monad),
        }
    }
}

/// The traversed structure is independent from the applicative effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TraversalShape {
    Sequence,
    Optional,
    Result,
}

impl TraversalShape {
    pub(crate) const fn of(ty: &Type) -> Option<Self> {
        match ty {
            Type::Seq(_) => Some(Self::Sequence),
            Type::Optional(_) => Some(Self::Optional),
            Type::Result(..) => Some(Self::Result),
            _ => None,
        }
    }

    pub(crate) const fn single(ty: &Type) -> Option<Self> {
        match Self::of(ty) {
            Some(shape @ (Self::Optional | Self::Result)) => Some(shape),
            _ => None,
        }
    }

    const fn structure(self) -> ContextKind {
        match self {
            Self::Sequence => ContextKind::Sequence,
            Self::Optional => ContextKind::Optional,
            Self::Result => ContextKind::Result,
        }
    }

    pub(crate) fn parts(self, ty: &Type) -> Option<(&Type, Option<&Type>)> {
        self.structure().parts(ty)
    }

    pub(crate) fn wrap(self, item: Type, error: Option<&Type>) -> Type {
        self.structure().wrap(item, error)
    }

    pub(crate) const fn has_error(self) -> bool {
        self.structure().has_error()
    }
}

/// Algebraic operand roles, independent of representation and overload inference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContextForm {
    Pure,
    Map,
    Apply,
    Bind,
    Join,
    Lift2,
    Traverse,
    Collect,
    Bimap,
}

impl ContextForm {
    pub(crate) const fn alias(op: CoreOp) -> Option<Self> {
        match op {
            CoreOp::ContextPure => Some(Self::Pure),
            CoreOp::ContextApply => Some(Self::Apply),
            CoreOp::ContextBind => Some(Self::Bind),
            CoreOp::ContextTraverse => Some(Self::Traverse),
            CoreOp::ContextCollect => Some(Self::Collect),
            _ => None,
        }
    }

    /// The public @: also has non-contextual overloads; only a checked
    /// constructor variable selects its evidence-bearing form.
    pub(crate) const fn evidence_form(op: CoreOp) -> Option<Self> {
        if matches!(op, CoreOp::Map) {
            Some(Self::Map)
        } else {
            Self::alias(op)
        }
    }

    pub(crate) const fn collects(self) -> bool {
        matches!(self, Self::Traverse | Self::Collect)
    }

    pub(crate) const fn capability(self) -> Option<ContextCapability> {
        use ContextCapability::*;
        match self {
            Self::Map => Some(Functor),
            Self::Pure | Self::Apply | Self::Lift2 | Self::Traverse | Self::Collect => {
                Some(Applicative)
            }
            Self::Bind | Self::Join => Some(Monad),
            Self::Bimap => None,
        }
    }

    /// Select a concrete kernel from a checked outer constructor. Traversal
    /// deliberately selects the dedicated ordered kernel, not a strict
    /// expansion into repeated applicative application.
    pub(crate) fn builtin_kernel(self, kind: ContextKind) -> Option<CoreOp> {
        if !kind.capability()?.entails(self.capability()?) {
            return None;
        }
        match (self, kind) {
            (Self::Map, ContextKind::Sequence) => Some(CoreOp::Map),
            _ => self.concrete(kind),
        }
    }
}

/// Existing evaluator and inference paths are kept independent of the algebra.
/// In particular, result collection keeps its own allocation policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ContextPath {
    Action,
    SharedKernel,
    ResultCollection,
    Legacy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ContextSignature {
    pub(crate) kind: ContextKind,
    pub(crate) form: ContextForm,
    path: ContextPath,
}

impl ContextSignature {
    pub(crate) fn traversal_shape(self, ty: &Type) -> Option<TraversalShape> {
        if !self.form.collects() {
            return None;
        }
        let shape = TraversalShape::of(ty)?;
        // The separately selected composed effects keep their original
        // sequence-only source type until they opt in explicitly.
        (shape == TraversalShape::Sequence
            || matches!(
                self.kind,
                ContextKind::Optional
                    | ContextKind::Result
                    | ContextKind::Sequence
                    | ContextKind::Action
            ))
        .then_some(shape)
    }

    pub(crate) const fn action(self) -> bool {
        matches!(self.path, ContextPath::Action)
    }

    pub(crate) const fn shared_pure_kernel(self) -> bool {
        matches!(self.path, ContextPath::SharedKernel)
    }

    pub(crate) const fn shared_inference(self) -> bool {
        !matches!(self.path, ContextPath::Legacy)
    }
}

// One entry per admitted operation. It generates both directions so selection
// and recognition remain constant time and cannot silently drift apart.
macro_rules! contextual_operations {
    ($($op:ident => $kind:ident $form:ident $path:ident,)*) => {
        impl CoreOp {
            pub(crate) const fn context_signature(self) -> Option<ContextSignature> {
                match self {
                    $(Self::$op => Some(ContextSignature {
                        kind: ContextKind::$kind,
                        form: ContextForm::$form,
                        path: ContextPath::$path,
                    }),)*
                    _ => None,
                }
            }
        }

        impl ContextForm {
            pub(crate) const fn concrete(self, kind: ContextKind) -> Option<CoreOp> {
                match (kind, self) {
                    $((ContextKind::$kind, Self::$form) => Some(CoreOp::$op),)*
                    _ => None,
                }
            }
        }
    };
}

contextual_operations! {
    Present => Optional Pure Legacy,
    OptMap => Optional Map Legacy,
    OptAp => Optional Apply SharedKernel,
    OptBind => Optional Bind Legacy,
    OptTraverse => Optional Traverse SharedKernel,
    OptCollect => Optional Collect SharedKernel,
    ResultSuccess => Result Pure Legacy,
    ResMap => Result Map Legacy,
    ResAp => Result Apply SharedKernel,
    ResBind => Result Bind Legacy,
    ResTraverse => Result Traverse SharedKernel,
    ResCollect => Result Collect ResultCollection,
    ResBimap => Result Bimap SharedKernel,
    ResJoin => Result Join SharedKernel,
    SeqJoin => Sequence Join SharedKernel,
    OptLift2 => Optional Lift2 SharedKernel,
    ResLift2 => Result Lift2 SharedKernel,
    SeqLift2 => Sequence Lift2 SharedKernel,
    ActionJoin => Action Join Action,
    ActionLift2 => Action Lift2 Action,
    ActionPure => Action Pure Action,
    ActionMap => Action Map Action,
    ActionAp => Action Apply Action,
    ActionBind => Action Bind Action,
    ActionTraverse => Action Traverse Action,
    ActionCollect => Action Collect Action,
    SequencePure => Sequence Pure Legacy,
    SeqAp => Sequence Apply SharedKernel,
    SeqBind => Sequence Bind SharedKernel,
    SeqCollect => Sequence Collect SharedKernel,
    SeqTraverse => Sequence Traverse SharedKernel,
    ActionMapResult => ActionResult Map Action,
    ActionBindResult => ActionResult Bind Action,
    ActionTraverseResult => ActionResult Traverse Action,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbolic_selection_uses_only_the_outer_constructor() {
        let unit = Type::Tuple(vec![]);
        let inner = ContextKind::Result.wrap(unit.clone(), Some(&unit));
        let action = ContextKind::Action.wrap(inner, None);
        assert_eq!(
            CoreOp::ContextBind.context_identity(&action, None),
            Some(CoreOp::ActionBind)
        );
        assert_eq!(
            ContextForm::Bind.concrete(ContextKind::ActionResult),
            Some(CoreOp::ActionBindResult)
        );
    }

    #[test]
    fn built_in_instances_admit_exactly_their_checked_kernels() {
        use ContextCapability::*;
        use ContextForm::*;
        use ContextKind::*;
        assert!(Monad.entails(Applicative));
        assert!(Applicative.entails(Functor));
        assert!(!Functor.entails(Applicative));
        assert!(!Applicative.entails(Monad));
        for kind in [Optional, Result, Sequence, Action] {
            for form in [Pure, Map, Apply, Bind, Traverse, Collect] {
                assert!(form.builtin_kernel(kind).is_some(), "{form:?} {kind:?}");
            }
        }
        assert_eq!(
            Traverse.builtin_kernel(Action),
            Some(CoreOp::ActionTraverse)
        );
        assert_eq!(Map.builtin_kernel(Sequence), Some(CoreOp::Map));
        assert_eq!(Bind.builtin_kernel(ActionResult), None);
        assert_eq!(Bimap.builtin_kernel(Result), None);
    }
}
