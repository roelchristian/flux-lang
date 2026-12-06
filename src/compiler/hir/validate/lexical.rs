//! Lexical ownership of checked HIR definitions and references.
use super::{
    edge, invalid, pattern_binders, Error, ExprId, ExprKind, HashMap, HirProgram, Pattern, Span,
    Step, SymbolId, Target,
};

use crate::{
    hir::{
        executable::equivalent_type,
        lexical_slots::{LexicalSlots, SlotPlan},
    },
    types::Type,
};
use std::rc::Rc;

pub(super) fn validate_lexical_ownership(
    p: &HirProgram,
    capabilities: &super::capabilities::CheckedCapabilities<'_>,
) -> Result<Rc<LexicalSlots>, Error> {
    let mut slot_plan = SlotPlan::new(p.arena.len());
    let mut begins = Vec::with_capacity(p.arena.len());
    let mut owned = vec![false; p.arena.len()];
    let mut parents = vec![None; p.arena.len()];
    let mut barriers = vec![false; p.arena.len()];
    // A symbol's visibility interval and binding introducer are distinct.
    // A match binder, pipeline input, or formal may be visible throughout a
    // suspended block that is the very root of its interval, yet was bound
    // by its surrounding match, pipeline, or call, not by the block.
    let mut local = HashMap::<SymbolId, (usize, usize, usize)>::new();
    let mut pipeline_inputs = HashMap::new();
    let mut uses = Vec::new();
    let mut has_capture = false;
    for (i, node) in p.arena.iter().enumerate() {
        let mut first = None;
        let mut last = None;
        let mut child = |id: ExprId| {
            edge(id, i, node.span)?;
            if std::mem::replace(&mut owned[id.0], true)
                || last.is_some_and(|previous| previous + 1 != begins[id.0])
            {
                return Err(invalid(
                    node.span,
                    "noncontiguous or multiply owned HIR subtree",
                ));
            }
            parents[id.0] = Some(i);
            first.get_or_insert(begins[id.0]);
            last = Some(id.0);
            Ok(())
        };
        let mut scope = |symbol, id: ExprId| {
            local.insert(symbol, (begins[id.0], id.0, i));
        };
        match &node.kind {
            ExprKind::Load(sym) | ExprKind::Reference(Target::Symbol(sym)) => uses.push((*sym, i)),
            ExprKind::Call(target, args) => {
                if let Target::Symbol(sym) = target {
                    uses.push((*sym, i));
                }
                for &id in args {
                    child(id)?;
                }
            }
            ExprKind::Tuple(ids) | ExprKind::Sequence(ids) => {
                for &id in ids {
                    child(id)?;
                }
            }
            ExprKind::Dictionary(entries) => {
                for &(key, value) in entries {
                    child(key)?;
                    child(value)?;
                }
            }
            ExprKind::Record(fields) => {
                for (_, id) in fields {
                    child(*id)?;
                }
            }
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                for &(c, a) in branches {
                    child(c)?;
                    child(a)?;
                }
                child(*otherwise)?;
            }
            ExprKind::Closure { formals, body } => {
                has_capture = true;
                child(*body)?;
                barriers[body.0] = true;
                slot_plan.entry(*body, formals.iter().copied());
                for &symbol in formals {
                    scope(symbol, *body);
                }
            }
            ExprKind::Pipeline(stages) => {
                let mut previous = None;
                for stage in stages {
                    child(stage.expr)?;
                    if let Some(symbol) = stage.input {
                        let source = previous.ok_or_else(|| {
                            invalid(node.span, "pipeline input has no previous stage")
                        })?;
                        pipeline_inputs.insert(symbol, &p.node(source).ty);
                        slot_plan.entry(stage.expr, [symbol]);
                        scope(symbol, stage.expr);
                    }
                    previous = Some(stage.expr);
                }
            }
            ExprKind::Block { steps, tail, .. } | ExprKind::Fallible { steps, tail, .. } => {
                let mut slots = Vec::new();
                let suspended = matches!(
                    node.kind,
                    ExprKind::Block {
                        suspended: true,
                        ..
                    }
                );
                has_capture |= suspended && Some(ExprId(i)) != p.entry;
                for step in steps {
                    match step {
                        Step::Define(d) => {
                            child(d.body)?;
                            barriers[d.body.0] = suspended || !d.formals.is_empty();
                            slots.push(d.symbol);
                            if !d.formals.is_empty() {
                                slot_plan.entry(d.body, d.formals.iter().copied());
                            }
                            for &formal in &d.formals {
                                scope(formal, d.body);
                            }
                        }
                        Step::Evaluate { binding, body } => {
                            child(*body)?;
                            barriers[body.0] = suspended;
                            slots.extend(*binding);
                        }
                    }
                }
                if let Some(id) = tail {
                    child(*id)?;
                    barriers[id.0] = suspended;
                }
                // Runtime installs the callable shells before executing
                // any local initializer, then binds values in source order.
                slot_plan.block(
                    ExprId(i),
                    steps
                        .iter()
                        .filter_map(|step| match step {
                            Step::Define(d) if !d.formals.is_empty() => Some(d.symbol),
                            _ => None,
                        })
                        .chain(steps.iter().filter_map(|step| match step {
                            Step::Define(d) if d.formals.is_empty() => Some(d.symbol),
                            Step::Evaluate { binding, .. } => *binding,
                            _ => None,
                        })),
                );
                for slot in slots {
                    local.insert(slot, (first.unwrap_or(i), i, i));
                }
            }
            ExprKind::Raise { payload, .. } => child(*payload)?,
            ExprKind::Propagate { result, .. } => child(*result)?,
            ExprKind::Match { value, arms } => {
                child(*value)?;
                for arm in arms {
                    child(arm.body)?;
                    let mut slots = Vec::new();
                    pattern_binders(p, &arm.pattern, |id, _| {
                        slots.push(id);
                        scope(id, arm.body);
                        Ok(())
                    })?;
                    slot_plan.entry(arm.body, slots);
                }
            }
            ExprKind::Recover { result, arms } => {
                child(*result)?;
                for arm in arms {
                    child(arm.body)?;
                    let slots = match &arm.pattern {
                        Pattern::Wildcard => Vec::new(),
                        Pattern::Bind(symbol) => vec![*symbol],
                        Pattern::Constructor { fields, .. } => {
                            fields.iter().flatten().copied().collect()
                        }
                    };
                    for &symbol in &slots {
                        scope(symbol, arm.body);
                    }
                    slot_plan.entry(arm.body, slots);
                }
            }
            ExprKind::Literal(_) | ExprKind::Reference(_) => {}
        }
        if last.is_some_and(|end| end + 1 != i) {
            return Err(invalid(node.span, "noncontiguous HIR subtree"));
        }
        begins.push(first.unwrap_or(i));
    }
    let mut root = |id: ExprId, span: Span| {
        if std::mem::replace(&mut owned[id.0], true) {
            return Err(invalid(span, "multiply owned HIR root"));
        }
        Ok(())
    };
    for d in p.groups.iter().flatten() {
        root(d.body, d.span)?;
        if !d.formals.is_empty() {
            slot_plan.entry(d.body, d.formals.iter().copied());
        }
        for &formal in &d.formals {
            // The binding site of a top-level callable's formals is its
            // application activation, outside every expression subtree.
            local.insert(formal, (begins[d.body.0], d.body.0, p.arena.len()));
        }
    }
    if let Some(entry) = p.entry {
        root(entry, Span::default())?;
    }
    if owned.contains(&false) {
        return Err(invalid(Span::default(), "unowned HIR expression"));
    }
    // Each introducer encloses the use, so the furthest introducer in the
    // postorder arena is sufficient for a subtree. Root bindings have no
    // local introducer. This root-only test does not need free-variable sets.
    let mut last_introducer = has_capture.then(|| vec![0; p.arena.len()]);
    for &(symbol, i) in &uses {
        if let Some(expected) = pipeline_inputs.get(&symbol) {
            let node = &p.arena[i];
            let actual = if matches!(node.kind, ExprKind::Call(..)) {
                node.callee_type.as_ref()
            } else {
                Some(&node.ty)
            };
            if **expected != Type::Never
                && !actual.is_some_and(|actual| equivalent_type(expected, actual))
            {
                return Err(invalid(
                    node.span,
                    "pipeline input type differs from its previous stage",
                ));
            }
        }
        if let Some(&(first, last, introducer)) = local.get(&symbol) {
            if !(first..=last).contains(&i) {
                return Err(invalid(
                    p.arena[i].span,
                    "HIR reference outside its lexical owner",
                ));
            }
            if let Some(last_introducer) = &mut last_introducer {
                last_introducer[i] = last_introducer[i].max(introducer);
            }
        }
    }
    // Parents are higher in a post-order arena. Inherit the nearest
    // boundary unless this edge crosses a closure or suspended action.
    let mut active = vec![None; p.arena.len()];
    for (i, node) in p.arena.iter().enumerate().rev() {
        let nearest = if barriers[i] {
            None
        } else {
            parents[i].and_then(|p| active[p])
        };
        active[i] = match node.kind {
            ExprKind::Fallible { boundary, .. } => Some(boundary),
            ExprKind::Raise { boundary, .. } | ExprKind::Propagate { boundary, .. } => {
                if nearest != Some(boundary) {
                    return Err(invalid(
                        node.span,
                        "HIR escape does not target its nearest lexical error boundary",
                    ));
                }
                nearest
            }
            _ => nearest,
        };
    }
    super::nominal_functors::validate(capabilities)?;
    capabilities.check_scopes(&begins)?;
    let early = super::nominal_dependencies::plan(p, &begins)?.map(Rc::new);
    slot_plan.root(
        early
            .iter()
            .flat_map(|plan| plan.positions.iter())
            .map(|&(group, index)| p.groups[group][index].symbol)
            .chain(p.groups.iter().flat_map(|group| {
                group
                    .iter()
                    .filter(|d| {
                        !d.formals.is_empty()
                            && !early
                                .as_ref()
                                .is_some_and(|plan| plan.symbols.contains(&d.symbol))
                    })
                    .chain(group.iter().filter(|d| d.formals.is_empty()))
                    .map(|d| d.symbol)
            })),
    );
    *p.early_callables.borrow_mut() = early;
    super::captures::prepare(p, &begins, &uses, &local);
    if let Some(mut last_introducer) = last_introducer {
        for (i, parent) in parents.iter().copied().enumerate() {
            if let Some(parent) = parent {
                last_introducer[parent] = last_introducer[parent].max(last_introducer[i]);
            }
        }
        let captures = p
            .arena
            .iter()
            .enumerate()
            .map(|(i, node)| match node.kind {
                ExprKind::Closure { .. }
                | ExprKind::Block {
                    suspended: true, ..
                } => last_introducer[i] <= i,
                _ => false,
            })
            .collect::<Vec<_>>();
        if captures.contains(&true) {
            *p.root_captures.borrow_mut() = Some(captures.into());
        }
    }
    Ok(slot_plan.finish(p, &parents))
}
