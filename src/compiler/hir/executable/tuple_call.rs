//! A small, authored tuple application. Each unary stage has its own checked
//! owner and prefix; construction of the entire operand tuple still precedes
//! any stage. No signature alone authorizes a residual callable.
use super::*;

/// Keep the hot call-site descriptor fixed-size. Unused final positions are
/// zero; widths beyond this first cohort decline before evaluation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TuplePlan {
    functions: [FunctionId; 3],
    prefixes: [u8; 3],
    saturated: u8,
    width: u8,
}

impl TuplePlan {
    pub(crate) fn width(self) -> usize {
        usize::from(self.width)
    }

    pub(crate) fn stage(self, index: usize) -> Option<(CapturedTarget, bool)> {
        if index >= self.width() {
            return None;
        }
        Some((
            CapturedTarget {
                function: *self.functions.get(index)?,
                bound: u16::from(*self.prefixes.get(index)?),
            },
            self.saturated & (1 << index) != 0,
        ))
    }

    pub(crate) fn final_target(self) -> Option<CapturedTarget> {
        let (target, saturated) = self.stage(self.width().checked_sub(1)?)?;
        saturated.then_some(target)
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        bindings: &captura::CapturaBindings,
        mut body: impl FnMut(captura::CallableFlow, &Type, bool) -> Option<FunctionId>,
    ) -> Option<Self> {
        let node = source.node(origin);
        let ExprKind::Call(Target::Builtin(CoreOp::ApplyTuple), args) = &node.kind else {
            return None;
        };
        let &[callee, bundle] = args.as_slice() else {
            return None;
        };
        let tuple = source.node(bundle);
        let (ExprKind::Tuple(items), Type::Tuple(types)) = (&tuple.kind, &tuple.ty) else {
            return None;
        };
        if node.lift_mode.is_some() || !(2..=3).contains(&types.len()) || items.len() != types.len()
        {
            return None;
        }
        let flows = bindings.tuple_flows(source, callee, types.len())?;
        let mut signature = &source.node(callee).ty;
        let mut plan = Self {
            functions: [FunctionId(0); 3],
            prefixes: [0; 3],
            saturated: 0,
            width: types.len() as u8,
        };
        for (i, (&item, ty)) in items.iter().zip(types).enumerate() {
            let Type::Fun(input, output) = signature else {
                return None;
            };
            let flow = flows[i]?;
            let descriptor = source.callable_descriptor(flow.body)?;
            let saturated = flow.bound + 1 == flow.arity;
            // A saturated first stage is genuinely staged. Keep the existing
            // inert scalar dyadic prefix-elision lane on its own terms.
            if (i == 0 && !saturated)
                || &source.node(item).ty != ty
                || input.as_ref() != ty
                || !matches!(descriptor.evidence, crate::hir::EvidencePlan::Closed)
            {
                return None;
            }
            let mut declared = &descriptor.declared;
            for _ in 0..flow.bound {
                let Type::Fun(_, rest) = declared else {
                    return None;
                };
                declared = rest;
            }
            if declared != signature {
                return None;
            }
            plan.functions[i] = body(flow, output, saturated)?;
            plan.prefixes[i] = u8::try_from(flow.bound).ok()?;
            if saturated {
                plan.saturated |= 1 << i;
            }
            signature = output;
        }
        (signature == &node.ty).then_some(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocatio_tuple_stage_order_prefix_final_resume_and_arity_are_independent() {
        let syntax = crate::parser::parse(
            r#"make(x:n):n->n->n := \y -> \z -> + (+ x y) z
run(x:n):n := @@ &make (x,4n,5n)
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = super::super::lower::islands(ir).expect("checked staged tuple image");
        super::super::verify::module(ir, &image).unwrap();
        let (index, plan) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, site)| {
                let Callee::StagedTuple(plan) = site.callee else {
                    return None;
                };
                Some((index, plan))
            })
            .expect("three authored stages");
        assert_eq!(plan.width(), 3);
        assert_eq!(plan.saturated, 7);
        let mut swapped = plan;
        swapped.functions.swap(1, 2);
        let bad = [
            swapped,
            TuplePlan {
                prefixes: [0, 1, 0],
                ..plan
            },
            TuplePlan {
                saturated: 3,
                ..plan
            },
            TuplePlan { width: 4, ..plan },
        ];
        for forged in bad {
            image.sites[index].callee = Callee::StagedTuple(forged);
            assert!(super::super::verify::module(ir, &image).is_err());
        }
        image.sites[index].callee = Callee::StagedTuple(plan);
        let instruction = image
            .code
            .iter_mut()
            .find(
                |loc| matches!(loc.op, Instruction::Call { site, .. } if site.0 as usize == index),
            )
            .expect("authored tuple site");
        let Instruction::Call { resume, .. } = &mut instruction.op else {
            unreachable!()
        };
        assert!(resume.is_some());
        *resume = None;
        assert!(super::super::verify::module(ir, &image).is_err());
    }
}
