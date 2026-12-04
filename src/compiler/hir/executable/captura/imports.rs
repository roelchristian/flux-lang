//! Action-side callable ingress using exact, verified startup publications.
//! No initializer instruction, environment, or executable FunctionId is imported.
use super::super::{
    diagnose, scalar, Error, ExecutionIr, ExprId, ExprKind, HirProgram, LayoutId, Span,
    StartupImport, StartupStep, Target, VerifiedStartup,
};
use super::{formals::exact_z_array, CallableFlow};
use crate::{
    hir::{DirectSlot, EvidencePlan, LexicalSlots},
    resolve::SymbolId,
    types::Type,
};
use std::{collections::HashMap, rc::Rc};

#[derive(Clone, Copy)]
struct Binding {
    slot: usize,
    body: ExprId,
    initializer: bool,
}

pub(in super::super) struct ImportedDonors {
    bindings: HashMap<SymbolId, Binding>,
    slots: Rc<LexicalSlots>,
}

impl ImportedDonors {
    pub(in super::super) fn checked(
        ir: ExecutionIr<'_>,
        startup: &VerifiedStartup,
        imports: &[StartupImport],
    ) -> Result<Self, Error> {
        if imports.is_empty() {
            return Err(diagnose(
                Span::default(),
                "missing callable-formal startup imports",
            ));
        }
        startup.verify_imports(ir, imports)?;
        let slots = ir
            .program()
            .lexical_slots()
            .ok_or_else(|| diagnose(Span::default(), "missing checked startup lexical slots"))?;
        let mut bindings = HashMap::new();
        for step in startup.view(ir)?.steps() {
            let (slot, def, initializer) = match step {
                StartupStep::Callable { slot, def, .. } => (slot, def, false),
                StartupStep::Initializer { slot, def, .. } => (slot, def, true),
            };
            if !slots
                .binding(def.symbol)
                .is_some_and(|lexical| lexical.layout == LayoutId::ROOT && lexical.index == slot)
                || bindings
                    .insert(
                        def.symbol,
                        Binding {
                            slot,
                            body: def.body,
                            initializer,
                        },
                    )
                    .is_some()
            {
                return Err(diagnose(def.span, "incorrect checked startup slot"));
            }
        }
        Ok(Self { bindings, slots })
    }

    /// Only an authored root load can enter this lane. Aliases must move
    /// backwards through exact initializer publications to a named, already
    /// installed callable. No factory, context, projection, or value probe.
    pub(in super::super) fn flow(
        &self,
        source: &HirProgram,
        actual: ExprId,
        shaped: bool,
    ) -> Option<CallableFlow> {
        let slots = source.lexical_slots()?;
        if !Rc::ptr_eq(&self.slots, &slots) {
            return None;
        }
        let signature = &source.node(actual).ty;
        let Type::Fun(input, output) = signature else {
            return None;
        };
        if !(if shaped {
            exact_z_array(input) && exact_z_array(output)
        } else {
            scalar(input).is_some() && scalar(output).is_some()
        }) {
            return None;
        }
        let mut current = actual;
        let mut previous_slot = usize::MAX;
        for _ in 0..32 {
            let ExprKind::Load(symbol) = &source.node(current).kind else {
                return None;
            };
            let binding = self.bindings.get(symbol)?;
            if !binding.initializer
                || binding.slot >= previous_slot
                || slots.read(current) != Some(DirectSlot::Root(binding.slot))
            {
                return None;
            }
            let rhs = source.node(binding.body);
            if &rhs.ty != signature {
                return None;
            }
            match &rhs.kind {
                ExprKind::Load(_) => {
                    current = binding.body;
                    previous_slot = binding.slot;
                }
                ExprKind::Reference(Target::Symbol(symbol)) => {
                    let callable = self.bindings.get(symbol)?;
                    let descriptor = source.callable_descriptor(callable.body)?;
                    let checked_shape = if shaped {
                        source.shape_contracts(*symbol).is_some_and(|contract| {
                            contract.output.is_some()
                                && descriptor.shape_contract.as_ref() == Some(contract)
                        })
                    } else {
                        descriptor.shape_contract.is_none()
                    };
                    return (!callable.initializer
                        && callable.slot < binding.slot
                        && slots.read(binding.body) == Some(DirectSlot::Root(callable.slot))
                        && descriptor.body == callable.body
                        && &descriptor.declared == signature
                        && descriptor.formals.len() == 1
                        && !descriptor.open_rows
                        && checked_shape
                        && matches!(descriptor.evidence, EvidencePlan::Closed))
                    .then_some(CallableFlow {
                        body: callable.body,
                        bound: 0,
                        arity: 1,
                    });
                }
                _ => return None,
            }
        }
        None
    }
}
