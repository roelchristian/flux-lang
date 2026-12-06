//! Checked operand roles for first-class collection demands.
use super::*;
use crate::hir::TableSchema;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CollectionReference {
    StreamCollect,
    QueryTerminal(CoreOp),
    SeqBind,
    SequenceApplicative,
    ContextTraversal(CoreOp, crate::core::operation::TraversalShape),
    NominalStructure(CoreOp),
    StructuralFold(CoreOp),
    OrderedTraversal(CoreOp),
    PartialContext(CoreOp),
    Numerical(CoreOp),
    Spectral,
    SequenceReduction(CoreOp),
    AxisReduction(CoreOp),
    Pairwise(CoreOp),
    CellMap(CoreOp),
    RankPair,
    Join(CoreOp),
    Filter(FilterMode),
    TableSelect,
    RecordUpdate { optional: bool },
    Sort(CoreOp),
    Group(CoreOp),
    GroupSummary(CoreOp),
    TableReshape(CoreOp),
    WindowMap(CoreOp),
    WindowColumn(CoreOp),
}

impl CollectionReference {
    pub(crate) fn admit(
        program: &HirProgram,
        operation: CoreOp,
        signature: &Type,
        schema: Option<&TableSchema>,
        owner: Option<&Definition>,
    ) -> Option<Self> {
        if !SequenceReductionSite::supports(operation, true)
            && !matches!(
                operation,
                CoreOp::StreamCollect
                    | CoreOp::QueryMaterialize
                    | CoreOp::QueryProfile
                    | CoreOp::SeqBind
                    | CoreOp::SeqAp
                    | CoreOp::SeqLift2
                    | CoreOp::OptTraverse
                    | CoreOp::ResTraverse
                    | CoreOp::SeqTraverse
                    | CoreOp::OptCollect
                    | CoreOp::ResCollect
                    | CoreOp::SeqCollect
                    | CoreOp::ContextTraverse
                    | CoreOp::ContextCollect
                    | CoreOp::Fold
                    | CoreOp::Scan
                    | CoreOp::Filter
                    | CoreOp::DropNa
                    | CoreOp::TableSelect
                    | CoreOp::RecOver
                    | CoreOp::RecOverSome
                    | CoreOp::SortAsc
                    | CoreOp::SortDesc
                    | CoreOp::ArrayGrade
                    | CoreOp::ArrayZip
                    | CoreOp::ArrayOuter
                    | CoreOp::ArrayRankMap
                    | CoreOp::ArrayWindowMap
                    | CoreOp::ArrayRankPair
                    | CoreOp::TableExplode
                    | CoreOp::TableUnpivot
                    | CoreOp::TablePivot
            )
            && !PartialContextSite::supports(operation)
            && !NumericalSite::supports(operation)
            && !SpectralSite::supports(operation)
            && !AxisReductionSite::supports(operation, None)
            && !JoinSite::supports(operation, true)
            && !GroupSite::supports(operation)
            && !operation.grouped_summary()
            && !WindowMapSite::supports(operation)
            && !WindowColumnSite::supports(operation)
        {
            return None;
        }
        let needs_layout = operation.grouped_summary()
            || matches!(
                operation,
                CoreOp::Aggregate
                    | CoreOp::GroupedReduce
                    | CoreOp::TableSelect
                    | CoreOp::TableExplode
                    | CoreOp::TableUnpivot
                    | CoreOp::TablePivot
            );
        if schema.is_some() || needs_layout {
            let expected = program.instance_schema(signature)?;
            if schema.is_some_and(|layout| layout != expected.as_ref()) {
                return None;
            }
        }
        let arity = crate::builtins::for_operation(operation)?.arity;
        let mut operands = [signature; 6];
        let operands = operands.get_mut(..arity)?;
        let mut output = signature;
        for operand in operands.iter_mut() {
            let Type::Fun(input, residual) = output else {
                return None;
            };
            *operand = input;
            output = residual;
        }
        if schema.is_none()
            && super::super::validate::authored_structure_method(
                program,
                (operation, None),
                operands,
                output,
            )
            .is_some()
        {
            return Some(Self::NominalStructure(operation));
        }
        if schema.is_none()
            && output.nominal_parts().is_some_and(|(owner, _)| {
                OrderedTraversalSite::checked_signature(
                    program,
                    (operation, owner),
                    operands,
                    output,
                )
                .is_some_and(|shape| {
                    !matches!(shape, crate::core::operation::TraversalShape::Abstract(_))
                })
            })
        {
            return Some(Self::OrderedTraversal(operation));
        }
        match (operation, operands) {
            (CoreOp::LinEigshApply, operands) if schema.is_none() => {
                SpectralSite::checked_signature(operands, output).then_some(Self::Spectral)
            }
            (CoreOp::StreamCollect, [input]) => {
                StreamSite::collect_signature(input, output).then_some(Self::StreamCollect)
            }
            (CoreOp::QueryMaterialize | CoreOp::QueryProfile, [input]) => {
                QuerySite::terminal_signature(operation, input, output)
                    .then_some(Self::QueryTerminal(operation))
            }
            (CoreOp::SeqBind, [callback, source]) => {
                SeqBindSite::checked_signature(callback, source, output).then_some(Self::SeqBind)
            }
            (CoreOp::Fold | CoreOp::Scan, [callback, seed, source])
                if StructuralFoldSite::checked_signature(
                    operation, callback, seed, source, output,
                )
                .is_some_and(|shape| {
                    !matches!(shape, crate::core::operation::TraversalShape::Abstract(_))
                }) =>
            {
                Some(Self::StructuralFold(operation))
            }
            (CoreOp::SeqAp | CoreOp::SeqLift2, operands) => {
                SequenceApplicativeSite::checked_signature(operation, operands, output)
                    .then_some(Self::SequenceApplicative)
            }
            (
                CoreOp::OptTraverse | CoreOp::ResTraverse | CoreOp::SeqTraverse,
                [callback, source],
            ) => ContextTraversalSite::checked_signature(operation, callback, source, output)
                .map(|shape| Self::ContextTraversal(operation, shape)),
            (_, operands) if PartialContextSite::supports(operation) => {
                PartialContextSite::checked_signature(operation, operands, output)
                    .then_some(Self::PartialContext(operation))
            }
            (_, operands) if NumericalSite::supports(operation) => {
                NumericalSite::checked_signature(operation, operands, output)
                    .then_some(Self::Numerical(operation))
            }
            (_, operands) if WindowMapSite::supports(operation) => {
                WindowMapSite::checked_signature(operation, operands, output)
                    .then_some(Self::WindowMap(operation))
            }
            (_, operands) if WindowColumnSite::supports(operation) => {
                WindowColumnSite::checked_signature(operation, operands, output, owner)?;
                Some(Self::WindowColumn(operation))
            }
            (CoreOp::ArrayZip | CoreOp::ArrayOuter, [callback, left, right]) => {
                PairwiseSite::checked_signature(callback, (left, right), output)?;
                Some(Self::Pairwise(operation))
            }
            (CoreOp::ArrayRankMap | CoreOp::ArrayWindowMap, operands) => {
                CellMapSite::checked_signature(operation, operands, output)?;
                Some(Self::CellMap(operation))
            }
            (CoreOp::ArrayRankPair, operands) => {
                (MultiInputSite::checked_signature(operation, operands, output)? == 2)
                    .then_some(Self::RankPair)
            }
            (CoreOp::Filter | CoreOp::DropNa, [predicate, source]) => {
                FilterSite::checked_signature(operation, predicate, source, output)
                    .map(Self::Filter)
            }
            (CoreOp::TableSelect, [callback, source]) => {
                TableSelectSite::checked_signature(callback, source, output)
                    .then_some(Self::TableSelect)
            }
            (CoreOp::RecOver | CoreOp::RecOverSome, [lens, callback, source]) => {
                RecordUpdateSite::checked_signature(
                    program,
                    operation,
                    &[*lens, *callback, *source],
                    output,
                )
                .map(|optional| Self::RecordUpdate { optional })
            }
            (CoreOp::SortAsc | CoreOp::SortDesc | CoreOp::ArrayGrade, [selector, source]) => {
                SortSite::checked_signature(operation, selector, source, output)
                    .then_some(Self::Sort(operation))
            }
            (CoreOp::TableExplode | CoreOp::TableUnpivot | CoreOp::TablePivot, operands) => {
                TableReshapeSite::checked_signature(operation, operands, output, owner)
                    .then_some(Self::TableReshape(operation))
            }
            (_, operands) if GroupSite::supports(operation) => {
                GroupSite::checked_signature(operation, operands, output, owner, None)
                    .then_some(Self::Group(operation))
            }
            (_, operands) if operation.grouped_summary() => {
                GroupSummarySite::checked_signature(operation, operands, output, owner)
                    .then_some(Self::GroupSummary(operation))
            }
            (_, [reducer, source])
                if SequenceReductionSite::checked_signature(operation, reducer, source, output) =>
            {
                Some(Self::SequenceReduction(operation))
            }
            (_, operands) if JoinSite::checked_signature(operation, operands, output) => {
                Some(Self::Join(operation))
            }
            (_, operands) => AxisReductionSite::checked_signature(operation, operands, output)
                .then_some(Self::AxisReduction(operation)),
        }
    }
}
