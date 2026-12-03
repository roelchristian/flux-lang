//! Immutable-plan, move-only query demand. Reference execution runs each
//! request synchronously; an admitted driver can put the matching pending
//! packet on its own return stack instead. Neither path replays a stage.
pub(in crate::hir_eval) use super::barriers::Demand;
use super::*;

use crate::hir::executable::QUERY_DEMAND_PLAN_LIMIT as OWNED_BARRIERS;

pub(in crate::hir_eval) type CallbackProof<'a> = dyn FnMut(&V, &Type, Span) -> bool + 'a;

/// Pure preflight and memory admission are distinct. A driver can reject the
/// known plan before terminal work, then make the normal terminal charge
/// before opening the same ticket. Preflight never enters user code.
pub(in crate::hir_eval) struct Ticket {
    input: Child,
    owned: bool,
}

impl Ticket {
    /// Supplying a checker requests the strict cohort: Source, Limit, and
    /// closed whole-table barriers, whose actual callback identities the
    /// caller must prove. An absent checker is for the reference driver only.
    pub(in crate::hir_eval) fn prepare(
        input: &Rc<Query>,
        check_callback: Option<&mut CallbackProof<'_>>,
    ) -> Option<Self> {
        let owned = check_callback.is_some();
        if let Some(check) = check_callback {
            admit(input, check)?;
        }
        Some(Self {
            input: input.clone(),
            owned,
        })
    }

    pub(in crate::hir_eval) fn open(self, span: Span) -> R<Cursor> {
        let bound = usize::from(self.input.depth);
        let tasks_memory =
            resources::reserve_for::<Visit>(2 * bound).map_err(|why| error(span, why))?;
        let values_memory = resources::reserve_for::<V>(bound).map_err(|why| error(span, why))?;
        let mut tasks = Vec::new();
        let mut values = Vec::new();
        let allocation = |_| error(span, "cannot allocate query execution stack");
        tasks.try_reserve_exact(2 * bound).map_err(allocation)?;
        values.try_reserve_exact(bound).map_err(allocation)?;
        tasks.push(Visit::Enter(self.input));
        Ok(Cursor {
            tasks,
            values,
            owned: self.owned,
            _tasks: tasks_memory,
            _values: values_memory,
        })
    }
}

/// All supported plans are unary and replayable. Keep proof discovery bounded,
/// even when HIR or resource policy admits a deeper (reference-only) query.
fn admit(mut node: &Query, check: &mut CallbackProof<'_>) -> Option<()> {
    if usize::from(node.depth) > OWNED_BARRIERS {
        return None;
    }
    let mut barriers = [None; OWNED_BARRIERS];
    let mut count = 0;
    loop {
        if node.row.find_map(Type::variable_id).is_some() {
            return None;
        }
        let (mapper, child) = match &node.kind {
            Plan::Source(source) => {
                if !Rc::ptr_eq(source.schema(), node.schema()) {
                    return None;
                }
                break;
            }
            Plan::Limit(_, child) if child.row == node.row => {
                node = child;
                continue;
            }
            Plan::Reshape(mapper, child) | Plan::Window(mapper, child) => (mapper, child),
            _ => return None,
        };
        let Type::Fun(input, output) = &mapper.ty else {
            return None;
        };
        if !matches!(mapper.callback, V::Fun(_))
            || mapper.ty.find_map(Type::variable_id).is_some()
            || !matches!(input.as_ref(), Type::Table(row) if **row == child.row)
        {
            return None;
        }
        match (&node.kind, output.as_ref(), &node.row) {
            (Plan::Reshape(..), Type::Table(result), row) if result.as_ref() == row => {}
            (Plan::Window(..), Type::Seq(cell), Type::Tuple(row)) if matches!(row.as_slice(), [before, after] if *before == child.row && after == cell.as_ref()) =>
                {}
            _ => return None,
        }
        *barriers.get_mut(count)? = Some((mapper, node.span));
        count += 1;
        node = child;
    }
    // A failed first callback admission cannot commit to a later one. The
    // scheduler uses this source-to-terminal order for exact body witnesses.
    barriers[..count]
        .iter()
        .rev()
        .flatten()
        .all(|(mapper, span)| check(&mapper.callback, &mapper.ty, *span))
        .then_some(())
}

enum Visit {
    Enter(Child),
    Execute(Child),
    FilterProject { filter: Child, project: Child },
}

pub(in crate::hir_eval) struct Cursor {
    tasks: Vec<Visit>,
    values: Vec<V>,
    owned: bool,
    _tasks: resources::MemoryReservation,
    _values: resources::MemoryReservation,
}

pub(in crate::hir_eval) enum Step {
    Done(V),
    Call(Demand, Pending),
}

#[must_use = "a query barrier must either consume its own return or be abandoned"]
pub(in crate::hir_eval) struct Pending {
    cursor: Cursor,
    returned: barriers::Returned,
}

impl Pending {
    /// This is the only way to move past a requested barrier. The VM must
    /// settle its ordinary checked callable lease before sending the value.
    pub(in crate::hir_eval) fn accept(mut self, eval: &mut Eval<'_>, value: V) -> R<Step> {
        self.cursor.values.push(self.returned.accept(eval, value)?);
        self.cursor.step(eval)
    }
}

impl Cursor {
    pub(in crate::hir_eval) fn step(mut self, eval: &mut Eval<'_>) -> R<Step> {
        while let Some(visit) = self.tasks.pop() {
            match visit {
                Visit::Enter(node) => {
                    if !self.owned && resources::optimized() {
                        if let Plan::Filter(_, project) = &node.kind {
                            if let Plan::Project(_, source) = &project.kind {
                                self.tasks.push(Visit::FilterProject {
                                    filter: node.clone(),
                                    project: project.clone(),
                                });
                                self.tasks.push(Visit::Enter(source.clone()));
                                continue;
                            }
                        }
                    }
                    match node.kind.children() {
                        [Some(left), right] => {
                            self.tasks.push(Visit::Execute(node.clone()));
                            if let Some(right) = right {
                                self.tasks.push(Visit::Enter(right.clone()));
                            }
                            self.tasks.push(Visit::Enter(left.clone()));
                        }
                        _ => {
                            let Plan::Source(table) = &node.kind else {
                                unreachable!("query leaf")
                            };
                            eval.tick(node.span)?;
                            self.values.push(V::Table(table.clone()));
                        }
                    }
                }
                Visit::FilterProject { filter, project } => {
                    let value = self.values.pop().expect("checked query projection input");
                    let (Plan::Project(mapper, _), Plan::Filter(predicate, _)) =
                        (&project.kind, &filter.kind)
                    else {
                        unreachable!("checked query pushdown")
                    };
                    if let V::Table(table) = &value {
                        if let Some(fast) = column::push_filter(
                            eval,
                            table,
                            &mapper.callback,
                            project.schema(),
                            &predicate.callback,
                            filter.span,
                        ) {
                            self.values.push(fast?);
                            continue;
                        }
                    }
                    // The leaf was already evaluated; no rollback/replay.
                    let projected = project.evaluate_stage(eval, value, None)?;
                    self.values
                        .push(filter.evaluate_stage(eval, projected, None)?);
                }
                Visit::Execute(node) => {
                    let right = node.kind.children()[1].map(|_| self.pop());
                    let left = self.pop();
                    if matches!(node.kind, Plan::Reshape(..) | Plan::Window(..)) {
                        let (call, returned) = Demand::prepare(node, left, eval)?;
                        return Ok(Step::Call(
                            call,
                            Pending {
                                cursor: self,
                                returned,
                            },
                        ));
                    }
                    if self.owned && !matches!(node.kind, Plan::Limit(..)) {
                        return Err(invariant(
                            node.span,
                            "owned query reached an unadmitted stage",
                        ));
                    }
                    self.values.push(node.evaluate_stage(eval, left, right)?);
                }
            }
        }
        Ok(Step::Done(self.pop()))
    }

    fn pop(&mut self) -> V {
        self.values.pop().expect("checked query stack balance")
    }
}

#[cfg(test)]
mod tests;
