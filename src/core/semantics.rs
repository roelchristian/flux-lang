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
    /// This invocation only constructs an inert plan. Its retained authored
    /// callbacks belong to a later, independently owned demand operation.
    DeferredConstruction,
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
            Some(op) if deferred_construction(op, output) => CallbackBehavior::DeferredConstruction,
            Some(CoreOp::QueryExplain)
                if matches!(operands, [input] if input.query_row().is_some())
                    && *output == Type::Prim(Prim::S)
                    && matches!(lift, None | Some(LiftMode::Scalar)) =>
            {
                CallbackBehavior::NoCallbacks
            }
            Some(op)
                if callback_free(op)
                    || self.callback_free_math()
                    || self.callback_free_algebra() =>
            {
                CallbackBehavior::NoCallbacks
            }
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

/// These operations only retain their already evaluated operands and checked
/// callback/schema witnesses. Materialization, folding and profiling are not
/// constructors, even when a surrounding source expression later discards
/// their result. Keep the checked result carrier part of the classification.
fn deferred_construction(op: CoreOp, output: &Type) -> bool {
    use CoreOp::*;
    output.stream_element().is_some()
        && matches!(
            op,
            StreamFrom
                | StreamRange
                | StreamRepeat
                | StreamUnfold
                | StreamIterate
                | StreamFlatMap
                | StreamMap
                | StreamFilter
                | StreamTakeWhile
                | StreamTake
                | StreamDrop
                | StreamBatch
                | StreamWindow
                | StreamWindowMap
                | StreamBatchMap
                | StreamScan
                | StreamZip
                | StreamConcat
                | StreamInterleave
        )
        || output.query_row().is_some()
            && matches!(
                op,
                QueryFrom
                    | QuerySelect
                    | QueryFilter
                    | QuerySort
                    | QuerySortAsc
                    | QuerySortDesc
                    | QueryLimit
                    | QueryDistinct
                    | QueryJoin
                    | QueryLeft
                    | QuerySemi
                    | QueryAnti
                    | QueryAggregate
                    | QueryWindow
                    | QueryReshape
            )
        || matches!(output, Type::Action(_)) && matches!(op, ArrowFold | ArrowFoldUntil)
}

impl CoreOp {
    pub(crate) fn callback_free_indexed_sequence(self) -> bool {
        matches!(
            self,
            Self::ArrayWindows | Self::ArraySelect | Self::ArrayPermute
        )
    }

    pub(crate) fn callback_free_sequence_product(self) -> bool {
        matches!(
            self,
            Self::SequenceZipProduct | Self::SequenceCartesianProduct | Self::ComprehensionEntries
        )
    }

    pub(crate) fn callback_free_context_value(self) -> bool {
        matches!(
            self,
            Self::OptCollect
                | Self::OptGuard
                | Self::OptJoin
                | Self::OptResult
                | Self::OptZip
                | Self::ResCollect
                | Self::ResJoin
                | Self::ResPartition
                | Self::SeqCollect
                | Self::SeqJoin
                | Self::SequencePure
        )
    }

    /// These text, lexical path and calendar kernels consume only values.
    pub(crate) fn callback_free_household(self) -> bool {
        matches!(
            self,
            Self::StrUpper
                | Self::StrLower
                | Self::StrTrim
                | Self::StrSplit
                | Self::StrJoin
                | Self::StrGraphemes
                | Self::StrGraphemeCount
                | Self::StrNfc
                | Self::StrNfd
                | Self::StrNfkc
                | Self::StrNfkd
                | Self::FsBase
                | Self::FsJoin
                | Self::RxFind
                | Self::DtDays
                | Self::DtDate
                | Self::RenderScalar
                | Self::RenderFormat
        )
    }

    pub(crate) fn callback_free_numeric_values(self) -> bool {
        matches!(
            self,
            Self::Mean
                | Self::Median
                | Self::Variance
                | Self::StdDev
                | Self::Percentile
                | Self::Min
                | Self::Max
                | Self::Quantize
                | Self::CheckedDiv
        )
    }

    /// These tensor kernels validate their layouts and consume values directly.
    /// None can invoke an authored callable.
    pub(crate) fn callback_free_tensor(self) -> bool {
        matches!(
            self,
            Self::ArrayContract
                | Self::ArrayConvolve
                | Self::ArrayGather
                | Self::ArrayScatter
                | Self::ArrayWindow
                | Self::ArraySumAxes
                | Self::ArraySumAxis
                | Self::ArrayAt
                | Self::ArrayAxes
                | Self::ArrayDiag
                | Self::ArrayReshape
                | Self::ArrayStack
        )
    }
}

fn callback_free(op: CoreOp) -> bool {
    use CoreOp::*;
    op.callback_free_tensor()
        || op.callback_free_indexed_sequence()
        || op.callback_free_sequence_product()
        || op.callback_free_context_value()
        || op.callback_free_household()
        || op.callback_free_numeric_values()
        || matches!(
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
            | Distinct
            | TableDistinct
            | TableUnion
            | Concat
            | Extend
            | Reverse
            | Transpose
            | ArraySection
            | ArrayShape
            | ArrayRavel
            | ArrayDot
            | ArrayMatMul
            | TableSchemaInfo
            | TableDescribeInfo
            | Fill
            | PresentOnly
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
            // Only path/schema/table values are captured here. Codecs and
            // force-time grants run later; DataFold callbacks are separate.
            | ArrowRead
            | ArrowWrite
            | ParquetRead
            | ParquetWrite
            | CsvDecode
            | CsvEncode
            | JsonDecode
            | JsonEncode
            // Post-operand construction only. Shape and schema failures
            // remain checked and this does not authorize folding operands.
            | ArrayForm
            | TableFrom
            | TableRows
            | ComprehensionRows
            // Materialises existing checked rows; does not run a deferred query.
            | Rows
            | Range
            | Count
            | Lookup
            | Flatten
            | ArrayGet
            | ArrayBindVector
            | StructuralRows
            | CrossJoin
            | Take
            | Drop
            | Slice
            | RecThen
            | RecGet
            | RecSet
            | RecPreview
            | Zip
            | Cartesian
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
    fn value_retrieval_and_range_have_no_authored_callback_boundary() {
        let z = Type::Prim(Prim::Z);
        let n = Type::Prim(Prim::N);
        let sequence = Type::Seq(Box::new(z.clone()));
        let optional = Type::Optional(Box::new(z.clone()));
        let dense = Type::dense_array(z.clone());
        let coordinate = Type::Seq(Box::new(n.clone()));
        for (op, inputs, output) in [
            (CoreOp::Lookup, vec![&n, &sequence], &optional),
            (CoreOp::ArrayGet, vec![&coordinate, &dense], &optional),
            (CoreOp::Range, vec![&z, &z], &sequence),
            (CoreOp::Count, vec![&sequence], &n),
        ] {
            let spec = for_operation(op).unwrap();
            assert_eq!(
                spec.execution_contract(&inputs, output, None).callbacks,
                CallbackBehavior::NoCallbacks,
                "{op:?}"
            );
            assert_eq!(spec.effect, Effect::Pure);
        }
        assert_eq!(
            for_operation(CoreOp::Map)
                .unwrap()
                .execution_contract(&[], &sequence, None)
                .callbacks,
            CallbackBehavior::Opaque
        );
    }

    #[test]
    fn eager_collection_windows_do_not_invoke_authored_computations() {
        let n = Type::Prim(Prim::N);
        let sequence = Type::Seq(Box::new(Type::Prim(Prim::Z)));
        for (operation, inputs) in [
            (CoreOp::Take, vec![&n, &sequence]),
            (CoreOp::Drop, vec![&n, &sequence]),
            (CoreOp::Slice, vec![&n, &n, &sequence]),
        ] {
            let contract = for_operation(operation)
                .unwrap()
                .execution_contract(&inputs, &sequence, None);
            assert_eq!(contract.callbacks, CallbackBehavior::NoCallbacks);
            assert_eq!(contract.failure, FailureBehavior::PreserveFailure);
            assert_eq!(contract.effect, Effect::Pure);
        }
        let stream = Type::stream(n.clone());
        for operation in [CoreOp::StreamTake, CoreOp::StreamDrop] {
            assert_eq!(
                for_operation(operation)
                    .unwrap()
                    .execution_contract(&[&n, &stream], &stream, None)
                    .callbacks,
                CallbackBehavior::DeferredConstruction
            );
        }
    }

    #[test]
    fn collection_pair_and_entry_construction_has_no_authored_callback() {
        let z = Type::Prim(Prim::Z);
        let sequence = Type::Seq(Box::new(z.clone()));
        let pairs = Type::Seq(Box::new(Type::Tuple(vec![z.clone(), z])));
        for operation in [CoreOp::Zip, CoreOp::Cartesian] {
            assert_eq!(
                for_operation(operation)
                    .unwrap()
                    .execution_contract(&[&sequence, &sequence], &pairs, None)
                    .callbacks,
                CallbackBehavior::NoCallbacks
            );
        }
        assert_eq!(
            for_operation(CoreOp::ComprehensionEntries)
                .unwrap()
                .execution_contract(&[&sequence], &sequence, None)
                .callbacks,
            CallbackBehavior::NoCallbacks
        );
        for operation in [
            CoreOp::Map,
            CoreOp::Filter,
            CoreOp::SeqBind,
            CoreOp::Fold,
            CoreOp::Scan,
        ] {
            assert_eq!(
                for_operation(operation)
                    .unwrap()
                    .execution_contract(&[], &sequence, None)
                    .callbacks,
                CallbackBehavior::Opaque
            );
        }
    }

    #[test]
    fn deferred_construction_does_not_classify_demand_as_callback_free() {
        let n = Type::Prim(Prim::N);
        let stream = Type::stream(n.clone());
        let query = Type::query(Type::Record(crate::types::Row {
            fields: vec![("id".into(), n.clone())],
            tail: None,
        }));
        for (operation, output) in [
            (CoreOp::StreamRange, &stream),
            (CoreOp::StreamMap, &stream),
            (CoreOp::StreamScan, &stream),
            (CoreOp::StreamUnfold, &stream),
            (CoreOp::QueryFrom, &query),
            (CoreOp::QuerySortAsc, &query),
            (CoreOp::QueryWindow, &query),
        ] {
            let contract = for_operation(operation)
                .unwrap()
                .execution_contract(&[], output, None);
            assert_eq!(
                contract.callbacks,
                CallbackBehavior::DeferredConstruction,
                "{operation:?}"
            );
            assert_ne!(contract.callbacks, CallbackBehavior::NoCallbacks);
            assert_eq!(
                for_operation(operation)
                    .unwrap()
                    .execution_contract(&[], &n, None)
                    .callbacks,
                CallbackBehavior::Opaque,
                "wrong result carrier: {operation:?}"
            );
        }
        for operation in [
            CoreOp::StreamCollect,
            CoreOp::StreamFold,
            CoreOp::QueryMaterialize,
            CoreOp::QueryProfile,
        ] {
            assert_eq!(
                for_operation(operation)
                    .unwrap()
                    .execution_contract(&[], &stream, None)
                    .callbacks,
                CallbackBehavior::Opaque,
                "demand is not construction: {operation:?}"
            );
        }
    }

    #[test]
    fn query_explain_is_callback_free_only_for_checked_metadata() {
        let query = Type::query(Type::Tuple(vec![Type::Prim(Prim::Z)]));
        let text = Type::Prim(Prim::S);
        let explain = for_operation(CoreOp::QueryExplain).unwrap();
        assert_eq!(
            explain.execution_contract(&[&query], &text, None).callbacks,
            CallbackBehavior::NoCallbacks,
        );
        for (inputs, output) in [([&text], &text), ([&query], &query)] {
            assert_eq!(
                explain.execution_contract(&inputs, output, None).callbacks,
                CallbackBehavior::Opaque,
            );
        }
        assert_eq!(
            for_operation(CoreOp::QueryProfile)
                .unwrap()
                .execution_contract(&[&query], &text, None)
                .callbacks,
            CallbackBehavior::Opaque,
        );
    }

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
