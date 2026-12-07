//! Query joins retain two independently proved, closed input plans.
use super::*;
use crate::{
    hir::{validate, NativeKernelSite},
    types::Class,
};

mod ordinary;
pub(super) use ordinary::OrdinaryQueries;
pub(crate) use ordinary::{OrdinaryQueryCall, OrdinaryQueryLink, OrdinaryQueryPlan};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueryJoinInput {
    Ordinary(OrdinaryQueryPlan),
    Signed(EmptyQueryPlan),
}

impl QueryJoinInput {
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
        if !fixed_query(&source.node(*left).ty)
            || !fixed_query(&source.node(*right).ty)
            || !fixed_query(call.result())
        {
            return None;
        }
        NativeKernelSite::admit_deferred_constructor(ir, origin)?;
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

fn closed_query_source(ir: ExecutionIr<'_>, origin: ExprId) -> bool {
    let Some(call) = ir.kernel_call(origin) else {
        return false;
    };
    let [operand] = call.operands() else {
        return false;
    };
    let source = ir.program();
    let Type::Table(row) = &source.node(*operand).ty else {
        return false;
    };
    call.operation() == CoreOp::QueryFrom
        && fixed_query(call.result())
        && call
            .result()
            .query_row()
            .is_some_and(|actual| equivalent_type(row, actual))
        && call.schema() == source.instance_schema(call.result()).as_ref()
        && NativeKernelSite::admit_deferred_constructor(ir, origin).is_some()
}

#[derive(Clone, Copy)]
pub(super) struct JoinStage {
    pub(super) right: ExprId,
    operation: CoreOp,
    mappers: [EmptyQueryMapper; 2],
    ordinary: [Option<OrdinaryQueryPlan>; 2],
}

impl JoinStage {
    pub(super) fn prove(
        self,
        origin: ExprId,
        left: ExprId,
        values: &HashMap<ExprId, EmptyQueryPlan>,
    ) -> Option<EmptyQueryJoin> {
        let input = |operand, ordinary: Option<OrdinaryQueryPlan>| match values.get(&operand) {
            Some(plan) if plan.output_class != QueryTableClass::AbsentOptionals => {
                Some(QueryJoinInput::Signed(*plan))
            }
            Some(_) => None,
            None => ordinary.map(QueryJoinInput::Ordinary),
        };
        let inputs = [
            input(left, self.ordinary[0])?,
            input(self.right, self.ordinary[1])?,
        ];
        if inputs
            .iter()
            .all(|input| matches!(input, QueryJoinInput::Ordinary(_)))
        {
            return None;
        }
        Some(EmptyQueryJoin {
            origin,
            operation: self.operation,
            inputs,
            mappers: self.mappers,
            depth: inputs[0].depth().max(inputs[1].depth()).checked_add(1)?,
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
    let mappers = [
        checked_mapper(source, bindings, site.callbacks[0])?.1,
        checked_mapper(source, bindings, site.callbacks[1])?.1,
    ];
    let [left, right] = site.inputs;
    Some(QueryStage {
        input: left,
        kind: QueryStageKind::Join(JoinStage {
            right,
            operation: site.operation,
            mappers,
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
        ] {
            image.empty_query_joins[slot] = forged;
            assert!(verify::module_with_seeded_choices(ir, &image).is_err());
        }
        image.empty_query_joins[slot] = independent;
        verify::module_with_seeded_choices(ir, &image).unwrap();
    }
}
