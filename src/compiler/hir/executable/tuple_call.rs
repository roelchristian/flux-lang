//! An authored tuple application binds each stage to a checked callable and
//! prefix. Construction of the entire operand tuple precedes every stage.
use super::*;

/// Keep the call-site descriptor fixed-size. A wide application can reuse
/// one owner when all preceding operands only extend its bound prefix.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TuplePlan {
    Dynamic {
        width: u16,
    },

    StreamFold {
        operation: CoreOp,
        prefix: u8,
        width: u8,
    },
    Staged {
        functions: [FunctionId; 3],
        prefixes: [u8; 3],
        saturated: u8,
        width: u8,
    },
    Saturating {
        target: CapturedTarget,
        width: u16,
        startup_factory: bool,
    },
}

impl TuplePlan {
    pub(crate) fn is_dynamic_pair(self) -> bool {
        matches!(self, Self::Dynamic { width: 2 })
    }

    pub(crate) fn width(self) -> usize {
        match self {
            Self::Staged { width, .. } | Self::StreamFold { width, .. } => usize::from(width),
            Self::Saturating { width, .. } | Self::Dynamic { width } => usize::from(width),
        }
    }

    pub(super) fn owns_native_demand(self) -> bool {
        matches!(self, Self::Dynamic { .. })
            || matches!(self, Self::StreamFold { prefix, width, .. } if prefix.checked_add(width) == Some(3))
    }

    pub(super) fn owners(self) -> [Option<FunctionId>; 3] {
        match self {
            Self::Staged { .. } => {
                std::array::from_fn(|i| self.stage(i).map(|(target, _)| target.function))
            }
            Self::Saturating { target, .. } => [Some(target.function), None, None],
            Self::StreamFold { .. } | Self::Dynamic { .. } => [None; 3],
        }
    }

    pub(crate) fn stage(self, index: usize) -> Option<(CapturedTarget, bool)> {
        if index >= self.width() {
            return None;
        }
        match self {
            Self::Staged {
                functions,
                prefixes,
                saturated,
                ..
            } => Some((
                CapturedTarget {
                    function: *functions.get(index)?,
                    bound: u16::from(*prefixes.get(index)?),
                },
                saturated & (1 << index) != 0,
            )),
            Self::StreamFold { .. } | Self::Dynamic { .. } => None,
            Self::Saturating { target, width, .. } => Some((
                CapturedTarget {
                    bound: target.bound.checked_add(index as u16)?,
                    ..target
                },
                index + 1 == usize::from(width),
            )),
        }
    }

    pub(super) fn transfers_call(self) -> bool {
        matches!(self, Self::Dynamic { .. }) || self.final_target().is_some()
    }

    pub(crate) fn final_target(self) -> Option<CapturedTarget> {
        let (target, saturated) = self.stage(self.width().checked_sub(1)?)?;
        saturated.then_some(target)
    }

    pub(super) fn admit(
        source: &HirProgram,
        origin: ExprId,
        bindings: &captura::CapturaBindings,
        complete: bool,
        body: impl FnMut(captura::CallableFlow) -> Option<FunctionId>,
    ) -> Option<Self> {
        Self::admit_specialized(source, origin, bindings, complete, body).or_else(|| {
            complete
                .then(|| Self::admit_dynamic(source, origin))
                .flatten()
        })
    }

    pub(super) fn initializer_factory(
        source: &HirProgram,
        owner: Origin,
        origin: ExprId,
        body: impl FnOnce(ExprId) -> Option<FunctionId>,
    ) -> Option<Self> {
        if !matches!(owner, Origin::Initializer { .. }) {
            return None;
        }
        let definition = owner.definition(source)?;
        if definition.body != origin {
            return None;
        }
        let factory = scalar_evidence::closure_factory(source, definition)?;
        Some(Self::Saturating {
            target: CapturedTarget {
                function: body(factory.returned)?,
                bound: 0,
            },
            width: u16::try_from(factory.arguments.len()).ok()?,
            startup_factory: true,
        })
    }

    fn admit_dynamic(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let node = source.node(origin);
        let ExprKind::Call(Target::Builtin(CoreOp::ApplyTuple), operands) = &node.kind else {
            return None;
        };
        let [callee, bundle] = operands.as_slice() else {
            return None;
        };
        let Type::Tuple(types) = &source.node(*bundle).ty else {
            return None;
        };
        if node.lift_mode.is_some() || types.len() < 2 {
            return None;
        }
        let width = u16::try_from(types.len()).ok()?;
        let mut residual = &source.node(*callee).ty;
        for item in types {
            let Type::Fun(input, output) = residual else {
                return None;
            };
            if !equivalent_type(input, item) {
                return None;
            }
            residual = output;
        }
        equivalent_type(residual, &node.ty).then_some(Self::Dynamic { width })
    }

    fn admit_specialized(
        source: &HirProgram,
        origin: ExprId,
        bindings: &captura::CapturaBindings,
        complete: bool,
        mut body: impl FnMut(captura::CallableFlow) -> Option<FunctionId>,
    ) -> Option<Self> {
        let node = source.node(origin);
        let ExprKind::Call(Target::Builtin(CoreOp::ApplyTuple), args) = &node.kind else {
            return None;
        };
        let &[callee, bundle] = args.as_slice() else {
            return None;
        };
        let tuple = source.node(bundle);
        let Type::Tuple(types) = &tuple.ty else {
            return None;
        };
        if node.lift_mode.is_some() || types.len() < 2 {
            return None;
        }
        let mut signature = &source.node(callee).ty;
        if complete && types.len() <= 3 {
            if let Some((operation, prefix)) = Self::fold_producer(source, bindings, callee) {
                let width = types.len() as u8;
                let mut residual = signature;
                if prefix + width > 3 {
                    return None;
                }
                for item in types {
                    let Type::Fun(input, output) = residual else {
                        return None;
                    };
                    if !equivalent_type(item, input) {
                        return None;
                    }
                    residual = output;
                }
                return equivalent_type(residual, &node.ty).then_some(Self::StreamFold {
                    operation,
                    prefix,
                    width,
                });
            }
        }
        let ExprKind::Tuple(items) = &tuple.kind else {
            return None;
        };
        if items.len() != types.len() {
            return None;
        }
        if types.len() > 3 {
            if !complete {
                return None;
            }
            let width = u16::try_from(types.len()).ok()?;
            let [Some(flow), None] = bindings.application_flows(source, callee)? else {
                return None;
            };
            let descriptor = source.callable_descriptor(flow.body)?;
            if flow.bound.checked_add(width)? != flow.arity
                || descriptor.shape_contract.is_some()
                || !matches!(descriptor.evidence, crate::hir::EvidencePlan::Closed)
                || !equivalent_type(residual_type(&descriptor.declared, flow.bound)?, signature)
            {
                return None;
            }
            for (&item, ty) in items.iter().zip(types) {
                let Type::Fun(input, output) = signature else {
                    return None;
                };
                if !equivalent_type(&source.node(item).ty, ty) || !equivalent_type(input, ty) {
                    return None;
                }
                signature = output;
            }
            if !equivalent_type(signature, &node.ty)
                || !equivalent_type(signature, &source.node(flow.body).ty)
            {
                return None;
            }
            return Some(Self::Saturating {
                target: CapturedTarget {
                    function: body(flow)?,
                    bound: flow.bound,
                },
                width,
                startup_factory: false,
            });
        }

        let flows = bindings.tuple_flows(source, callee, types.len())?;
        let mut functions = [FunctionId(0); 3];
        let mut prefixes = [0; 3];
        let mut saturations = 0;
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
            if residual_type(&descriptor.declared, flow.bound)? != signature
                || saturated && &source.node(flow.body).ty != output.as_ref()
            {
                return None;
            }
            functions[i] = body(flow)?;
            prefixes[i] = u8::try_from(flow.bound).ok()?;
            if saturated {
                saturations |= 1 << i;
            }
            signature = output;
        }
        (signature == &node.ty).then_some(Self::Staged {
            functions,
            prefixes,
            saturated: saturations,
            width: types.len() as u8,
        })
    }
    fn fold_producer(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        mut callee: ExprId,
    ) -> Option<(CoreOp, u8)> {
        let mut prefix = 0;
        for _ in 0..32 {
            let node = source.node(callee);
            match &node.kind {
                ExprKind::Load(symbol) => callee = bindings.immutable_value(*symbol)?,
                ExprKind::Call(Target::Builtin(CoreOp::Apply), operands) if prefix < 2 => {
                    let [producer, _] = operands.as_slice() else {
                        return None;
                    };
                    callee = *producer;
                    prefix += 1;
                }
                ExprKind::Reference(Target::Builtin(operation)) => {
                    StreamSite::fold_reference(*operation, &node.ty)?;
                    return Some((*operation, prefix));
                }
                _ => return None,
            }
        }
        None
    }
}

fn residual_type(mut declared: &Type, bound: u16) -> Option<&Type> {
    for _ in 0..bound {
        let Type::Fun(_, rest) = declared else {
            return None;
        };
        declared = rest;
    }
    Some(declared)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::NativeKernelSite;

    #[test]
    fn dynamic_tuple_verifies_bundle_width_and_result_type() {
        let source = "pair(f:z -> z -> z, args:(z,z)):z := @@ f args\nadd(a:z,b:z):z := + a b\nresult := pair &add (1z, 2z)\n! =>\n    0n\n";
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        verify::module(ir, &image).unwrap();
        let index = image
            .sites
            .iter()
            .position(|site| site.callee == Callee::StagedTuple(TuplePlan::Dynamic { width: 2 }))
            .unwrap();
        image.sites[index].callee = Callee::StagedTuple(TuplePlan::Dynamic { width: 3 });
        assert!(verify::module(ir, &image).is_err());
        image.sites[index].callee = Callee::StagedTuple(TuplePlan::Dynamic { width: 2 });
        let pc = image.code.iter().position(|instruction| {
            matches!(instruction.op, Instruction::Call { site, .. } if site.0 as usize == index)
        }).unwrap();
        let origin = image.code[pc].source;
        let mut forged = ir.program().clone();
        forged.arena[origin.0].ty = Type::Prim(Prim::B);
        let bindings = captura::CapturaBindings::new(&forged, true);
        assert!(TuplePlan::admit(&forged, origin, &bindings, true, |_| None).is_none());
        image.code[pc + 1].op = Instruction::Finish(Reg(u32::MAX));
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn stream_fold_tuple_verifies_the_producer_prefix_and_return() {
        let source = "<< stream\nadd(acc:n,x:n):n := + acc x\nfold : n -> (n -> n -> n) -> stream[n] -> n := &stream.fold\nfrom_zero := @ fold 0n\nplan := stream.range 1n 2n\nresult := @@ from_zero (&add, plan)\n! =>\n    0n\n";
        let syntax = crate::parser::parse(source).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        verify::module(ir, &image).unwrap();
        let (index, plan) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, site)| match site.callee {
                Callee::StagedTuple(plan @ TuplePlan::StreamFold { .. }) => Some((index, plan)),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            plan,
            TuplePlan::StreamFold {
                operation: CoreOp::StreamFold,
                prefix: 1,
                width: 2
            }
        );
        for forged in [
            TuplePlan::StreamFold {
                operation: CoreOp::StreamFoldWith,
                prefix: 1,
                width: 2,
            },
            TuplePlan::StreamFold {
                operation: CoreOp::StreamFold,
                prefix: 0,
                width: 2,
            },
        ] {
            image.sites[index].callee = Callee::StagedTuple(forged);
            assert!(verify::module(ir, &image).is_err());
        }
        image.sites[index].callee = Callee::StagedTuple(plan);
        let (pc, caller) = image.functions.iter().enumerate().find_map(|(owner, function)| {
            (function.start.0..function.end.0).find(|&pc| {
                matches!(image.code[pc as usize].op, Instruction::Call { site, .. } if site.0 as usize == index)
            }).map(|pc| (Pc(pc), FunctionId(owner as u32)))
        }).unwrap();
        assert!(image.tuple_stage_site(caller, pc, plan).is_some());
        image.code[pc.0 as usize + 1].op = Instruction::Finish(Reg(u32::MAX));
        assert!(image.tuple_stage_site(caller, pc, plan).is_none());
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn wide_tuple_and_record_replacements_bind_exact_source_proofs() {
        let syntax = crate::parser::parse(
            "original := .{b := 2z, a := 1z}\nupdated := .={a := 3z, b := 4z} original\n",
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        let (index, plan) = image
            .sites
            .iter()
            .enumerate()
            .find_map(|(index, site)| match site.callee {
                Callee::StagedTuple(plan @ TuplePlan::Saturating { .. }) => Some((index, plan)),
                _ => None,
            })
            .unwrap();
        let TuplePlan::Saturating { target, width, .. } = plan else {
            unreachable!();
        };
        assert_eq!(width, 5);
        assert_eq!(plan.final_target().unwrap().bound, 4);
        for forged in [
            TuplePlan::Saturating {
                target,
                width: width + 1,
                startup_factory: false,
            },
            TuplePlan::Saturating {
                target: CapturedTarget { bound: 1, ..target },
                width,
                startup_factory: false,
            },
            TuplePlan::Saturating {
                target: CapturedTarget {
                    function: FunctionId(u32::MAX),
                    ..target
                },
                width,
                startup_factory: false,
            },
            TuplePlan::Saturating {
                target,
                width,
                startup_factory: true,
            },
        ] {
            image.sites[index].callee = Callee::StagedTuple(forged);
            assert!(verify::module(ir, &image).is_err());
        }
        image.sites[index].callee = Callee::StagedTuple(plan);

        let sites: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, site)| match site.callee {
                Callee::Native(native) if native.operation == CoreOp::RecPath => {
                    Some((index, native))
                }
                _ => None,
            })
            .collect();
        let [(index, path), (_, foreign)] = sites.as_slice() else {
            panic!("expected two separately owned record paths");
        };
        image.sites[*index].callee = Callee::Native(*foreign);
        assert!(verify::module(ir, &image).is_err());
        image.sites[*index].callee = Callee::Native(*path);
        verify::module(ir, &image).unwrap();

        let ExprKind::Call(_, operands) = &ir.program().node(path.origin).kind else {
            panic!("expected record path call");
        };
        let mut forged = ir.program().clone();
        forged.arena[operands[0].0].kind =
            ExprKind::Reference(Target::Projection("missing".into()));
        assert!(NativeKernelSite::admit_record_lens(
            ExecutionIr::from_prepared(&forged),
            path.origin,
            false,
        )
        .is_none());

        let set = image
            .sites
            .iter()
            .find_map(|site| match site.callee {
                Callee::Native(native) if native.operation == CoreOp::RecSet => Some(native.origin),
                _ => None,
            })
            .unwrap();
        let ExprKind::Call(_, operands) = &ir.program().node(set).kind else {
            panic!("expected record replacement call");
        };
        let mut forged = ir.program().clone();
        forged.arena[operands[1].0].ty = Type::Prim(Prim::B);
        assert!(NativeKernelSite::admit_record_lens(
            ExecutionIr::from_prepared(&forged),
            set,
            false,
        )
        .is_none());
    }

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
        let TuplePlan::Staged {
            functions,
            prefixes,
            saturated,
            width,
        } = plan
        else {
            panic!("expected separate tuple owners");
        };
        assert_eq!(saturated, 7);
        let mut swapped = functions;
        swapped.swap(1, 2);
        let staged = |functions, prefixes, saturated, width| TuplePlan::Staged {
            functions,
            prefixes,
            saturated,
            width,
        };
        let bad = [
            staged(swapped, prefixes, saturated, width),
            staged(functions, [0, 1, 0], saturated, width),
            staged(functions, prefixes, 3, width),
            staged(functions, prefixes, saturated, 4),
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
