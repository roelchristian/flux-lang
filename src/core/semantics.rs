//! Proof boundaries for checked operation instances. These facts never on
//! their own authorize moving an evaluation or its resource charges.
use crate::{
    builtins::{Availability, Builtin, Effect},
    hir::{CoreOp, LiftMode},
    types::{Prim, Type},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureBehavior {
    /// The primitive cannot produce an ordinary domain failure on its
    /// checked scalar operands. Evaluation can still exhaust host resources.
    TotalInCheckedScalarDomain,
    /// A fatal diagnostic may occur, or absence of one has not been proven.
    PreserveFailure,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CallbackBehavior {
    NoCallbacks,
    /// Calls a checked callable or is not proven to avoid invoking one.
    Opaque,
}

/// Conservative, orthogonal facts about an admitted operation instance.
/// Recoverable failure values and fatal diagnostics are not exclusive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExecutionContract {
    pub effect: Effect,
    pub failure: FailureBehavior,
    pub returns_recoverable_failure: bool,
    pub callbacks: CallbackBehavior,
}

impl Builtin {
    /// Classify using admitted HIR types, not source syntax or runtime tags.
    ///
    /// A checked scalar domain proof does not imply a checked array shape,
    /// independent resource costs, or permission to reorder evaluation.
    pub fn execution_contract(
        &self,
        operands: &[&Type],
        output: &Type,
        lift: Option<LiftMode>,
    ) -> ExecutionContract {
        let callbacks = match self.op {
            Some(op) if callback_free(op) => CallbackBehavior::NoCallbacks,
            _ => CallbackBehavior::Opaque,
        };
        let total = self.availability == Availability::Runtime
            && self.effect == Effect::Pure
            && matches!(lift, None | Some(LiftMode::Scalar))
            && self
                .op
                .is_some_and(|op| checked_total(op, operands, output));
        ExecutionContract {
            effect: self.effect,
            failure: if total {
                FailureBehavior::TotalInCheckedScalarDomain
            } else {
                FailureBehavior::PreserveFailure
            },
            // Only an immediate result can be returned by this invocation;
            // an action's eventual result does not belong to construction.
            returns_recoverable_failure: matches!(output, Type::Result(..))
                && !matches!(self.op, Some(CoreOp::ResultSuccess)),
            callbacks,
        }
    }
}

fn callback_free(op: CoreOp) -> bool {
    use CoreOp::*;
    matches!(
        op,
        Add | Sub
            | Mul
            | Div
            | Quotient
            | Remainder
            | Pow
            | Negate
            | Abs
            | Equal
            | NotEqual
            | EqualWhole
            | Lt
            | Le
            | Gt
            | Ge
            | And
            | Or
            | Not
            | Sum
            | Product
            | All
            | Any
            | ToNatural
            | ToInteger
            | ToRational
            | ToDecimal
            | ToReal
            | ToComplex
            | MathSin
            | MathCos
            | MathAtan
            | MathTanh
            | MathExp
            | MathExpm1
            | MathLn
            | MathLog10
            | MathLog1p
            | MathTan
            | MathAsin
            | MathAcos
            | MathSinh
            | MathCosh
            | MathAsinh
            | MathAcosh
            | MathAtanh
            | MathRad
            | MathDeg
            | MathLog
            | MathPow
            | MathHypot
            | MathAtan2
            | Sqrt
            | CheckedDiv
            | CheckedSqrt
            | CheckedLn
            | CheckedLog
            | CheckedExp
            | IoPrint
            | IoRead
            | IoWrite
            | IoExists
            | ReadLine
            | FsList
            | FsMkdir
            | SysEnv
            | SysPid
            | ClockNow
            | ClockMonotonic
            | SysArgs
            | CsvRead
            | CsvWrite
            | CsvDecode
            | CsvEncode
            // Post-operand construction only. Shape and schema failures
            // remain checked and this does not authorize folding operands.
            | ArrayForm
            | TableFrom
            // Materialises existing checked rows; does not run a deferred query.
            | Rows
            | Present
            | Absent
            | Has
            | Unwrap
            | Default
            | ResultSuccess
            | ResultFailure
            | ResOk
            | ResOptional
            | LinEigvalsh
            | LinEigh
            | LinEigvalshRange
            | LinEighRange
    )
}

fn checked_total(op: CoreOp, operands: &[&Type], output: &Type) -> bool {
    use CoreOp::*;
    match (op, operands, output) {
        (
            Negate | Abs | MathSin | MathCos | MathAtan | MathTanh,
            [Type::Prim(Prim::R)],
            Type::Prim(Prim::R),
        )
        | (ToReal, [Type::Prim(Prim::R)], Type::Prim(Prim::R))
        | (Not, [Type::Prim(Prim::B)], Type::Prim(Prim::B))
        | (
            And | Or | Equal | NotEqual | EqualWhole,
            [Type::Prim(Prim::B), Type::Prim(Prim::B)],
            Type::Prim(Prim::B),
        ) => true,
        (
            Equal | NotEqual | EqualWhole | Lt | Le | Gt | Ge,
            [Type::Prim(a @ (Prim::R | Prim::S | Prim::C)), Type::Prim(b)],
            Type::Prim(Prim::B),
        ) if a == b => true,
        (Has, [Type::Optional(_)], Type::Prim(Prim::B))
        | (ResOk, [Type::Result(..)], Type::Prim(Prim::B)) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::{for_operation, lookup};

    #[test]
    fn classifies_instantiated_proofs_not_purity_or_aliases() {
        let r = Type::Prim(Prim::R);
        let z = Type::Prim(Prim::Z);
        let b = Type::Prim(Prim::B);
        let div = lookup("/")
            .unwrap()
            .execution_contract(&[&r, &r], &r, Some(LiftMode::Scalar));
        assert_eq!(div.effect, Effect::Pure);
        assert_eq!(div.failure, FailureBehavior::PreserveFailure);

        let neg = for_operation(CoreOp::Negate).unwrap();
        assert_eq!(
            neg.execution_contract(&[&r], &r, Some(LiftMode::Scalar))
                .failure,
            FailureBehavior::TotalInCheckedScalarDomain
        );
        assert_eq!(
            neg.execution_contract(&[&z], &z, Some(LiftMode::Scalar))
                .failure,
            FailureBehavior::PreserveFailure
        );
        let vector = Type::dense_array(r.clone());
        assert_eq!(
            neg.execution_contract(&[&vector], &vector, Some(LiftMode::LeftArray))
                .failure,
            FailureBehavior::PreserveFailure
        );
        let cmp = lookup("<").unwrap();
        assert_eq!(
            cmp.execution_contract(&[&r, &r], &b, None).failure,
            FailureBehavior::TotalInCheckedScalarDomain
        );
        let print = lookup("print").unwrap();
        assert_eq!(print.op, lookup("io.print").unwrap().op);
        let suspended = Type::Action(Box::new(Type::Result(
            Box::new(Type::Prim(Prim::Unit)),
            Box::new(z.clone()),
        )));
        let construct = print.execution_contract(&[&z], &suspended, None);
        assert_eq!(construct.effect, Effect::ConstructAction);
        assert!(!construct.returns_recoverable_failure);
        let returns = Type::Result(Box::new(Type::Prim(Prim::Q)), Box::new(z.clone()));
        let checked_div = lookup("math.div")
            .unwrap()
            .execution_contract(&[&z, &z], &returns, None);
        assert!(!matches!(
            checked_div.failure,
            FailureBehavior::TotalInCheckedScalarDomain
        ));
        assert!(checked_div.returns_recoverable_failure);
        for constructor in [CoreOp::ArrayForm, CoreOp::TableFrom] {
            let contract = for_operation(constructor)
                .unwrap()
                .execution_contract(&[], &z, None);
            assert_eq!(contract.effect, Effect::Pure);
            assert_eq!(contract.callbacks, CallbackBehavior::NoCallbacks);
            assert_eq!(contract.failure, FailureBehavior::PreserveFailure);
        }
        let map = lookup("@:").unwrap().execution_contract(&[], &b, None);
        assert_eq!(map.callbacks, CallbackBehavior::Opaque);
    }
}
