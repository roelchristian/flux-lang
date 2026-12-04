//! A single nonescaping collector may read one exact immutable stream from
//! its defining ordinary block. No producer or closure escapes that block.
use super::super::{scalar, CoreOp, Origin, MAX_NODES};
use super::{PlanProof, StreamSite};
use crate::{
    hir::{CaptureSite, DirectSlot, ExecutionIr, ExprId, ExprKind, HirProgram, Step, Target},
    types::Type,
};

#[derive(Clone, Copy)]
struct Collector {
    origin: Origin,
    body: ExprId,
    callback: Option<ExprId>,
}

#[derive(Default)]
pub(in super::super) struct ScopedPlans(Option<Collector>);

impl ScopedPlans {
    pub(in super::super) fn derive(
        source: &HirProgram,
        bindings: &super::super::captura::CapturaBindings,
    ) -> Self {
        Self(Self::closed(source, bindings))
    }

    fn closed(
        source: &HirProgram,
        bindings: &super::super::captura::CapturaBindings,
    ) -> Option<Collector> {
        let slots = source.lexical_slots()?;
        if source.arena.len() > MAX_NODES {
            return None;
        }
        let ir = ExecutionIr::from_prepared(source);
        let mut candidate = None;
        for (index, node) in source.arena.iter().enumerate() {
            let scope = ExprId(index);
            let ExprKind::Block {
                suspended: false,
                steps,
                tail: Some(tail),
            } = &node.kind
            else {
                continue;
            };
            let transfer = source.node(*tail);
            let ExprKind::Call(Target::Symbol(consumer), args) = &transfer.kind else {
                continue;
            };
            let [argument] = args.as_slice() else {
                continue;
            };
            let Some((step, definition)) =
                steps.iter().enumerate().find_map(|(i, step)| match step {
                    Step::Define(def) if def.symbol == *consumer && def.formals.len() == 1 => {
                        Some((i, def))
                    }
                    _ => None,
                })
            else {
                continue;
            };
            let Some(terminal) = ir.kernel_call(definition.body) else {
                continue;
            };
            if terminal.operation() != CoreOp::StreamCollect {
                continue;
            }
            let [load] = terminal.operands() else {
                return None;
            };
            let ExprKind::Load(symbol) = source.node(*load).kind else {
                return None;
            };
            let defining_layout = slots.block(scope)?;
            let captured = slots.binding(symbol)?;
            let callee = slots.binding(*consumer)?;
            let producer = steps.iter().find_map(|step| match step {
                Step::Define(def) if def.symbol == symbol && def.formals.is_empty() => {
                    Some(def.body)
                }
                Step::Evaluate {
                    binding: Some(bound),
                    body,
                } if *bound == symbol => Some(*body),
                _ => None,
            })?;
            let Type::Fun(input, output) = &definition.scheme.ty else {
                return None;
            };
            let origin = Origin::Scoped {
                scope,
                step: u32::try_from(step).ok()?,
            };
            let desc = source.callable_descriptor(definition.body)?;
            if candidate.is_some()
                || captured.layout != defining_layout
                || callee.layout != defining_layout
                || slots.read(*tail) != Some(DirectSlot::Current(callee.index))
                || slots.read(*load).is_some()
                || source
                    .with_capture_plan(CaptureSite::CallableBody(definition.body), |captures| {
                        captures.binary_search(&symbol).is_ok()
                    })
                    != Some(true)
                || !definition.scheme.vars.is_empty()
                || !definition.scheme.constraints.is_empty()
                || !definition.scheme.row_lacks.is_empty()
                || desc.open_rows
                || desc.shape_contract.is_some()
                || !matches!(desc.evidence, crate::hir::EvidencePlan::Closed)
                || desc.declared != definition.scheme.ty
                || &source.node(*argument).ty != input.as_ref()
                || transfer
                    .callee_type
                    .as_ref()
                    .is_some_and(|ty| ty != &desc.declared)
                || &transfer.ty != output.as_ref()
                || output.as_ref() != terminal.result()
                || transfer.lift_mode.is_some()
                || terminal.lift().is_some()
                || source.node(producer).ty != source.node(*load).ty
            {
                return None;
            }
            scalar(input)?;
            let element = source.node(*load).ty.stream_element()?;
            scalar(element)?;
            if !matches!(output.as_ref(), Type::Seq(item) if item.as_ref() == element) {
                return None;
            }
            let PlanProof {
                callbacks,
                callback,
                ..
            } = StreamSite::owned_plan(source, producer, bindings, &Some, true)?;
            if callbacks > 1 {
                return None;
            }
            candidate = Some((
                *consumer,
                *tail,
                Collector {
                    origin,
                    body: definition.body,
                    callback,
                },
            ));
        }
        let (consumer, tail, plan) = candidate?;
        // This one direct call follows the block's authored publications.
        // A second ingress or a reference could let the same function outlive
        // that frame. Do not try to infer it from a function value.
        let has_other_ingress =
            source
                .arena
                .iter()
                .enumerate()
                .any(|(index, node)| match &node.kind {
                    ExprKind::Load(symbol)
                    | ExprKind::Reference(
                        Target::Symbol(symbol) | Target::NominalContext(_, symbol),
                    )
                    | ExprKind::Call(Target::NominalContext(_, symbol), _) => *symbol == consumer,
                    ExprKind::Call(Target::Symbol(symbol), _) => {
                        *symbol == consumer && ExprId(index) != tail
                    }
                    _ => false,
                });
        (!has_other_ingress).then_some(plan)
    }

    pub(in super::super) fn callback_at(
        &self,
        owner: Option<(Origin, ExprId)>,
        id: ExprId,
    ) -> Option<Option<ExprId>> {
        let plan = self.0?;
        (owner == Some((plan.origin, plan.body)) && id == plan.body).then_some(plan.callback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::executable::{lower, verify, Binding, Instruction};
    use crate::{parser, semantic};

    const SCOPED: &str = include_str!("../../../../../benchmarks/fluxus_b08/scoped-captured.flx");

    #[test]
    fn scoped_stream_proof_rejects_substituting_the_same_typed_sibling() {
        let syntax = parser::parse(SCOPED).unwrap();
        let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let source = ir.program();
        let bindings = crate::hir::executable::captura::CapturaBindings::new(source, true);
        let plan = ScopedPlans::derive(source, &bindings).0.unwrap();
        let Origin::Scoped { scope, .. } = plan.origin else {
            unreachable!()
        };
        let ExprKind::Block { steps, .. } = &source.node(scope).kind else {
            unreachable!()
        };
        let sibling = steps
            .iter()
            .filter_map(|step| match step {
                Step::Define(def) if def.formals.is_empty() => Some((def.symbol, def.body)),
                Step::Evaluate {
                    binding: Some(symbol),
                    body,
                } => Some((*symbol, *body)),
                _ => None,
            })
            .find(|&(_, body)| {
                source.node(body).span.start
                    == SCOPED.find("stream.map &add (stream.range (+").unwrap()
            })
            .unwrap();
        let [load] = ir.kernel_call(plan.body).unwrap().operands() else {
            unreachable!()
        };
        assert_eq!(source.node(*load).ty, source.node(sibling.1).ty);
        let mut image = lower::actions_with_imports(ir, Vec::new()).unwrap();
        verify::module_with_local_streams(ir, &image).unwrap();
        assert!(verify::module(ir, &image).is_err());
        let read = image
            .code
            .iter()
            .position(|loc| {
                loc.source == *load
                    && matches!(
                        loc.op,
                        Instruction::Read {
                            binding: Binding::Capture { .. },
                            ..
                        }
                    )
            })
            .unwrap();
        let original = image.code[read].op.clone();
        let Instruction::Read {
            dest,
            binding: Binding::Capture { slot, symbol },
        } = original.clone()
        else {
            unreachable!()
        };
        assert_ne!(sibling.0, symbol);
        image.code[read].op = Instruction::Read {
            dest,
            binding: Binding::Capture {
                slot,
                symbol: sibling.0,
            },
        };
        assert!(verify::module_with_local_streams(ir, &image).is_err());
        image.code[read].op = original;
        verify::module_with_local_streams(ir, &image).unwrap();
    }

    #[test]
    fn escaped_consumer_other_ingress_and_stacked_maps_are_not_capture_proofs() {
        for source in [
            SCOPED.replace("read_stored 0n", "callee := &read_stored\n    @ callee 0n"),
            SCOPED.replace(
                "read_stored 0n",
                "first := read_stored 0n\n    read_stored 1n",
            ),
            SCOPED.replace(
                "stream.range start 2n",
                "stream.map &add (stream.range start 2n)",
            ),
        ] {
            let syntax = parser::parse(&source).unwrap();
            let checked = semantic::prepare(&syntax, semantic::Mode::Script).unwrap();
            let ir = checked.execution_ir();
            let bindings =
                crate::hir::executable::captura::CapturaBindings::new(ir.program(), true);
            assert!(
                ScopedPlans::derive(ir.program(), &bindings).0.is_none(),
                "{source}"
            );
        }
    }
}
