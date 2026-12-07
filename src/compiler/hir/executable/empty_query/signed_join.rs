//! Query joins retain both independently proved input plans and their row guarantees.
use super::*;
use crate::{
    hir::{validate, NativeKernelSite},
    types::Class,
};

mod ordinary;
pub(super) use ordinary::OrdinaryQueries;
pub(crate) use ordinary::{
    admit_closed_query_construction, closed_query_row, OrdinaryQueryCall, OrdinaryQueryLink,
    OrdinaryQueryPlan,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueryJoinInput {
    Ordinary(OrdinaryQueryPlan),
    Signed(EmptyQueryPlan),
}

impl QueryJoinInput {
    pub(crate) fn table_class(self) -> QueryTableClass {
        match self {
            Self::Ordinary(_) => QueryTableClass::Closed,
            Self::Signed(proof) => proof.output_class,
        }
    }

    fn depth(self) -> usize {
        match self {
            Self::Ordinary(proof) => proof.depth,
            Self::Signed(proof) => proof.depth,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EmptyQueryJoin {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) inputs: [QueryJoinInput; 2],
    pub(crate) mappers: [EmptyQueryMapper; 2],
    pub(crate) depth: usize,
    pub(crate) output_class: QueryTableClass,
}

pub(crate) struct QueryJoinSite {
    pub(crate) operation: CoreOp,
    pub(crate) inputs: [ExprId; 2],
    pub(crate) callbacks: [ExprId; 2],
}

impl QueryJoinSite {
    pub(crate) fn check(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        let call = ir.kernel_call(origin)?;
        let operation = call.operation();
        if !matches!(
            operation,
            CoreOp::QueryJoin | CoreOp::QueryLeft | CoreOp::QuerySemi | CoreOp::QueryAnti
        ) {
            return None;
        }
        let [left_key, right_key, left, right] = call.operands() else {
            return None;
        };
        let source = ir.program();
        if !fixed_query_in(source, &source.node(*left).ty)
            || !fixed_query_in(source, &source.node(*right).ty)
            || !fixed_query_in(source, call.result())
        {
            return None;
        }
        admit_closed_query_construction(ir, origin)
            .or_else(|| NativeKernelSite::admit_typed_deferred(ir, origin, Default::default()))?;
        let Type::Fun(_, key) = &source.node(*left_key).ty else {
            return None;
        };
        let checked_types = [left_key, right_key, left, right].map(|id| &source.node(*id).ty);
        (call.schema() == Some(&source.instance_schema(call.result())?)
            && validate::closed_capability(source, Class::Hash, key)
            && validate::deferred_signature(Some(source), operation, &checked_types, call.result()))
        .then_some(Self {
            operation,
            inputs: [*left, *right],
            callbacks: [*left_key, *right_key],
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct JoinStage {
    pub(super) right: ExprId,
    operation: CoreOp,
    mappers: [EmptyQueryMapper; 2],
    pub(super) references: [Option<(ExprId, ExprId)>; 2],
    accepts_absent: [bool; 2],
    symbolic_output: bool,
    ordinary: [Option<OrdinaryQueryPlan>; 2],
}

impl JoinStage {
    pub(super) fn prove(
        self,
        origin: ExprId,
        left: ExprId,
        values: &HashMap<ExprId, EmptyQueryPlan>,
    ) -> Option<EmptyQueryJoin> {
        let input = |index: usize, operand| match values.get(&operand) {
            Some(plan)
                if plan.output_class != QueryTableClass::AbsentOptionals
                    || self.accepts_absent[index] =>
            {
                Some(QueryJoinInput::Signed(*plan))
            }
            Some(_) => None,
            None => self.ordinary[index].map(QueryJoinInput::Ordinary),
        };
        let inputs = [input(0, left)?, input(1, self.right)?];
        if inputs
            .iter()
            .all(|input| matches!(input, QueryJoinInput::Ordinary(_)))
        {
            return None;
        }
        // An empty result guarantee never suppresses either branch or key
        // demand. The ordinary Join cursor still determines evaluation order.
        let [left, right] = inputs.map(QueryJoinInput::table_class);
        let output_class = if left == QueryTableClass::Empty
            || right == QueryTableClass::Empty
                && matches!(self.operation, CoreOp::QueryJoin | CoreOp::QuerySemi)
        {
            QueryTableClass::Empty
        } else if self.symbolic_output {
            QueryTableClass::AbsentOptionals
        } else {
            QueryTableClass::Closed
        };
        Some(EmptyQueryJoin {
            origin,
            operation: self.operation,
            inputs,
            mappers: self.mappers,
            depth: inputs[0].depth().max(inputs[1].depth()).checked_add(1)?,
            output_class,
        })
    }
}

pub(super) fn stage(
    ir: ExecutionIr<'_>,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
    ordinary: &mut OrdinaryQueries,
) -> Option<QueryStage> {
    let site = QueryJoinSite::check(ir, origin)?;
    let source = ir.program();
    let [left_key, right_key] = site.callbacks;
    let [(left_reference, left_mapper), (right_reference, right_mapper)] = [
        checked_mapper(source, bindings, left_key)?,
        checked_mapper(source, bindings, right_key)?,
    ];
    let mappers = [left_mapper, right_mapper];
    let references =
        [(left_key, left_reference), (right_key, right_reference)].map(|(operand, reference)| {
            source
                .node(operand)
                .ty
                .find_map(Type::variable_id)
                .is_some()
                .then_some((operand, reference))
        });
    let accepts_absent = std::array::from_fn(|index| {
        references[index].is_none()
            || absent_filter::checked_live_mapper(source, site.operation, mappers[index])
    });
    let symbolic_output = source.node(origin).ty.find_map(Type::variable_id).is_some();
    let [left, right] = site.inputs;
    Some(QueryStage {
        input: left,
        kind: QueryStageKind::Join(JoinStage {
            right,
            operation: site.operation,
            mappers,
            references,
            accepts_absent,
            symbolic_output,
            ordinary: site.inputs.map(|id| ordinary.prove(ir, bindings, id)),
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_joins_bind_both_operand_proofs_and_key_callables() {
        let syntax = crate::parser::parse(include_str!(
            "../../../../../tests/fixtures/consummatio/symbolic-query-join-branches.flx"
        ))
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = lower::actions_with_seeded_choices(ir).expect("verified joined plans");
        verify::module_with_seeded_choices(ir, &image).unwrap();
        let join = |operation| {
            image
                .empty_query_joins
                .iter()
                .copied()
                .enumerate()
                .find(|(_, join)| join.operation == operation)
                .unwrap()
        };
        let (_, mixed) = join(CoreOp::QueryJoin);
        let (_, inherited) = join(CoreOp::QuerySemi);
        let (_, nested) = join(CoreOp::QueryAnti);
        let (slot, independent) = join(CoreOp::QueryLeft);
        assert!(matches!(
            mixed.inputs,
            [
                QueryJoinInput::Signed(_),
                QueryJoinInput::Ordinary(OrdinaryQueryPlan { depth: 1, .. })
            ]
        ));
        assert!(matches!(nested.inputs[0], QueryJoinInput::Signed(plan)
            if plan.source == inherited.origin && plan.anchor == QueryPlanAnchor::Join));
        let [QueryJoinInput::Signed(left), QueryJoinInput::Signed(right)] = independent.inputs
        else {
            panic!("both independent Source proofs");
        };
        assert_ne!(left.source, right.source);
        for forged in [
            EmptyQueryJoin {
                operation: CoreOp::QueryJoin,
                ..independent
            },
            EmptyQueryJoin {
                origin: mixed.origin,
                ..independent
            },
            EmptyQueryJoin {
                inputs: [independent.inputs[1], independent.inputs[0]],
                ..independent
            },
            EmptyQueryJoin {
                inputs: mixed.inputs,
                ..independent
            },
            EmptyQueryJoin {
                mappers: [independent.mappers[1], independent.mappers[0]],
                ..independent
            },
            EmptyQueryJoin {
                depth: independent.depth + 1,
                ..independent
            },
            EmptyQueryJoin {
                output_class: QueryTableClass::AbsentOptionals,
                ..independent
            },
        ] {
            image.empty_query_joins[slot] = forged;
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
        image.empty_query_joins[slot] = independent;
        verify::module_with_seeded_choices(ir, &image).unwrap();
    }
}
