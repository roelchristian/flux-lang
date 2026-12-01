//! Concrete contextual capabilities shared by selection, inference and checked HIR.
use super::{CoreOp, Type};

/// Sealed native carrier for an explicitly admitted ordered traversal effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OrderedEffectCarrier {
    Optional,
    Action,
}

impl OrderedEffectCarrier {
    pub(crate) fn of_record(params: &[u32], row: &crate::types::Row) -> Option<Self> {
        match (params, row.tail, row.fields.as_slice()) {
            ([payload], None, [(name, field)]) if name == "value" => match field {
                Type::Optional(t) if **t == Type::Var(*payload) => Some(Self::Optional),
                Type::Action(t) if **t == Type::Var(*payload) => Some(Self::Action),
                _ => None,
            },
            _ => None,
        }
    }
}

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
    pub(crate) const OUTER: [Self; 6] = [
        Self::Optional,
        Self::Result,
        Self::Sequence,
        Self::Action,
        Self::ActRes,
        Self::ActOpt,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Optional => "Optional",
            Self::Result => "Result",
            Self::Action => "Action",
            Self::Sequence => "Sequence",
            Self::ActionResult => "Action returning Result",
            Self::ActionOptional => "Action returning Optional",
            Self::ActRes => "actres",
            Self::ActOpt => "actopt",
        }
    }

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

    /// Algebraic instances of the *outer* constructors. Explicit policies on
    /// nested actions are not instances of an unwrapped nested type.
    pub(crate) const fn capability(self) -> Option<ContextCapability> {
        match self {
            Self::Optional
            | Self::Result
            | Self::Action
            | Self::Sequence
            | Self::ActRes
            | Self::ActOpt => Some(ContextCapability::Monad),
            Self::ActionResult | Self::ActionOptional => None,
        }
    }

    pub(crate) fn supports(self, required: ContextCapability) -> bool {
        match required {
            ContextCapability::TraversalEffect => self.capability().is_some(),
            ContextCapability::Foldable | ContextCapability::Traversable => {
                matches!(self, Self::Sequence | Self::Optional | Self::Result)
            }
            _ => self.capability().is_some_and(|have| have.entails(required)),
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

/// Closed capabilities for the built-in contextual calculus. The order is
/// superclasses first: every Monad supplies Applicative and Functor evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContextCapability {
    Functor,
    Applicative,
    Monad,
    Foldable,
    Traversable,
    TraversalEffect,
}

impl ContextCapability {
    pub(crate) const fn entails(self, required: Self) -> bool {
        match required {
            Self::Functor => !matches!(self, Self::Foldable),
            Self::Applicative => matches!(
                self,
                Self::Applicative | Self::Monad | Self::TraversalEffect
            ),
            Self::Monad => matches!(self, Self::Monad),
            Self::Foldable => matches!(self, Self::Foldable | Self::Traversable),
            Self::Traversable => matches!(self, Self::Traversable),
            Self::TraversalEffect => matches!(self, Self::TraversalEffect),
        }
    }
}

/// The traversed structure is independent from the applicative effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TraversalShape {
    Sequence,
    Dense,
    Optional,
    Result,
    /// An admitted method uses this source witness before execution.
    Abstract(u32),
}

impl TraversalShape {
    pub(crate) fn of(ty: &Type) -> Option<Self> {
        match ty {
            Type::Seq(_) => Some(Self::Sequence),
            Type::Optional(_) => Some(Self::Optional),
            Type::Result(..) => Some(Self::Result),
            Type::ApplyCtor(id, _) => Some(Self::Abstract(*id)),
            ty if ty.array_element().is_some() => Some(Self::Dense),
            _ => None,
        }
    }

    pub(crate) fn single(ty: &Type) -> Option<Self> {
        match Self::of(ty) {
            Some(shape @ (Self::Optional | Self::Result)) => Some(shape),
            _ => None,
        }
    }

    const fn concrete_kind(self) -> Option<ContextKind> {
        Some(match self {
            Self::Sequence => ContextKind::Sequence,
            Self::Optional => ContextKind::Optional,
            Self::Result => ContextKind::Result,
            Self::Dense | Self::Abstract(_) => return None,
        })
    }

    pub(crate) fn parts(self, ty: &Type) -> Option<(&Type, Option<&Type>)> {
        match (self, ty) {
            (Self::Dense, ty) => ty.array_element().map(|item| (item, None)),
            (Self::Abstract(head), Type::ApplyCtor(id, payload)) if head == *id => {
                Some((payload, None))
            }
            _ => self.concrete_kind()?.parts(ty),
        }
    }

    pub(crate) fn wrap(self, item: Type, error: Option<&Type>) -> Type {
        match self {
            Self::Dense => Type::dense_array(item),
            Self::Abstract(id) => Type::ApplyCtor(id, Box::new(item)),
            concrete => concrete
                .concrete_kind()
                .expect("known shape")
                .wrap(item, error),
        }
    }

    pub(crate) const fn has_error(self) -> bool {
        matches!(self, Self::Result)
    }
}

/// Lexical source method of a registered contextual instance. Native operators
/// retain their own checked identities.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum ContextMethod {
    Map,
    Pure,
    Apply,
    Bind,
    Fold,
    Traverse,
}

impl ContextMethod {
    pub(crate) const fn from_symbol(symbol: &str) -> Option<Self> {
        match symbol.as_bytes() {
            b"@:" => Some(Self::Map),
            b"@1" => Some(Self::Pure),
            b"@::" => Some(Self::Apply),
            b"@>>" => Some(Self::Bind),
            b"/:" => Some(Self::Fold),
            b"@>/" => Some(Self::Traverse),
            _ => None,
        }
    }

    pub(crate) const fn declaration(kind: &str) -> Option<&'static [Self]> {
        match kind.as_bytes() {
            b"functor" => Some(&[Self::Map]),
            b"applicative" => Some(&[Self::Pure, Self::Apply]),
            b"monad" => Some(&[Self::Bind]),
            b"foldable" => Some(&[Self::Fold]),
            b"traversable" => Some(&[Self::Traverse]),
            _ => None,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Map => "map",
            Self::Pure => "pure",
            Self::Apply => "apply",
            Self::Bind => "bind",
            Self::Fold => "fold",
            Self::Traverse => "traverse",
        }
    }

    pub(crate) const fn arity(self) -> usize {
        match self {
            Self::Pure => 1,
            Self::Map | Self::Apply | Self::Bind | Self::Traverse => 2,
            Self::Fold => 3,
        }
    }

    pub(crate) const fn form(self) -> Option<ContextForm> {
        Some(match self {
            Self::Map => ContextForm::Map,
            Self::Pure => ContextForm::Pure,
            Self::Apply => ContextForm::Apply,
            Self::Bind => ContextForm::Bind,
            Self::Fold | Self::Traverse => return None,
        })
    }

    pub(crate) const fn from_form(form: ContextForm) -> Option<Self> {
        match form {
            ContextForm::Map => Some(Self::Map),
            ContextForm::Pure => Some(Self::Pure),
            ContextForm::Apply => Some(Self::Apply),
            ContextForm::Bind => Some(Self::Bind),
            _ => None,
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
            Self::Pure | Self::Apply | Self::Lift2 => Some(Applicative),
            Self::Traverse | Self::Collect => Some(TraversalEffect),
            Self::Bind | Self::Join => Some(Monad),
            Self::Bimap
            | Self::Wrap
            | Self::Unwrap
            | Self::Lift
            | Self::FromInner
            | Self::Recover => None,
        }
    }

    /// Select a concrete kernel from a checked outer constructor. Traversal
    /// deliberately selects the dedicated ordered kernel, not a strict
    /// expansion into repeated applicative application.
    pub(crate) fn builtin_kernel(self, kind: ContextKind) -> Option<CoreOp> {
        if !kind.supports(self.capability()?) {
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
        if shape == TraversalShape::Dense {
            // Cartesian applicative choices do not yet define a dense result.
            // Raw qualified short-circuit actions keep their sequence contract.
            return matches!(
                self.kind,
                ContextKind::Optional
                    | ContextKind::Result
                    | ContextKind::Action
                    | ContextKind::ActRes
                    | ContextKind::ActOpt
            )
            .then_some(shape);
        }
        // Raw qualified short-circuit operations retain their original
        // sequence contract. The nominal Monad instances support every
        // finite structure admitted to abstract traversal.
        (shape == TraversalShape::Sequence
            || matches!(
                self.kind,
                ContextKind::Optional
                    | ContextKind::Result
                    | ContextKind::Sequence
                    | ContextKind::Action
                    | ContextKind::ActRes
                    | ContextKind::ActOpt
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
