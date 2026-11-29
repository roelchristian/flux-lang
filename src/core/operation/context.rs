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
    /// Explicit qualified operations on an action that returns an Optional.
    ActionOptional,
    /// Explicit nominal wrappers alone admit short-circuiting alias dispatch.
    ActRes,
    ActOpt,
}

impl ContextKind {
    /// The ordinary symbolic calculus selects only the *outer* context.
    pub(crate) fn outer(ty: &Type) -> Option<Self> {
        match ty {
            Type::Optional(_) => Some(Self::Optional),
            Type::Result(..) => Some(Self::Result),
            Type::Action(_) => Some(Self::Action),
            Type::Seq(_) => Some(Self::Sequence),
            ty if ty.actres_parts().is_some() => Some(Self::ActRes),
            ty if ty.actopt_item().is_some() => Some(Self::ActOpt),
            _ => None,
        }
    }

    pub(crate) const fn has_error(self) -> bool {
        matches!(self, Self::Result | Self::ActionResult | Self::ActRes)
    }

    /// The transparent representation and its inner short-circuit policy.
    pub(crate) const fn composed(self) -> Option<(Self, Self)> {
        match self {
            Self::ActRes => Some((Self::ActionResult, Self::Result)),
            Self::ActOpt => Some((Self::ActionOptional, Self::Optional)),
            _ => None,
        }
    }

    pub(crate) fn parts(self, ty: &Type) -> Option<(&Type, Option<&Type>)> {
        match (self, ty) {
            (Self::Optional, Type::Optional(item))
            | (Self::Action, Type::Action(item))
            | (Self::Sequence, Type::Seq(item)) => Some((item, None)),
            (Self::Result, Type::Result(item, error)) => Some((item, Some(error))),
            (Self::ActionResult, Type::Action(inner)) => Self::Result.parts(inner),
            (Self::ActionOptional, Type::Action(inner)) => Self::Optional.parts(inner),
            (Self::ActRes, ty) => ty.actres_parts().map(|(error, item)| (item, Some(error))),
            (Self::ActOpt, ty) => ty.actopt_item().map(|item| (item, None)),
            _ => None,
        }
    }

    pub(crate) fn wrap(self, item: Type, error: Option<&Type>) -> Type {
        let item = Box::new(item);
        match self {
            Self::Optional => Type::Optional(item),
            Self::ActionOptional => Type::Action(Box::new(Type::Optional(item))),
            Self::ActRes => Type::actres(
                error.expect("action result fixes the error type").clone(),
                *item,
            ),
            Self::ActOpt => Type::actopt(*item),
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
    Wrap,
    Unwrap,
    Lift,
    FromInner,
    Recover,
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

    pub(crate) const fn collects(self) -> bool {
        matches!(self, Self::Traverse | Self::Collect)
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
    ActionApResult => ActionResult Apply Action,
    ActionCollectResult => ActionResult Collect Action,
    ActionMapOptional => ActionOptional Map Action,
    ActionBindOptional => ActionOptional Bind Action,
    ActionApOptional => ActionOptional Apply Action,
    ActionTraverseOptional => ActionOptional Traverse Action,
    ActionCollectOptional => ActionOptional Collect Action,
    ActResPure => ActRes Pure Action,
    ActResMap => ActRes Map Action,
    ActResApply => ActRes Apply Action,
    ActResBind => ActRes Bind Action,
    ActResTraverse => ActRes Traverse Action,
    ActResCollect => ActRes Collect Action,
    ActResWrap => ActRes Wrap Action,
    ActResUnwrap => ActRes Unwrap Action,
    ActResLift => ActRes Lift Action,
    ActResFromInner => ActRes FromInner Action,
    ActResRecover => ActRes Recover Action,
    ActOptPure => ActOpt Pure Action,
    ActOptMap => ActOpt Map Action,
    ActOptApply => ActOpt Apply Action,
    ActOptBind => ActOpt Bind Action,
    ActOptTraverse => ActOpt Traverse Action,
    ActOptCollect => ActOpt Collect Action,
    ActOptWrap => ActOpt Wrap Action,
    ActOptUnwrap => ActOpt Unwrap Action,
    ActOptLift => ActOpt Lift Action,
    ActOptFromInner => ActOpt FromInner Action,
    ActOptRecover => ActOpt Recover Action,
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
}
