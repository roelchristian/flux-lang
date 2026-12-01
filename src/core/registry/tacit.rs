//! Lexical operand roles for operations that support tacit callback shorthand.
//! These supplement the registry's ordinary application arities; they are
//! syntax metadata, not another source of runtime signatures or overloads.

use super::{Builtin, CoreOp};

#[derive(Clone, Copy, Default)]
pub(crate) struct TacitOperands {
    callbacks: &'static [(usize, usize)],
    pub(crate) implicit_unary_source: bool,
}

impl TacitOperands {
    pub(crate) fn callback_arity(self, index: usize) -> Option<usize> {
        self.callbacks
            .iter()
            .find_map(|&(position, arity)| (position == index).then_some(arity))
    }
}

impl Builtin {
    pub(crate) fn ordinary_callback_arity(&self, index: usize) -> Option<usize> {
        // These two forms consume a first-class callee expression. Preserve
        // ordinary prefix parsing there, including bare calls which compute
        // a function value. This is independent of their tacit operand roles.
        if matches!(self.op, Some(CoreOp::Apply | CoreOp::ApplyTuple)) {
            None
        } else {
            self.tacit_operands().callback_arity(index)
        }
    }

    pub(crate) fn tacit_operands(&self) -> TacitOperands {
        use CoreOp::*;
        // Group operations by (callback index, lexical callback arity) and
        // whether the final written operand denotes the sole data source.
        // Use operation identities so native import aliases agree, without
        // interpreting a similarly named source-module member as a builtin.
        let (callbacks, implicit_unary_source): (&'static [(usize, usize)], bool) = match self.op {
            Some(Apply | ApplyTuple) => (&[(0, 1)], false),
            Some(
                Map
                | Filter
                | ContextBind
                | ContextTraverse
                | OptMap
                | OptBind
                | OptTraverse
                | ResMap
                | ResMapErr
                | ResBind
                | ResTraverse
                | ActionMap
                | ActionBind
                | ActionTraverse
                | ActionMapResult
                | ActionBindResult
                | ActionTraverseResult
                | ActResMap
                | ActResBind
                | ActResTraverse
                | ActResRecover
                | ActOptMap
                | ActOptBind
                | ActOptTraverse
                | ActOptRecover
                | ActionMapOptional
                | ActionBindOptional
                | ActionTraverseOptional
                | SeqBind
                | SeqTraverse
                | ArrayMap
                | StreamMap
                | StreamFilter
                | StreamTakeWhile
                | StreamIterate
                | SortAsc
                | SortDesc
                | Group
                | DistinctBy
                | QueryFilter,
            ) => (&[(0, 1)], true),
            Some(
                ContextApply | OptAp | ResAp | ActionAp | ActionApResult | ActionApOptional
                | ActResApply | ActOptApply | SeqAp | StreamDrop | StreamZip | StreamConcat
                | StreamInterleave | ArraySumAxis | ArrayAxes | ArrayGather | ArrayScatter,
            ) => (&[], true),
            Some(
                Reduce | Fold | Scan | InclusiveScan | ArrayScan | StreamFoldWith | StreamScan,
            ) => (&[(0, 2)], true),
            Some(
                ArrayReduce
                | ArrayReduceAxes
                | ArrayFold
                | ArrayFoldAxes
                | ArrayScanAxis
                | ArrayInclusiveScanAxis
                | StreamFold,
            ) => (&[(1, 2)], true),
            Some(InnerJoin | LeftJoin | RightJoin | FullJoin | SemiJoin | AntiJoin) => {
                (&[(0, 1), (1, 1)], false)
            }
            Some(QuerySort) => (&[(0, 1)], true),
            Some(ResBimap | OptFold) => (&[(0, 1), (1, 1)], true),
            Some(OptOrElse | OptFilter) => (&[(0, 1)], true),
            Some(OptLift2 | ResLift2 | SeqLift2 | ActionLift2) => (&[(0, 2)], false),
            Some(PrefixWindowMap | SuffixWindowMap) => (&[(0, 1)], true),
            Some(ArrayRankMap | SequenceWindowMap | SequenceBlockMap) => (&[(1, 1)], true),
            Some(ArrayWindowMap) => (&[(2, 1)], true),
            Some(StreamUnfold) => (&[(1, 1)], false),
            Some(ArrayZip | ArrayOuter) => (&[(0, 2)], false),
            Some(GroupedReduce) => (&[(0, 1), (1, 1)], true),
            Some(ArrayRankPair) => (&[(1, 2)], false),
            _ => (&[], false),
        };
        TacitOperands {
            callbacks,
            implicit_unary_source,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::builtins::REGISTRY;

    #[test]
    fn tacit_roles_fit_the_registered_ordinary_arities() {
        for spec in REGISTRY {
            let roles = spec.tacit_operands();
            for (i, &(index, arity)) in roles.callbacks.iter().enumerate() {
                assert!(index < spec.arity, "{}", spec.canonical);
                assert!(arity > 0, "{}", spec.canonical);
                assert!(roles.callbacks[..i]
                    .iter()
                    .all(|&(earlier, _)| earlier != index));
            }
            if roles.implicit_unary_source {
                assert!(spec.arity > 1, "{}", spec.canonical);
                assert_eq!(
                    roles.callback_arity(spec.arity - 1),
                    None,
                    "{}",
                    spec.canonical
                );
            }
        }
    }
}
