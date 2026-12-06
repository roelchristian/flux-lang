//! Source-side admission of a plain authored suspension. The structural
//! raw-HIR boundary does not, on its own, prove the exact payload relation.

use super::*;
use crate::hir::{DirectSlot, LexicalSlots};
use crate::{
    core::operation::{ContextForm, OrderedEffectCarrier, TraversalShape},
    types::NominalId,
};
use std::{collections::HashMap, rc::Rc};

#[derive(Clone, Copy)]
pub(super) struct PlainAction<'a> {
    pub(super) scope: ExprId,
    pub(super) layout: LayoutId,
    pub(super) steps: &'a [Step],
    pub(super) tail: Option<ExprId>,
    pub(super) payload: &'a Type,
}

impl<'a> PlainAction<'a> {
    pub(super) fn admit(source: &'a HirProgram, scope: ExprId) -> Option<Self> {
        let node = source.arena.get(scope.0)?;
        let ExprKind::Block {
            suspended: true,
            steps,
            tail,
        } = &node.kind
        else {
            return None;
        };
        let Type::Action(payload) = &node.ty else {
            return None;
        };
        let actual = if let Some(tail) = tail {
            &source.arena.get(tail.0)?.ty
        } else {
            &Type::Prim(Prim::Unit)
        };
        if actual != payload.as_ref() {
            return None;
        }
        Some(Self {
            scope,
            layout: source.lexical_slots()?.block(scope)?,
            steps,
            tail: *tail,
            payload,
        })
    }
}

/// A checked block finalizes by forcing primary and cleanup actions in
/// order, then passing both typed outcomes to its settlement call.
pub(crate) fn finalization_body(source: &HirProgram, scope: ExprId) -> bool {
    let Some(action) = PlainAction::admit(source, scope) else {
        return false;
    };
    let [Step::Define(primary), Step::Define(cleanup)] = action.steps else {
        return false;
    };
    let forced_binding = |definition: &Definition| {
        let node = source.node(definition.body);
        let ExprKind::Call(Target::Builtin(CoreOp::Execute), operands) = &node.kind else {
            return None;
        };
        let [operand] = operands.as_slice() else {
            return None;
        };
        let operand_id = *operand;
        let operand = source.node(operand_id);
        let ExprKind::Load(binding) = operand.kind else {
            return None;
        };
        (definition.formals.is_empty()
            && action_force_type(source, definition.body, operand_id, false))
        .then_some((binding, &node.ty))
    };
    let (
        Some((first, Type::Result(primary_value, _))),
        Some((second, Type::Result(cleanup_value, _))),
    ) = (forced_binding(primary), forced_binding(cleanup))
    else {
        return false;
    };
    let Some(tail) = action.tail else {
        return false;
    };
    let ExprKind::Call(Target::Symbol(_), operands) = &source.node(tail).kind else {
        return false;
    };
    let [outcome, cleanup_outcome] = operands.as_slice() else {
        return false;
    };
    first != second
        && **cleanup_value == Type::Prim(Prim::Unit)
        && matches!(action.payload, Type::Result(output, _) if equivalent_type(primary_value, output))
        && matches!(source.node(*outcome).kind, ExprKind::Load(symbol) if symbol == primary.symbol)
        && matches!(source.node(*cleanup_outcome).kind, ExprKind::Load(symbol) if symbol == cleanup.symbol)
}

/// A suspended contextual operation. Its callback is checked against the
/// executable image, either at construction or when the action is forced.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ContextSite {
    pub(crate) origin: ExprId,
    pub(crate) op: CoreOp,
    pub(crate) callback: Option<FunctionId>,
}

impl ContextSite {
    /// A contextual Action map derives its construction authority from
    /// the independently verified MapSite and live Functor witness. Its
    /// callback is resolved against the image when the suspension is forced.
    pub(crate) fn action_functor(origin: ExprId) -> Self {
        Self {
            origin,
            op: CoreOp::ActionMap,
            callback: None,
        }
    }

    pub(crate) fn is_dynamic_action(self) -> bool {
        Self::supports_dynamic(self.op) && self.callback.is_none()
    }

    pub(crate) fn owns_dynamic_origin(self, source: &HirProgram) -> bool {
        let Some(node) = source.arena.get(self.origin.0) else {
            return false;
        };
        match &node.kind {
            ExprKind::Call(Target::Builtin(CoreOp::Apply), operands)
                if self.op == CoreOp::ActionMap =>
            {
                let [callable, argument] = operands.as_slice() else {
                    return false;
                };
                matches!(&source.node(*callable).ty, Type::Fun(input, output)
                    if equivalent_type(input, &source.node(*argument).ty)
                        && equivalent_type(output, &node.ty))
            }
            ExprKind::Call(Target::Builtin(CoreOp::ApplyTuple), operands)
                if self.op == CoreOp::ActionMap =>
            {
                let [callable, argument] = operands.as_slice() else {
                    return false;
                };
                let Type::Tuple(arguments) = &source.node(*argument).ty else {
                    return false;
                };
                let [first, second] = arguments.as_slice() else {
                    return false;
                };
                matches!(&source.node(*callable).ty, Type::Fun(callback, residual)
                    if equivalent_type(callback, first)
                        && matches!(residual.as_ref(), Type::Fun(input, output)
                            if equivalent_type(input, second) && equivalent_type(output, &node.ty)))
            }
            ExprKind::Call(Target::Builtin(operation), _) => {
                self.op == *operation && Self::supports_dynamic(*operation)
                    || self.op == CoreOp::ActionMap
                        && (Self::admit_dynamic(source, self.origin).is_some()
                            || MapSite::admit(source, self.origin).is_some())
            }
            ExprKind::Reference(Target::Builtin(operation)) => {
                *operation == self.op && self.op.action_combinator()
                    || self.op == CoreOp::ActionMap
                        && Self::admit_reference(source, self.origin).is_some()
            }
            ExprKind::Reference(Target::Contextual(operation, head)) => {
                Self::witnessed_reference(node, *operation, *head, self.op)
                    || self.op == CoreOp::ActionTraverse
                        && Self::ordered_traversal_origin(source, self.origin).is_some()
            }
            ExprKind::Call(Target::Contextual(..), _) => {
                Self::witnessed_call(source, self.origin, self.op)
                    || self.op == CoreOp::ActionTraverse
                        && Self::ordered_traversal_origin(source, self.origin).is_some()
            }
            ExprKind::Call(Target::OrderedContext(..), _)
            | ExprKind::Reference(Target::OrderedContext(..)) => {
                self.op == CoreOp::ActionTraverse
                    && Self::ordered_traversal_origin(source, self.origin).is_some()
            }
            _ => false,
        }
    }

    fn ordered_traversal_origin(
        source: &HirProgram,
        origin: ExprId,
    ) -> Option<(CoreOp, Option<&NominalId>)> {
        let node = source.arena.get(origin.0)?;
        match &node.kind {
            ExprKind::Call(Target::OrderedContext(op, owner), _)
            | ExprKind::Reference(Target::OrderedContext(op, owner)) => (ContextForm::alias(*op)
                .is_some_and(ContextForm::collects)
                && source.ordered_effects.get(owner) == Some(&OrderedEffectCarrier::Action))
            .then_some((*op, Some(owner))),
            ExprKind::Call(Target::Contextual(..), _) => {
                let (site, _) = WitnessedContextSite::admit(source, origin)?;
                site.form.collects().then_some((site.operation, None))
            }
            ExprKind::Reference(Target::Contextual(op, head)) => {
                super::map_site::lexical_method_reference(node, *head)?;
                ContextForm::evidence_form(*op)
                    .is_some_and(ContextForm::collects)
                    .then_some((*op, None))
            }
            _ => None,
        }
    }

    pub(crate) fn admit_ordered_action(
        source: &HirProgram,
        origin: ExprId,
        (operation, owner): (CoreOp, &NominalId),
        inputs: &[&Type],
        output: &Type,
    ) -> Option<Self> {
        let (authored, authored_owner) = Self::ordered_traversal_origin(source, origin)?;
        (authored == operation
            && authored_owner.is_none_or(|expected| expected == owner)
            && source.ordered_effects.get(owner) == Some(&OrderedEffectCarrier::Action)
            && Self::checked_signature(CoreOp::ActionTraverse, inputs, output))
        .then_some(Self {
            origin,
            op: CoreOp::ActionTraverse,
            callback: None,
        })
    }

    /// Complete images resolve callbacks when the checked plan requests them.
    pub(super) fn admit_dynamic(source: &HirProgram, id: ExprId) -> Option<Self> {
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(id)?;
        let op = call.operation();
        if !Self::supports_dynamic(op) {
            return None;
        }
        let builtin = crate::builtins::for_operation(op)?;
        if builtin.arity != call.operands().len()
            || call.lift().is_some()
            || call.schema() != source.instance_schema(call.result()).as_ref()
            || source.node(id).callee_type.is_some()
            || !call.source_operation_matches(ir)
        {
            return None;
        }
        let inputs: Vec<_> = call
            .operands()
            .iter()
            .map(|id| &source.node(*id).ty)
            .collect();
        if !Self::checked_signature(op, &inputs, call.result()) {
            return None;
        }
        Some(Self {
            origin: id,
            op,
            callback: None,
        })
    }

    pub(crate) fn checked_signature(op: CoreOp, inputs: &[&Type], output: &Type) -> bool {
        let Some(context) = op.context_signature().filter(|context| context.action()) else {
            return false;
        };
        if context.form.collects()
            && inputs.last().is_some_and(|source| {
                matches!(
                    context.traversal_shape(source),
                    Some(TraversalShape::Abstract(_))
                )
            })
        {
            return false;
        }
        super::super::validate::contextual_signature(op, inputs, output, Span::default()).is_ok()
    }

    pub(crate) fn admit_reference(source: &HirProgram, origin: ExprId) -> Option<Self> {
        let node = source.arena.get(origin.0)?;
        let ExprKind::Reference(Target::Builtin(op)) = node.kind else {
            return None;
        };
        if !op.action_combinator()
            || node.lift_mode.is_some()
            || node.callee_type.is_some()
            || node.table_schema != source.instance_schema(&node.ty)
            || NativeCallableContract::admit(op, &node.ty, true)
                != Some(NativeCallableContract::InertContext)
        {
            return None;
        }
        Some(Self {
            origin,
            op,
            callback: None,
        })
    }

    pub(crate) fn admit_reference_instance(
        source: &HirProgram,
        origin: ExprId,
        operation: CoreOp,
        signature: &Type,
    ) -> Option<Self> {
        let node = source.arena.get(origin.0)?;
        let source_matches = match node.kind {
            ExprKind::Reference(Target::Contextual(abstract_operation, head)) => {
                Self::witnessed_reference(node, abstract_operation, head, operation)
            }
            _ => Self::admit_reference(source, origin).is_some_and(|site| site.op == operation),
        };
        (source_matches
            && NativeCallableContract::admit(operation, signature, false)
                == Some(NativeCallableContract::InertContext)
            && signature_instance_in(Some(source), &node.ty, signature))
        .then_some(Self {
            origin,
            op: operation,
            callback: None,
        })
    }

    fn witnessed_reference(
        node: &crate::hir::ExprNode,
        authored: CoreOp,
        head: u32,
        resolved: CoreOp,
    ) -> bool {
        resolved.context_signature().is_some_and(|signature| {
            signature.action()
                && Some(signature.form) == ContextForm::evidence_form(authored)
                && super::map_site::lexical_method_reference(node, head).is_some()
        })
    }

    fn witnessed_call(source: &HirProgram, origin: ExprId, resolved: CoreOp) -> bool {
        WitnessedContextSite::admit(source, origin).is_some_and(|(site, _)| {
            resolved.context_signature().is_some_and(|signature| {
                signature.action()
                    && Some(signature.form) == ContextForm::evidence_form(site.operation)
            })
        })
    }

    pub(crate) fn admit_witnessed_call(
        source: &HirProgram,
        origin: ExprId,
        op: CoreOp,
        inputs: &[Type],
        output: &Type,
    ) -> Option<Self> {
        let mut refs = [output; 2];
        let refs = refs.get_mut(..inputs.len())?;
        for (reference, input) in refs.iter_mut().zip(inputs) {
            *reference = input;
        }
        (Self::witnessed_call(source, origin, op) && Self::checked_signature(op, refs, output))
            .then_some(Self {
                origin,
                op,
                callback: None,
            })
    }

    fn supports_dynamic(op: CoreOp) -> bool {
        op != CoreOp::ActionPure && op.action_combinator()
    }

    pub(crate) fn leaf(op: CoreOp) -> bool {
        matches!(op, CoreOp::IoRead | CoreOp::IoPrint)
    }

    pub(super) fn supports(op: CoreOp, complete: bool) -> bool {
        Self::leaf(op)
            || matches!(op, CoreOp::ActionPure | CoreOp::Absent)
            || Self::callback_op(op)
            || complete && Self::supports_dynamic(op)
    }

    pub(super) fn callback_op(op: CoreOp) -> bool {
        matches!(
            op,
            CoreOp::ActionMap
                | CoreOp::ActionBind
                | CoreOp::ActionMapResult
                | CoreOp::ActionBindResult
                | CoreOp::ActionMapOptional
                | CoreOp::ActionBindOptional
        )
    }

    /// This whitelist deliberately excludes native callback demands,
    /// arbitrary process operations, writes, and all structured I/O.
    pub(super) fn leaf_source(source: &HirProgram, id: ExprId) -> bool {
        let node = source.node(id);
        let ExprKind::Call(Target::Builtin(op), args) = &node.kind else {
            return false;
        };
        let [input] = args.as_slice() else {
            return false;
        };
        let (ok_type, guard) = match op {
            CoreOp::IoRead if source.node(*input).ty == Type::Prim(Prim::S) => {
                (Prim::S, crate::HostCapability::FileRead)
            }
            CoreOp::IoPrint => (Prim::Unit, crate::HostCapability::ConsoleOutput),
            _ => return false,
        };
        let Type::Action(output) = &node.ty else {
            return false;
        };
        let Type::Result(ok, error) = output.as_ref() else {
            return false;
        };
        let builtin = crate::builtins::for_operation(*op);
        **ok == Type::Prim(ok_type)
            && matches!(error.as_ref(), Type::Nominal(owner)
                if owner.name == "ioerr"
                    && Some(owner.id) == crate::standard_errors::owner_id("ioerr"))
            && op
                .native_host_effect()
                .is_some_and(|effect| effect.complete && effect.guard == guard)
            && node.lift_mode.is_none()
            && matches!((&node.evidence, builtin), (Some(Operation::Builtin(name)), Some(b))
                if name == b.canonical && b.arity == 1)
    }

    pub(super) fn admit(
        source: &HirProgram,
        id: ExprId,
        bindings: &super::captura::CapturaBindings,
        generic_values: bool,
        owner: impl Fn(ExprId) -> Option<FunctionId>,
    ) -> Option<Self> {
        let node = source.arena.get(id.0)?;
        let ExprKind::Call(Target::Builtin(op), args) = &node.kind else {
            return None;
        };
        let ir = ExecutionIr::from_prepared(source);
        let call = ir.kernel_call(id)?;
        if call.lift().is_some() || !call.source_operation_matches(ir) {
            return None;
        }
        let callback = match (*op, args.as_slice()) {
            // Absence does not execute or store a payload. The image still
            // verifies the exact Optional type, including generator tuples.
            (CoreOp::Absent, [])
                if matches!(&node.ty, Type::Optional(item)
                if vm_whole_type(item, true) || generic_values && generic_value_template(item)) =>
            {
                None
            }
            (CoreOp::ActionPure, [value]) if matches!(&node.ty, Type::Action(output) if source.node(*value).ty == **output) => {
                None
            }
            (op, [_]) if Self::leaf(op) && Self::leaf_source(source, id) => None,
            (op, [callback, input]) if Self::callback_op(op) => {
                let signature = &source.node(*callback).ty;
                let Type::Fun(from, to) = signature else {
                    return None;
                };
                let context = op.context_signature()?;
                let (input_payload, input_error) = context.kind.parts(&source.node(*input).ty)?;
                let (output_payload, output_error) = context.kind.parts(&node.ty)?;
                let binding = context.form == ContextForm::Bind;
                if input_payload != from.as_ref()
                    || input_error != output_error
                    || (!binding && to.as_ref() != output_payload)
                    || (binding && to.as_ref() != &node.ty)
                {
                    return None;
                }
                let flow = bindings.flow(source, *callback)?;
                let descriptor = source.callable_descriptor(flow.body)?;
                if flow.arity != 1
                    || flow.bound != 0
                    || &descriptor.declared != signature
                    || !bindings.owns_action(source, *input, 32)
                    || (binding && !bindings.owns_action(source, flow.body, 32))
                {
                    return None;
                }
                Some(owner(flow.body)?)
            }
            _ => return None,
        };
        Some(Self {
            origin: id,
            op: *op,
            callback,
        })
    }
}

/// A guarded force which consumes the result of one exact, already lowered
/// ordinary call. No action type or runtime value chooses the target owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FactoryForce {
    pc: Pc,
    caller: FunctionId,
    call: ExprId,
    call_pc: Pc,
    factory: FunctionId,
    block: ActionBlock,
}

#[derive(Clone, Copy)]
struct DirectFactoryCall {
    pc: Pc,
    caller: FunctionId,
    target: FunctionId,
}

struct FactoryIndex {
    slots: Rc<LexicalSlots>,
    calls: HashMap<ExprId, Option<DirectFactoryCall>>,
    blocks: HashMap<ExprId, ActionBlock>,
}

impl FactoryIndex {
    fn new(source: &HirProgram, image: &ExecutableModule) -> Option<Self> {
        let mut calls = HashMap::new();
        let mut blocks = HashMap::new();
        for (owner, function) in image.functions.iter().enumerate() {
            let caller = FunctionId(u32::try_from(owner).ok()?);
            if let Some(block) = image.action_block(caller) {
                if blocks.insert(block.scope, block).is_some() {
                    return None;
                }
            }
            for pc in function.start.0..function.end.0 {
                let located = image.code.get(pc as usize)?;
                let Instruction::Call {
                    site,
                    resume: Some(_),
                    ..
                } = located.op
                else {
                    continue;
                };
                let Callee::Direct(target) = image.sites.get(site.0 as usize)?.callee else {
                    continue;
                };
                let call = DirectFactoryCall {
                    pc: Pc(pc),
                    caller,
                    target,
                };
                // Do not guess which occurrence produced a value if an
                // image contains two claims for the same authored call.
                calls
                    .entry(located.source)
                    .and_modify(|previous| *previous = None)
                    .or_insert(Some(call));
            }
        }
        Some(Self {
            slots: source.lexical_slots()?,
            calls,
            blocks,
        })
    }
}

fn factory_force(
    source: &HirProgram,
    image: &ExecutableModule,
    bindings: &super::captura::CapturaBindings,
    index: &FactoryIndex,
    caller: FunctionId,
    pc: Pc,
    operand: ExprId,
) -> Option<FactoryForce> {
    let ExprKind::Load(symbol) = source.node(operand).kind else {
        return None;
    };
    let slot = index.slots.binding(symbol)?;
    if slot.layout == LayoutId::ROOT
        || index.slots.read(operand) != Some(DirectSlot::Current(slot.index))
    {
        return None;
    }
    let call = bindings.immutable_value(symbol)?;
    let node = source.node(call);
    let ExprKind::Call(Target::Symbol(name), args) = &node.kind else {
        return None;
    };
    let direct = index.calls.get(&call).copied().flatten()?;
    let factory = image.functions.get(direct.target.0 as usize)?;
    let Origin::Named { .. } = factory.origin else {
        return None;
    };
    let def = factory.origin.definition(source)?;
    if def.symbol != *name
        || args.len() != def.formals.len()
        || def.formals.is_empty()
        || !def.scheme.vars.is_empty()
        || !def.scheme.constraints.is_empty()
        || !def.scheme.row_lacks.is_empty()
        || !factory.variables.is_empty()
        || direct.caller != caller
        || direct.pc.0 >= pc.0
        || node.ty != source.node(operand).ty
        || !matches!(node.lift_mode, None | Some(LiftMode::Scalar))
    {
        return None;
    }
    // The whole-image verifier independently checks the exact signature,
    // argument slots, named edge, binding, and authored suspension layout.
    // Do not follow another call, block tail, branch, or action-valued formal.
    let plain = PlainAction::admit(source, def.body)?;
    if source.node(plain.scope).ty != node.ty {
        return None;
    }
    let block = *index.blocks.get(&plain.scope)?;
    image.return_site(caller, direct.pc, direct.target)?;
    image.return_site(caller, pc, block.function)?;
    Some(FactoryForce {
        pc,
        caller,
        call,
        call_pc: direct.pc,
        factory: direct.target,
        block,
    })
}

impl ExecutableModule {
    pub(crate) fn has_factory_forces(&self) -> bool {
        !self.factory_forces.is_empty()
    }

    pub(crate) fn has_dynamic_forces(&self) -> bool {
        self.dynamic_forces
    }

    pub(crate) fn factory_force_target(&self, pc: Pc) -> Option<(FunctionId, ActionBlock)> {
        self.factory_forces
            .binary_search_by_key(&pc.0, |site| site.pc.0)
            .ok()
            .map(|i| &self.factory_forces[i])
            .map(|site| (site.caller, site.block))
    }
}

pub(super) fn action_force_ownership(
    source: &HirProgram,
    image: &ExecutableModule,
    bindings: &super::captura::CapturaBindings,
) -> Result<(Vec<FactoryForce>, bool), Span> {
    // A guarded host leaf is a genuine action producer in its own right.
    // Do not require an unrelated contextual site merely to permit one.
    // Retain exact local-factory provenance where available. Other forces
    // consume a live independently verified action owner through the VM's
    // ordinary dynamic force protocol. Construction alone remains inert.
    let guarded = image.sites.iter().any(|call| match call.callee {
        Callee::Context(_) => true,
        Callee::Native(site) => {
            matches!(site.operation, CoreOp::ArrowFold | CoreOp::ArrowFoldUntil)
        }
        _ => false,
    }) || image.code.iter().any(|instruction| {
        matches!(
            instruction.op,
            Instruction::Capture(Capture::WitnessedMethod { .. })
        ) || matches!(instruction.op, Instruction::Capture(Capture::Native { .. }))
            && matches!(
                source.node(instruction.source).kind,
                ExprKind::Reference(Target::Builtin(
                    CoreOp::ActionMap | CoreOp::ArrowFold | CoreOp::ArrowFoldUntil
                ))
            )
    });
    if !guarded {
        return Ok((Vec::new(), false));
    }
    let mut factories = Vec::new();
    let mut dynamic = false;
    let mut index = None;
    for (owner, function) in image.functions.iter().enumerate() {
        for at in function.start.0..function.end.0 {
            let instruction = image.code.get(at as usize).ok_or_else(Span::default)?;
            if !matches!(
                instruction.op,
                Instruction::Action(ActionInstruction::Force { .. })
            ) {
                continue;
            }
            let node = source.node(instruction.source);
            let ExprKind::Call(Target::Builtin(CoreOp::Execute), args) = &node.kind else {
                return Err(node.span);
            };
            let [operand] = args.as_slice() else {
                return Err(node.span);
            };
            if bindings.owns_action(source, *operand, 32) {
                continue;
            }
            if !image.action_imports.is_empty() {
                dynamic = true;
                continue;
            }
            if index.is_none() {
                index = Some(FactoryIndex::new(source, image).ok_or(node.span)?);
            }
            let index = index.as_ref().expect("checked factory index");
            match factory_force(
                source,
                image,
                bindings,
                index,
                FunctionId(owner as u32),
                Pc(at),
                *operand,
            ) {
                Some(proof) => factories.push(proof),
                // Every source action body is independently enumerated by
                // verify_action_coverage. The ordinary dynamic force checks
                // its live block against that map and its exact return site;
                // source producer shape is not an execution obligation.
                None => dynamic = true,
            }
        }
    }
    Ok((factories, dynamic))
}

/// The lexical owner is checked separately by the instruction walk.
pub(super) fn action_force_type(
    source: &HirProgram,
    id: ExprId,
    operand: ExprId,
    composed: bool,
) -> bool {
    let node = source.node(id);
    let same_payload = |authored: &Type, output: &Type| {
        authored == output || composed && equivalent_type(authored, output)
    };
    let checked_payload = match (&source.node(operand).ty, &node.ty) {
        (Type::Action(item), output) => same_payload(item, output),
        (input, Type::Result(item, error)) if composed => {
            input.actres_parts().is_some_and(|(failure, payload)| {
                failure == error.as_ref() && same_payload(payload, item)
            })
        }
        (input, Type::Optional(item)) if composed => input
            .actopt_item()
            .is_some_and(|payload| same_payload(payload, item)),
        _ => false,
    };
    checked_payload
        && node.lift_mode.is_none()
        && matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "!")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir::executable::{lower, verify},
        parser::parse,
        semantic::{prepare, Mode},
    };

    const SOURCE: &str =
        include_str!("../../../../tests/fixtures/effects/control/local-factory-force.flx");

    #[test]
    fn strict_force_allows_the_checked_table_payload_in_another_field_order() {
        let source = r#"<< df
source(unit:()):!(#.{rank:n, tag:s} ^ ioerr) := !^ =>
    ! print "source"
    #[.{rank := 1n, tag := "present"}]
!^ =>
    combine:#.{id:z, | ~r} -> #.{tag:s, | ~s} -> #(.{id:z, | ~r}, .{tag:s, | ~s}) := &df.cross
    part := @ combine #[.{id := 2z}]
    ! print "before"
    ! print (@ part (^? ! (source ())))
"#;
        let syntax = parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let program = prepared.hir();
        let (force, operand) = program
            .arena
            .iter()
            .enumerate()
            .find_map(|(index, node)| {
                let ExprKind::Call(Target::Builtin(CoreOp::Execute), operands) = &node.kind else {
                    return None;
                };
                let &[operand] = operands.as_slice() else {
                    return None;
                };
                let Type::Action(payload) = &program.node(operand).ty else {
                    return None;
                };
                (payload.as_ref() != &node.ty && equivalent_type(payload, &node.ty))
                    .then_some((ExprId(index), operand))
            })
            .unwrap();

        assert!(!action_force_type(program, force, operand, false));
        assert!(action_force_type(program, force, operand, true));
        let mut forged = program.clone();
        let Type::Result(payload, _) = &mut forged.arena[force.0].ty else {
            panic!("the forced action must return a Result");
        };
        **payload = Type::Prim(Prim::Unit);
        assert!(!action_force_type(&forged, force, operand, true));

        let image = ExecutableModule::admit_strict_actions(prepared.execution_ir())
            .unwrap()
            .expect("strict action image owns the inline table force");
        let at = image
            .code
            .iter()
            .position(|located| {
                located.source == force
                    && matches!(
                        located.op,
                        Instruction::Action(ActionInstruction::Force { .. })
                    )
            })
            .map(|index| Pc(index as u32))
            .unwrap();
        let caller = image
            .functions
            .iter()
            .position(|function| function.start.0 <= at.0 && at.0 < function.end.0)
            .map(|index| FunctionId(index as u32))
            .unwrap();
        let body = program.groups[0][0].body;
        let target = image
            .functions
            .iter()
            .position(|function| function.origin == Origin::ActionBody { scope: body })
            .map(|index| FunctionId(index as u32))
            .unwrap();
        assert_ne!(
            image.result_type(target).as_ref(),
            Some(&program.node(force).ty)
        );
        assert!(image.return_site(caller, at, target).is_some());
    }

    #[test]
    fn composed_force_requires_its_exact_optional_or_result_payload() {
        let source = include_str!("../../../../examples/io/composed-actions.flx");
        let syntax = parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let program = prepared.hir();
        let mut checked = 0;
        for (index, node) in program.arena.iter().enumerate() {
            let ExprKind::Call(Target::Builtin(CoreOp::Execute), operands) = &node.kind else {
                continue;
            };
            let operand = operands[0];
            let ty = &program.node(operand).ty;
            if ty.actres_parts().is_none() && ty.actopt_item().is_none() {
                continue;
            }
            let id = ExprId(index);
            assert!(action_force_type(program, id, operand, true));
            assert!(!action_force_type(program, id, operand, false));
            let mut forged = program.clone();
            forged.arena[index].ty = Type::Prim(Prim::Unit);
            assert!(!action_force_type(&forged, id, operand, true));
            checked += 1;
        }
        assert_eq!(checked, 2);
    }

    #[test]
    fn generic_force_metadata_requires_complete_action_coverage_and_exact_dynamic_claim() {
        let source = "make(x:n):!n := ! =>\n    seen := ! print x\n    + x 1n\npending := make 20n\n!^ =>\n    result := ! pending\n    ! print result\n";
        let syntax = parse(source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let island = ExecutableModule::admit_islands(ir).unwrap().unwrap();
        let startup = VerifiedStartup::claim(ir, &island).unwrap().unwrap();
        let mut image = ExecutableModule::admit_composed_actions(ir, &startup)
            .unwrap()
            .unwrap();
        let check =
            |image: &ExecutableModule| verify::module_with_startup(ir, image, Some(&startup));
        check(&image).unwrap();
        assert!(image.has_dynamic_forces());
        image.dynamic_forces = false;
        assert!(
            check(&image).is_err(),
            "cannot disguise a dynamic force as legacy eligibility"
        );
        image.dynamic_forces = true;
        let target = image.functions.iter().position(|function|
            matches!(function.origin, Origin::ActionBody { scope } if Some(scope) != ir.program().entry)).unwrap();
        image.functions.remove(target);
        assert!(
            check(&image).is_err(),
            "dynamic force cannot authorize an omitted action body"
        );
    }

    #[test]
    fn generic_startup_constructs_inert_native_actions_and_rechecks_force_grants() {
        let missing = std::env::temp_dir().join(format!(
            "flux-inert-native-host-{}-{}.missing",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert!(!missing.exists());
        let path = missing.to_string_lossy();
        let source = format!("<< io\npending := io.exists \"{path}\"\n!^ =>\n    ! print \"before\"\n    value := ^? ! pending\n    ! print value\n");
        let syntax = parse(&source).unwrap();
        let prepared = prepare(&syntax, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = ExecutableModule::admit_complete_startup(ir)
            .unwrap()
            .unwrap();
        verify::module(ir, &image).unwrap();
        assert!(image.sites.iter().any(|site| matches!(site.callee,
            Callee::Native(site) if site.family == crate::hir::KernelFamily::HostConstructor)));
        VerifiedStartup::claim(ir, &image).unwrap().unwrap();
        let console = crate::HostCapabilities::NONE.with(crate::HostCapability::ConsoleOutput);
        let allowed = console.with(crate::HostCapability::FileRead);
        for optimize in [false, true] {
            for capabilities in [console, allowed, console] {
                let mut output = Vec::new();
                let result = crate::ExecutionBackend::Vm.during(|| {
                    prepared.run_in_host(
                        crate::HostEnvironment {
                            files: &mut crate::FsInput,
                            stdin: &mut std::io::empty(),
                            arguments: &[],
                            stdout: &mut output,
                            capabilities,
                        },
                        crate::RuntimeOptions {
                            optimize,
                            ..crate::RuntimeOptions::default()
                        },
                    )
                });
                if capabilities == allowed {
                    assert_eq!(result.unwrap().status, 0);
                    assert_eq!(output, b"before\n0b\n");
                } else {
                    let error = result.unwrap_err();
                    assert!(error.message.contains("denied"));
                    assert_eq!(error.start, source.find("! pending").unwrap());
                    assert_eq!(output, b"before\n");
                }
            }
        }
    }

    #[test]
    fn factory_force_rejects_equal_typed_sibling_owner_and_forged_edges() {
        let parsed = parse(SOURCE).unwrap();
        let ready = prepare(&parsed, Mode::Script).unwrap();
        let ir = ready.execution_ir();
        let image = lower::actions(ir).expect("local detached factory results");
        let [first, second, again] = image.factory_forces.as_slice() else {
            panic!("expected exactly three new explicit force proofs");
        };
        assert_eq!(first.block, second.block);
        assert_ne!(first.call, second.call);
        assert_eq!(first.call, again.call);
        let block_type = image.functions[first.block.function.0 as usize].result;
        let sibling = (0..image.functions.len())
            .filter_map(|index| image.action_block(FunctionId(index as u32)))
            .find(|block| {
                *block != first.block
                    && image.functions[block.function.0 as usize].result == block_type
            })
            .expect("same-typed sibling must not carry force authority");
        verify::module(ir, &image).unwrap();

        for wrong in [
            FactoryForce {
                block: sibling,
                ..*first
            },
            FactoryForce {
                call: second.call,
                ..*first
            },
            FactoryForce {
                call_pc: second.call_pc,
                ..*first
            },
            FactoryForce {
                pc: second.pc,
                ..*first
            },
        ] {
            let mut forged = lower::actions(ir).unwrap();
            forged.factory_forces[0] = wrong;
            assert!(verify::module(ir, &forged).is_err());
        }
        let mut forged = lower::actions(ir).unwrap();
        let force = &mut forged.code[first.pc.0 as usize].op;
        let Instruction::Action(ActionInstruction::Force { dest, action }) = force else {
            panic!("proof no longer points to its exact authored force");
        };
        *dest = *action;
        assert!(verify::module(ir, &forged).is_err());
    }

    #[test]
    fn passing_an_action_through_a_formal_uses_verified_dynamic_force() {
        let source = SOURCE
            .replace(
                "!^ =>\n    unused",
                "relay(step:!(s^ioerr)):!(s^ioerr) := ! =>\n    ! step\n\n!^ =>\n    unused",
            )
            .replace(
                "first := fetch \"primary\"",
                "first := relay (fetch \"primary\")",
            );
        let parsed = parse(&source).unwrap();
        let ready = prepare(&parsed, Mode::Script).unwrap();
        let mut image = lower::actions(ready.execution_ir()).unwrap();
        verify::module(ready.execution_ir(), &image).unwrap();
        assert!(image.has_dynamic_forces());
        // A dynamic return never fabricates the old exact local-factory
        // certificate. Both kinds of metadata are independently checked.
        let before = image.factory_forces.len();
        image.dynamic_forces = false;
        assert!(verify::module(ready.execution_ir(), &image).is_err());
        assert_eq!(image.factory_forces.len(), before);
    }
}
