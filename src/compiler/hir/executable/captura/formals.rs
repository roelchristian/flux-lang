//! Closed callable ingress for a named recipient's scalar callback formal.
//! Checked types constrain a producer; they never identify one.
use super::super::{
    scalar, CoreOp, Definition, ExprId, ExprKind, HirProgram, LiftMode, Origin, Target, MAX_NODES,
};
use super::{CallableFlow, CapturaBindings, Flows, ImportedDonors};
use crate::{
    hir::{DirectSlot, EvidencePlan, LexicalSlots},
    resolve::SymbolId,
    types::Type,
};
use std::collections::{HashMap, HashSet};

const MAX_RECIPIENTS: usize = 64;
const MAX_SUPPLIERS: usize = 16;
const MAX_FORMALS: usize = 8;

#[derive(Clone, Copy)]
struct Formal {
    origin: Origin,
    body: ExprId,
    symbol: SymbolId,
    ordinal: u8,
}

impl Formal {
    fn current(self, slots: &LexicalSlots, load: ExprId) -> bool {
        let index = usize::from(self.ordinal);
        let (Some(layout), Some(slot)) = (slots.entry(self.body), slots.binding(self.symbol))
        else {
            return false;
        };
        slot.layout == layout
            && slot.index == index
            && slots.read(load) == Some(DirectSlot::Current(index))
    }
}

struct Supplier {
    recipient: SymbolId,
    formal: Formal,
    actual: ExprId,
}

struct Candidate<'a> {
    def: &'a Definition,
    formal: Formal,
    input: &'a Type,
    shaped: bool,
    flows: Flows,
    suppliers: Vec<(ExprId, Supplier)>,
    used: bool,
    rejected: bool,
}

#[derive(Default)]
pub(in super::super) struct FormalBindings {
    by_formal: HashMap<SymbolId, (Formal, Flows)>,
    suppliers: HashMap<ExprId, Supplier>,
}

impl FormalBindings {
    /// Independently derived from admitted HIR in both the emitter and
    /// verifier. The imported lane accepts only exact root donor loads from
    /// the separately verified and ordered startup attachment.
    pub(in super::super) fn derive(
        source: &HirProgram,
        captura: &CapturaBindings,
        imported: Option<&ImportedDonors>,
    ) -> Option<Self> {
        if source.arena.len() > MAX_NODES
            || source.groups.len() > MAX_NODES
            || source
                .early_callables()
                .is_some_and(|early| !early.positions.is_empty())
        {
            return None;
        }
        let slots = source.lexical_slots()?;
        let hidden: HashSet<_> = source.contextual_methods.values().copied().collect();
        let mut candidates = HashMap::new();
        let mut formal_owner = HashMap::new();

        for (group, defs) in source.groups.iter().enumerate() {
            for (slot, def) in defs.iter().enumerate() {
                if def.formals.is_empty() {
                    imported?;
                    continue;
                }
                if hidden.contains(&def.symbol) {
                    continue;
                }
                let origin = Origin::Named {
                    group: u32::try_from(group).ok()?,
                    slot: u32::try_from(slot).ok()?,
                };
                let Some(c) = candidate(source, origin, def, imported.is_some()) else {
                    continue;
                };
                if candidates.len() >= MAX_RECIPIENTS
                    || formal_owner.insert(c.formal.symbol, def.symbol).is_some()
                    || candidates.insert(def.symbol, c).is_some()
                {
                    return None;
                }
            }
        }
        if candidates.is_empty() {
            return None;
        }

        // Admitted HIR is a lexical tree: the same Load cannot also be a
        // returned value, aggregate field, or argument in another position.
        let mut allowed_loads = HashSet::new();
        for node in &source.arena {
            let ExprKind::Call(Target::Builtin(CoreOp::Apply), args) = &node.kind else {
                continue;
            };
            let &[callee, _] = args.as_slice() else {
                continue;
            };
            if !ordinary(node.lift_mode) {
                continue;
            }
            let ExprKind::Load(symbol) = &source.node(callee).kind else {
                continue;
            };
            let Some(recipient) = formal_owner.get(symbol) else {
                continue;
            };
            let c = candidates.get_mut(recipient)?;
            if c.formal.current(&slots, callee) && &source.node(callee).ty == c.input {
                allowed_loads.insert(callee);
                c.used = true;
            }
        }

        // Visit authored suppliers in arena order. A single unproved source
        // declines the recipient, not just that supplying occurrence.
        for (i, node) in source.arena.iter().enumerate() {
            let id = ExprId(i);
            match &node.kind {
                ExprKind::Load(symbol) | ExprKind::Reference(Target::Symbol(symbol)) => {
                    if let Some(c) = candidates.get_mut(symbol) {
                        c.rejected = true;
                    }
                    if let Some(recipient) = formal_owner.get(symbol) {
                        if !matches!(&node.kind, ExprKind::Load(_)) || !allowed_loads.contains(&id)
                        {
                            candidates.get_mut(recipient)?.rejected = true;
                        }
                    }
                }
                ExprKind::Reference(Target::NominalContext(_, symbol))
                | ExprKind::Call(Target::NominalContext(_, symbol), _) => {
                    if let Some(c) = candidates.get_mut(symbol) {
                        c.rejected = true;
                    }
                    if let Some(recipient) = formal_owner.get(symbol) {
                        candidates.get_mut(recipient)?.rejected = true;
                    }
                }
                ExprKind::Call(Target::Symbol(symbol), args) => {
                    if let Some(recipient) = formal_owner.get(symbol) {
                        candidates.get_mut(recipient)?.rejected = true;
                    }
                    if let Some(c) = candidates.get_mut(symbol) {
                        if c.used
                            && !c.rejected
                            && (c.suppliers.len() >= MAX_SUPPLIERS
                                || note_supplier(source, captura, imported, c, id, args).is_none())
                        {
                            c.rejected = true;
                        }
                    }
                }
                _ => {}
            }
        }
        let mut result = Self::default();
        for c in candidates.into_values() {
            if c.used && !c.rejected && !c.suppliers.is_empty() {
                result
                    .by_formal
                    .insert(c.formal.symbol, (c.formal, c.flows));
                result.suppliers.extend(c.suppliers);
            }
        }
        (!result.by_formal.is_empty()).then_some(result)
    }

    pub(in super::super) fn flows(
        &self,
        source: &HirProgram,
        caller: (Origin, ExprId),
        apply: ExprId,
    ) -> Option<[Option<CallableFlow>; 2]> {
        let node = source.node(apply);
        let ExprKind::Call(Target::Builtin(CoreOp::Apply), args) = &node.kind else {
            return None;
        };
        let &[callee, _] = args.as_slice() else {
            return None;
        };
        let ExprKind::Load(symbol) = &source.node(callee).kind else {
            return None;
        };
        let (formal, flows) = self.by_formal.get(symbol)?;
        let slots = source.lexical_slots()?;
        (ordinary(node.lift_mode)
            && caller == (formal.origin, formal.body)
            && formal.current(&slots, callee))
        .then_some(flows.0)
    }

    pub(in super::super) fn verify_supply(
        &mut self,
        source: &HirProgram,
        id: ExprId,
        target: &Target,
        args: &[ExprId],
    ) -> bool {
        let Some(site) = self.suppliers.remove(&id) else {
            return true;
        };
        let Some(def) = site.formal.origin.definition(source) else {
            return false;
        };
        let ordinal = usize::from(site.formal.ordinal);
        target == &Target::Symbol(site.recipient)
            && def.symbol == site.recipient
            && def.body == site.formal.body
            && def.formals.get(ordinal) == Some(&site.formal.symbol)
            && args.get(ordinal) == Some(&site.actual)
    }

    pub(in super::super) fn suppliers_verified(&self) -> bool {
        self.suppliers.is_empty()
    }
}

fn ordinary(lift: Option<LiftMode>) -> bool {
    lift.is_none_or(|mode| mode == LiftMode::Scalar)
}

pub(in super::super) fn exact_z_array(ty: &Type) -> bool {
    matches!(ty.array_element(), Some(Type::Prim(crate::types::Prim::Z)))
}

fn candidate<'a>(
    source: &HirProgram,
    origin: Origin,
    def: &'a Definition,
    allow_shaped_import: bool,
) -> Option<Candidate<'a>> {
    let descriptor = source.callable_descriptor(def.body)?;
    if !(1..=MAX_FORMALS).contains(&def.formals.len())
        || !def.scheme.vars.is_empty()
        || !def.scheme.constraints.is_empty()
        || !def.scheme.row_lacks.is_empty()
        || descriptor.body != def.body
        || descriptor.formals.as_ref() != def.formals.as_slice()
        || descriptor.declared != def.scheme.ty
        || descriptor.open_rows
        || descriptor.shape_contract.is_some()
        || !matches!(descriptor.evidence, EvidencePlan::Closed)
        || source.action_effect_contracts().contains_key(&def.symbol)
    {
        return None;
    }

    let mut ty = &def.scheme.ty;
    let mut formal = None;
    let mut array_operands = 0;
    for (i, &symbol) in def.formals.iter().enumerate() {
        let Type::Fun(input, rest) = ty else {
            return None;
        };
        let ty_in = input.as_ref();
        let scalar_callback = matches!(ty_in, Type::Fun(a, b)
            if scalar(a).is_some() && scalar(b).is_some());
        let shaped = allow_shaped_import
            && matches!(ty_in, Type::Fun(a, b)
            if exact_z_array(a) && exact_z_array(b));
        if scalar_callback || shaped {
            if formal.is_some() {
                return None;
            }
            formal = Some((
                Formal {
                    origin,
                    body: def.body,
                    symbol,
                    ordinal: u8::try_from(i).ok()?,
                },
                ty_in,
                shaped,
            ));
        } else if allow_shaped_import && exact_z_array(ty_in) {
            array_operands += 1;
        } else if scalar(ty_in).is_none() {
            return None;
        }
        ty = rest;
    }
    let (formal, input, shaped) = formal?;
    let closed_shape_recipient = def.formals.len() == 2 && array_operands == 1 && exact_z_array(ty);
    let closed_scalar_recipient = array_operands == 0 && scalar(ty).is_some();
    if ty != &source.node(def.body).ty
        || !(if shaped {
            closed_shape_recipient
        } else {
            closed_scalar_recipient
        })
    {
        return None;
    }
    Some(Candidate {
        def,
        formal,
        input,
        shaped,
        flows: Flows::default(),
        suppliers: Vec::new(),
        used: false,
        rejected: false,
    })
}

fn note_supplier(
    source: &HirProgram,
    captura: &CapturaBindings,
    imported: Option<&ImportedDonors>,
    c: &mut Candidate<'_>,
    id: ExprId,
    args: &[ExprId],
) -> Option<()> {
    let node = source.node(id);
    if args.len() != c.def.formals.len()
        || !ordinary(node.lift_mode)
        || node
            .callee_type
            .as_ref()
            .is_some_and(|ty| ty != &c.def.scheme.ty)
    {
        return None;
    }
    let mut rest = &c.def.scheme.ty;
    for &arg in args {
        let Type::Fun(input, output) = rest else {
            return None;
        };
        if input.as_ref() != &source.node(arg).ty {
            return None;
        }
        rest = output;
    }
    if rest != &node.ty {
        return None;
    }
    let actual = *args.get(usize::from(c.formal.ordinal))?;
    let flows = if let Some(imports) = imported {
        [Some(imports.flow(source, actual, c.shaped)?), None]
    } else {
        captura.application_flows(source, actual)?
    };
    flows[0]?;
    let mut union = c.flows;
    for flow in flows.into_iter().flatten() {
        let desc = source.callable_descriptor(flow.body)?;
        if desc.body != flow.body
            || desc.formals.len() != usize::from(flow.arity)
            || flow.bound.checked_add(1)? != flow.arity
            || desc.open_rows
            || (if c.shaped {
                desc.shape_contract
                    .as_ref()
                    .is_none_or(|contract| contract.output.is_none())
            } else {
                desc.shape_contract.is_some()
            })
            || !matches!(desc.evidence, EvidencePlan::Closed)
        {
            return None;
        }
        let mut signature = &desc.declared;
        for _ in 0..flow.bound {
            let Type::Fun(_, rest) = signature else {
                return None;
            };
            signature = rest;
        }
        if signature != c.input {
            return None;
        }
        union.insert(flow)?;
    }
    c.flows = union;
    c.suppliers.push((
        id,
        Supplier {
            recipient: c.def.symbol,
            formal: c.formal,
            actual,
        },
    ));
    Some(())
}
