//! Closed, source-owned stream plans, including exact immutable local reads.
//! A stream type alone does not prove ownership of its deferred callbacks.
use super::*;

pub(super) mod captures;
pub(super) mod formals;

const LOCAL_ALIAS_LIMIT: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StreamSite {
    pub(crate) origin: ExprId,
    pub(crate) operation: CoreOp,
    pub(crate) callback: Option<FunctionId>,
    /// A terminal with independently verified immutable producer ownership,
    /// reached through a local/captured read or its sealed direct formal suppliers.
    /// For this cohort, callback is the sole deferred target, not a callee.
    pub(crate) stored: bool,
    /// The complete callable image owns dynamic stage callbacks. The live
    /// immutable plan is preflighted before any cursor allocation or pull.
    pub(crate) generic: bool,
}

struct PlanProof<T> {
    stored: bool,
    callbacks: usize,
    callback: Option<T>,
}

impl StreamSite {
    /// Independently verify the terminal's operand and result types. Live
    /// callbacks separately require a complete verified callable image.
    pub(super) fn admit_generic(source: &HirProgram, id: ExprId) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(id)?;
        if call.lift().is_some() || source.node(id).callee_type.is_some() {
            return None;
        }
        let operation = call.operation();
        let ty = |id| &source.node(id).ty;
        match (operation, call.operands()) {
            (CoreOp::StreamCollect, [plan])
                if Self::collect_signature(ty(*plan), call.result()) => {}
            (CoreOp::StreamFold | CoreOp::StreamFoldWith, [first, second, plan]) => {
                Self::fold_operands(
                    operation,
                    [ty(*first), ty(*second), ty(*plan)],
                    call.result(),
                )?;
            }
            _ => return None,
        }
        Some(Self {
            origin: id,
            operation,
            callback: None,
            stored: false,
            generic: true,
        })
    }

    pub(super) fn collect_signature(input: &Type, output: &Type) -> bool {
        matches!(output, Type::Seq(item) if input.stream_element() == Some(item.as_ref()))
    }

    /// A reference may be constructed and partially applied using the
    /// same checked operand roles as a direct terminal. This proof conveys
    /// no authority to execute the callback when the reference saturates.
    pub(crate) fn fold_reference(operation: CoreOp, signature: &Type) -> Option<()> {
        let Type::Fun(first, residual) = signature else {
            return None;
        };
        let Type::Fun(second, residual) = residual.as_ref() else {
            return None;
        };
        let Type::Fun(plan, result) = residual.as_ref() else {
            return None;
        };
        Self::fold_operands(operation, [first, second, plan], result)
    }

    fn fold_operands(operation: CoreOp, operands: [&Type; 3], result: &Type) -> Option<()> {
        let seed = operation.stream_fold_seed()?;
        let accumulator = operands[seed];
        let Type::Fun(input, residual) = operands[1 - seed] else {
            return None;
        };
        let Type::Fun(item, output) = residual.as_ref() else {
            return None;
        };
        ([input.as_ref(), output.as_ref(), result]
            .into_iter()
            .all(|part| equivalent_type(part, accumulator))
            && equivalent_type(operands[2].stream_element()?, item))
        .then_some(())
    }

    pub(super) fn can_stage(op: CoreOp) -> bool {
        matches!(
            op,
            CoreOp::StreamMap
                | CoreOp::StreamFilter
                | CoreOp::StreamTakeWhile
                | CoreOp::StreamFrom
                | CoreOp::StreamDrop
                | CoreOp::StreamCollect
        )
    }

    fn callback<T>(
        source: &HirProgram,
        op: CoreOp,
        args: &[ExprId],
        element: &Type,
        bindings: &super::captura::CapturaBindings,
        owner: &impl Fn(ExprId) -> Option<T>,
    ) -> Option<T> {
        let [callback, child] = args else {
            return None;
        };
        let signature = &source.node(*callback).ty;
        let Type::Fun(input, output) = signature else {
            return None;
        };
        if scalar(input).is_none()
            || source.node(*child).ty.stream_element()? != input.as_ref()
            || if op == CoreOp::StreamMap {
                output.as_ref() != element
            } else {
                output.as_ref() != &Type::Prim(Prim::B) || input.as_ref() != element
            }
        {
            return None;
        }
        let flow = bindings.flow(source, *callback)?;
        let descriptor = source.callable_descriptor(flow.body)?;
        if flow.arity != 1
            || flow.bound != 0
            || &descriptor.declared != signature
            || descriptor.shape_contract.is_some()
        {
            return None;
        }
        owner(flow.body)
    }

    fn owned_plan<T>(
        source: &HirProgram,
        mut node: ExprId,
        bindings: &super::captura::CapturaBindings,
        owner: &impl Fn(ExprId) -> Option<T>,
        local_aliases: bool,
    ) -> Option<PlanProof<T>> {
        let ir = ExecutionIr::from_prepared(source);
        let mut proof = PlanProof {
            stored: false,
            callbacks: 0,
            callback: None,
        };
        const MAX_PLAN_STAGES: usize = 96;
        let mut stages = MAX_PLAN_STAGES;
        let mut aliases = LOCAL_ALIAS_LIMIT;
        loop {
            let authored = source.arena.get(node.0)?;
            let element = authored.ty.stream_element()?;
            scalar(element)?;
            if let (true, ExprKind::Load(symbol)) = (local_aliases, &authored.kind) {
                aliases = aliases.checked_sub(1)?;
                let slots = source.lexical_slots()?;
                let bound = slots.binding(*symbol)?;
                if bound.layout == LayoutId::ROOT
                    || slots.read(node) != Some(crate::hir::DirectSlot::Current(bound.index))
                {
                    return None;
                }
                let value = bindings.immutable_value(*symbol)?;
                if source.arena.get(value.0)?.ty != authored.ty {
                    return None;
                }
                // This certifies only a successful authored load. Its
                // original instruction still checks initialization.
                proof.stored = true;
                if proof.callbacks > 1 {
                    return None;
                }
                node = value;
                continue;
            }
            stages = stages.checked_sub(1)?;
            let call = ir.kernel_call(node)?;
            if call.lift().is_some() {
                return None;
            }
            let args = call.operands();
            match (call.operation(), args) {
                (CoreOp::StreamRange | CoreOp::StreamRepeat, _) => {
                    return super::super::NativeKernelSite::admit(ir, node).map(|_| proof);
                }
                (CoreOp::StreamFrom, [values])
                    if matches!(&source.node(*values).ty, Type::Seq(item)
                        if item.as_ref() == element) =>
                {
                    return Some(proof)
                }
                (CoreOp::StreamTake | CoreOp::StreamDrop, [count, child])
                    if source.node(*count).ty == Type::Prim(Prim::N)
                        && source.node(*child).ty == authored.ty =>
                {
                    node = *child;
                }
                (
                    op @ (CoreOp::StreamMap | CoreOp::StreamFilter | CoreOp::StreamTakeWhile),
                    [_, child],
                ) => {
                    let target = Self::callback(source, op, args, element, bindings, owner)?;
                    proof.callbacks += 1;
                    if proof.stored && proof.callbacks > 1 {
                        return None;
                    }
                    proof.callback = Some(target);
                    node = *child;
                }
                _ => return None,
            }
        }
    }

    pub(super) fn admit(
        source: &HirProgram,
        id: ExprId,
        bindings: &super::captura::CapturaBindings,
        owner: impl Fn(ExprId) -> Option<FunctionId>,
        local_aliases: bool,
        formals: &formals::FormalSuppliers,
        scoped_capture: Option<Option<ExprId>>,
    ) -> Option<Self> {
        let call = ExecutionIr::from_prepared(source).kernel_call(id)?;
        if call.lift().is_some() || !Self::can_stage(call.operation()) {
            return None;
        }
        let mut stored = false;
        let callback = match (call.operation(), call.operands()) {
            (CoreOp::StreamCollect, [plan]) => {
                let Type::Seq(result) = call.result() else {
                    return None;
                };
                if source.node(*plan).ty.stream_element()? != result.as_ref() {
                    return None;
                }
                if let Some(proof) =
                    Self::owned_plan(source, *plan, bindings, &owner, local_aliases)
                {
                    stored = proof.stored;
                    proof.callback.filter(|_| stored)
                } else {
                    // Formal/capture certificates are separately selected
                    // and verified; local_aliases only controls inline/load
                    // provenance inside owned_plan above.
                    let callback = formals.callback_at(id).or(scoped_capture)?;
                    stored = true;
                    if let Some(body) = callback {
                        Some(owner(body)?)
                    } else {
                        None
                    }
                }
            }
            (CoreOp::StreamFrom | CoreOp::StreamDrop, _) => {
                Self::owned_plan(source, id, bindings, &owner, false)?;
                None
            }
            (op, args) => {
                let element = call.result().stream_element()?;
                scalar(element)?;
                Some(Self::callback(source, op, args, element, bindings, &owner)?)
            }
        };
        Some(Self {
            origin: id,
            operation: call.operation(),
            callback,
            stored,
            generic: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &str = include_str!("../../../../benchmarks/fluxus_b08/local-alias.flx");

    #[test]
    fn stream_fold_reference_proves_operand_roles_without_immediate_call_authority() {
        let natural = Type::Prim(Prim::N);
        let item = Type::Prim(Prim::Z);
        let arrow = |first, second| Type::Fun(Box::new(first), Box::new(second));
        let reducer = arrow(natural.clone(), arrow(item.clone(), natural.clone()));
        let remaining = arrow(Type::stream(item), natural.clone());
        let signature = arrow(natural.clone(), arrow(reducer.clone(), remaining.clone()));
        let reverse = arrow(reducer, arrow(natural, remaining));
        assert!(StreamSite::fold_reference(CoreOp::StreamFold, &signature).is_some());
        assert!(StreamSite::fold_reference(CoreOp::StreamFoldWith, &reverse).is_some());
        assert!(StreamSite::fold_reference(CoreOp::StreamFoldWith, &signature).is_none());
        assert!(StreamSite::fold_reference(CoreOp::StreamFold, &reverse).is_none());
        assert!(NativeCallableContract::admit(CoreOp::StreamFold, &signature, false).is_none());
    }

    #[test]
    fn stream_fold_verifies_its_spelling_operand_roles_and_finish() {
        let source = r#"<< stream
add(a:n,b:n):n := + a b
first(plan:stream[n]):n := stream.fold 0n &add plan
second : stream[n] -> n => stream.foldwith add 0n
plan := stream.range 1n 2n
result := (first plan, second plan)
! =>
    0n
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = ready.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        verify::module(ir, &image).unwrap();
        let sites: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, site)| match site.callee {
                Callee::Stream(proof) if proof.operation.stream_fold_seed().is_some() => {
                    Some((index, proof))
                }
                _ => None,
            })
            .collect();
        let &[(index, original), (_, other)] = sites.as_slice() else {
            panic!("expected both stream fold spellings");
        };
        let mut forged = ir.program().clone();
        let ExprKind::Call(_, operands) = &mut forged.arena[original.origin.0].kind else {
            panic!("expected direct stream fold");
        };
        operands.swap(0, 1);
        assert!(StreamSite::admit_generic(&forged, original.origin).is_none());

        image.sites[index].callee = Callee::Stream(StreamSite {
            operation: other.operation,
            ..original
        });
        assert!(verify::module(ir, &image).is_err());
        image.sites[index].callee = Callee::Stream(original);
        let window = image.sites[index].operands;
        image.sites[index].operands.first.0 += 1;
        assert!(verify::module(ir, &image).is_err());
        image.sites[index].operands = window;
        let call = image
            .code
            .iter()
            .position(
                |loc| matches!(loc.op, Instruction::Call { site, .. } if site.0 as usize == index),
            )
            .unwrap();
        image.code[call + 1].op = Instruction::Finish(Reg(u32::MAX));
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn generic_stream_terminal_requires_complete_callables_and_exact_return_custody() {
        let source = "<< stream\nnext(value:n):n := + value 1n\nplan := stream.map &next (stream.range 1n 2n)\nfirst := stream.collect plan\nsecond := stream.collect plan\n! =>\n    0n\n";
        let syntax = crate::parser::parse(source).unwrap();
        let ready = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = ready.execution_ir();
        let mut image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        verify::module(ir, &image).unwrap();
        let terminals: Vec<_> = image
            .sites
            .iter()
            .enumerate()
            .filter_map(|(index, site)| match site.callee {
                Callee::Stream(proof) if proof.generic => Some((index, proof)),
                _ => None,
            })
            .collect();
        let &[(index, original), (_, foreign)] = terminals.as_slice() else {
            panic!("both stored terminals need general callback authority");
        };
        image.complete_callables = false;
        assert!(verify::module(ir, &image).is_err());
        image.complete_callables = true;
        for forged in [
            foreign,
            StreamSite {
                generic: false,
                ..original
            },
            StreamSite {
                operation: CoreOp::StreamMap,
                ..original
            },
        ] {
            image.sites[index].callee = Callee::Stream(forged);
            assert!(verify::module(ir, &image).is_err());
        }
        image.sites[index].callee = Callee::Stream(original);
        let original_window = image.sites[index].operands;
        image.sites[index].operands.first.0 += 1;
        assert!(verify::module(ir, &image).is_err());
        image.sites[index].operands = original_window;
        let call = image
            .code
            .iter()
            .position(|loc| {
                matches!(loc.op,
            Instruction::Call { site, .. } if site.0 as usize == index)
            })
            .unwrap();
        let finish = image.code[call + 1].clone();
        image.code[call + 1].op = Instruction::Finish(Reg(u32::MAX));
        assert!(verify::module(ir, &image).is_err());
        image.code[call + 1] = finish;
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn strict_local_stream_terminals_cannot_be_downgraded_or_relabelled() {
        let syntax = crate::parser::parse(LOCAL).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let mut image = lower::actions_with_imports(ir, Vec::new()).unwrap();
        verify::module_with_local_streams(ir, &image).unwrap();
        assert!(verify::module(ir, &image).is_err());
        let mut terminals =
            image
                .sites
                .iter()
                .enumerate()
                .filter_map(|(index, call)| match call.callee {
                    Callee::Stream(site) if site.stored => Some((index, site)),
                    _ => None,
                });
        let (index, terminal) = terminals.next().unwrap();
        let (_, second) = terminals.next().unwrap();
        assert!(terminals.next().is_none());
        assert_eq!(terminal.operation, CoreOp::StreamCollect);
        assert!(terminal.callback.is_some());
        assert_eq!(terminal.callback, second.callback);
        assert_ne!(terminal.origin, second.origin);

        // Find the other function by its authored body, not by allocator or
        // definition ordering. It has exactly the same signature as 'add'.
        let other_body = LOCAL.find("+ x 10n").unwrap();
        let other = image
            .functions
            .iter()
            .position(|code| {
                code.origin
                    .definition(ir.program())
                    .is_some_and(|def| ir.program().node(def.body).span.start == other_body)
            })
            .map(|id| FunctionId(id as u32))
            .unwrap();
        for forged in [
            Callee::Stream(second),
            Callee::Stream(StreamSite {
                callback: None,
                ..terminal
            }),
            Callee::Stream(StreamSite {
                callback: Some(other),
                ..terminal
            }),
            Callee::Native(
                super::super::super::NativeKernelSite::admit(ir, terminal.origin).unwrap(),
            ),
        ] {
            assert_ne!(forged, Callee::Stream(terminal));
            image.sites[index].callee = forged;
            assert!(verify::module_with_local_streams(ir, &image).is_err());
        }
        image.sites[index].callee = Callee::Stream(terminal);
        verify::module_with_local_streams(ir, &image).unwrap();
    }

    fn terminal_sites(code: &str) -> Vec<StreamSite> {
        let syntax = crate::parser::parse(code).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let source = ir.program();
        let bindings = captura::CapturaBindings::new(source, true);
        (0..source.arena.len())
            .map(ExprId)
            .filter(|&id| {
                ir.kernel_call(id)
                    .is_some_and(|site| site.operation() == CoreOp::StreamCollect)
            })
            .filter_map(|id| {
                StreamSite::admit(
                    source,
                    id,
                    &bindings,
                    |_| Some(FunctionId(0)),
                    true,
                    &formals::FormalSuppliers::default(),
                    None,
                )
            })
            .collect()
    }

    #[test]
    fn local_stream_ownership_refuses_other_frames_formals_and_two_deferred_callbacks() {
        let body = "    saved := stream.map &add (stream.range start 2n)\n    alias := saved";
        assert!(LOCAL.contains(body));
        let two_callbacks = LOCAL.replace(
            body,
            "    saved := stream.map &add (stream.map &other (stream.range start 2n))\n    alias := saved",
        );
        let returned = LOCAL.replace(
            body,
            "    saved := factory start\n    alias := saved",
        ).replace(
            "score(start:n):n :=",
            "factory(start:n):stream[n] := stream.map &add (stream.range start 2n)\nscore(start:n):n :=",
        );
        for program in [
            two_callbacks.as_str(),
            returned.as_str(),
            "<< stream\nread(items:stream[n]):[n] := stream.collect items\n",
            "<< stream\nsource := stream.range 1n 2n\nresult := stream.collect source\n",
            "<< stream\nparent(start:n):[n] :=\n    saved := stream.repeat start\n    read(k:n):[n] := stream.collect (stream.take k saved)\n    read 1n\n",
        ] {
            assert!(terminal_sites(program).is_empty(), "{program}");
        }
        let no_callback = LOCAL.replace(
            "stream.map &add (stream.range start 2n)",
            "stream.range start 2n",
        );
        let sites = terminal_sites(&no_callback);
        assert_eq!(sites.len(), 2);
        assert!(sites
            .iter()
            .all(|site| site.stored && site.callback.is_none()));
    }

    #[test]
    fn local_alias_budget_is_independent_of_stream_stage_budget() {
        fn fixture(count: usize) -> String {
            use std::fmt::Write;
            let mut source =
                String::from("<< stream\nread(start:n):[n] :=\n    s0 := stream.range start 2n");
            for i in 1..count {
                write!(source, "\n    s{i} := s{}", i - 1).unwrap();
            }
            writeln!(
                source,
                "\n    stream.collect (stream.take 1n s{})",
                count - 1
            )
            .unwrap();
            source
        }
        assert_eq!(terminal_sites(&fixture(LOCAL_ALIAS_LIMIT)).len(), 1);
        assert!(terminal_sites(&fixture(LOCAL_ALIAS_LIMIT + 1)).is_empty());
    }

    #[test]
    fn even_a_callback_free_collect_cannot_be_downgraded_to_a_legacy_terminal() {
        let source = r#"
<< "stream"
load(k:n):[n] := stream.collect (stream.range k 2n)
! =>
    0n
"#;
        let syntax = crate::parser::parse(source).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let mut image = lower::islands(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let site = image
            .sites
            .iter_mut()
            .find(|site| matches!(site.callee, Callee::Stream(_)))
            .unwrap();
        let Callee::Stream(proof) = site.callee else {
            unreachable!()
        };
        assert_eq!(proof.operation, CoreOp::StreamCollect);
        assert!(proof.callback.is_none());
        site.callee =
            Callee::Native(super::super::super::NativeKernelSite::admit(ir, proof.origin).unwrap());
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn owning_the_stream_terminal_requires_the_authored_callback_and_finish() {
        let source = include_str!("../../../../tests/fixtures/traversal/owned-linear.flx");
        let syntax = crate::parser::parse(source).unwrap();
        let checked = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = checked.execution_ir();
        let mut image = lower::islands(ir).unwrap();
        verify::module(ir, &image).unwrap();
        let find = |image: &ExecutableModule, op| {
            image
                .sites
                .iter()
                .enumerate()
                .find_map(|(idx, call)| match call.callee {
                    Callee::Stream(stream) if stream.operation == op => Some((idx, stream)),
                    _ => None,
                })
                .expect("admitted stream descriptor")
        };
        let (map, mapper) = find(&image, CoreOp::StreamMap);
        let (_, predicate) = find(&image, CoreOp::StreamTakeWhile);
        let (collect, terminal) = find(&image, CoreOp::StreamCollect);
        image.sites[map].callee = Callee::Stream(StreamSite {
            callback: predicate.callback,
            ..mapper
        });
        assert!(verify::module(ir, &image).is_err());
        image.sites[map].callee = Callee::Stream(mapper);
        image.sites[collect].callee = Callee::Stream(StreamSite {
            origin: mapper.origin,
            ..terminal
        });
        assert!(verify::module(ir, &image).is_err());
        let old = super::super::super::NativeKernelSite::admit(ir, terminal.origin).unwrap();
        image.sites[collect].callee = Callee::Native(old);
        assert!(verify::module(ir, &image).is_err());
        image.sites[collect].callee = Callee::Stream(terminal);
        let (pc, dest) = image
            .code
            .iter()
            .enumerate()
            .find_map(|(pc, instruction)| match instruction.op {
                Instruction::Call { site, dest, .. } if site.0 as usize == collect => {
                    Some((pc, dest))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(image.code[pc + 1].op, Instruction::Finish(dest));
        image.code[pc + 1].op = Instruction::Finish(Reg(u32::MAX));
        assert!(verify::module(ir, &image).is_err());
        image.code[pc + 1].op = Instruction::Finish(dest);
        verify::module(ir, &image).unwrap();
    }
}
