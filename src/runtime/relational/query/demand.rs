//! Immutable-plan, move-only query demand. Reference execution runs each
//! request synchronously; an admitted driver can put the matching pending
//! packet on its own return stack instead. Neither path replays a stage.
pub(in crate::hir_eval) use super::barriers::Demand;
use super::*;
use std::num::NonZeroUsize;

use crate::hir::executable::QUERY_DEMAND_PLAN_LIMIT as OWNED_BARRIERS;

pub(in crate::hir_eval) type CallbackProof<'a> = dyn FnMut(&V, &Type, Span) -> bool + 'a;

/// Pure preflight and memory admission are distinct. A driver can reject the
/// known plan before terminal work, then make the normal terminal charge
/// before opening the same ticket. Preflight never enters user code.
pub(in crate::hir_eval) struct Ticket {
    input: Child,
    owned_extent: Option<NonZeroUsize>,
    distinct: bool,
}

impl Ticket {
    /// Supplying a checker requests the strict cohort: Source, Limit, and
    /// closed whole-table barriers, whose actual callback identities the
    /// caller must prove. An absent checker is for the reference driver only.
    pub(in crate::hir_eval) fn prepare(
        input: &Rc<Query>,
        check_callback: Option<&mut CallbackProof<'_>>,
    ) -> Option<Self> {
        let owned_extent = match check_callback {
            Some(check) => Some(admit(input, check, false)?),
            None => None,
        };
        Some(Self {
            input: input.clone(),
            owned_extent,
            distinct: false,
        })
    }

    /// A closed Distinct terminal admits no callback stage at all. Its
    /// exact unary extent is checked by the same compact-reservation proof.
    pub(in crate::hir_eval) fn prepare_distinct(input: &Rc<Query>, row: &Type) -> Option<Self> {
        if &input.row != row {
            return None;
        }
        let extent = admit(input, &mut |_, _, _| false, true)?;
        Some(Self {
            input: input.clone(),
            owned_extent: Some(extent),
            distinct: true,
        })
    }

    /// Reference and Preview retain their existing reservation policy, even
    /// when Preview owns a cursor through an independently proved ticket.
    pub(in crate::hir_eval) fn open(self, span: Span) -> R<Cursor> {
        let depth = usize::from(self.input.depth);
        self.open_with_capacity(span, 2 * depth, depth)
    }

    /// Only the strict VM caller selects the compact owned reservation.
    pub(in crate::hir_eval) fn open_compact_owned(self, span: Span) -> R<Cursor> {
        let extent = self
            .owned_extent
            .ok_or_else(|| invariant(span, "compact query cursor requires a proved unary plan"))?;
        // Descent adds one Execute per ancestor and one current Enter.
        // After the Source, each unary Execute consumes its sole input
        // before returning one value or parking with an empty value stack.
        self.open_with_capacity(span, extent.get(), 1)
    }

    fn open_with_capacity(
        self,
        span: Span,
        task_capacity: usize,
        value_capacity: usize,
    ) -> R<Cursor> {
        let tasks_memory =
            resources::reserve_for::<Visit>(task_capacity).map_err(|why| error(span, why))?;
        let values_memory =
            resources::reserve_for::<V>(value_capacity).map_err(|why| error(span, why))?;
        let mut tasks = Vec::new();
        let mut values = Vec::new();
        let allocation = |_| error(span, "cannot allocate query execution stack");
        tasks.try_reserve_exact(task_capacity).map_err(allocation)?;
        values
            .try_reserve_exact(value_capacity)
            .map_err(allocation)?;
        tasks.push(Visit::Enter(self.input));
        Ok(Cursor {
            tasks,
            values,
            owned: self.owned_extent.is_some(),
            distinct: self.distinct,
            _tasks: tasks_memory,
            _values: values_memory,
        })
    }
}

/// All supported plans are unary and replayable. Keep proof discovery bounded,
/// even when HIR or resource policy admits a deeper (reference-only) query.
fn admit(mut node: &Query, check: &mut CallbackProof<'_>, distinct: bool) -> Option<NonZeroUsize> {
    let depth = usize::from(node.depth);
    if depth > OWNED_BARRIERS {
        return None;
    }
    let mut barriers = [None; OWNED_BARRIERS];
    let mut count = 0;
    let mut need_distinct = distinct;
    let mut extent = 0;
    let extent = loop {
        // Re-derive the reservation bound from the exact immutable chain.
        // A malformed advertised depth must not hide unreserved work.
        let remaining = depth.checked_sub(extent)?;
        extent += 1;
        if remaining == 0
            || usize::from(node.depth) != remaining
            || node.row.find_map(Type::variable_id).is_some()
            || distinct && !matches!(node.schema.as_ref(), TableSchema::Named(_))
        {
            return None;
        }
        let (mapper, child) = match &node.kind {
            Plan::Source(source) => {
                if need_distinct || remaining != 1 || !Rc::ptr_eq(source.schema(), node.schema()) {
                    return None;
                }
                break NonZeroUsize::new(extent)?;
            }
            Plan::Limit(_, child)
                if child.row == node.row
                    && (!distinct || Rc::ptr_eq(child.schema(), node.schema())) =>
            {
                node = child;
                continue;
            }
            Plan::Distinct(child)
                if distinct
                    && child.row == node.row
                    && Rc::ptr_eq(child.schema(), node.schema()) =>
            {
                need_distinct = false;
                node = child;
                continue;
            }
            Plan::Reshape(mapper, child) | Plan::Window(mapper, child) if !distinct => {
                (mapper, child)
            }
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
    };
    // A failed first callback admission cannot commit to a later one. The
    // scheduler uses this source-to-terminal order for exact body witnesses.
    barriers[..count]
        .iter()
        .rev()
        .flatten()
        .all(|(mapper, span)| check(&mapper.callback, &mapper.ty, *span))
        .then_some(extent)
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
    distinct: bool,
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
                    if self.owned
                        && !(matches!(node.kind, Plan::Limit(..))
                            || self.distinct && matches!(node.kind, Plan::Distinct(..)))
                    {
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

#[cfg(test)]
mod capacity_tests {
    use super::*;
    use crate::{hir_eval::RuntimeOptions, types::Prim};

    fn unary_limits(depth: usize) -> Rc<Query> {
        let fields = vec![Type::Prim(Prim::Z), Type::Prim(Prim::Z)];
        let row = Type::Tuple(fields.clone());
        let schema = Rc::new(TableSchema::Positional(fields));
        let V::Table(table) = Table::from_rows(SharedValues::from([]), schema.clone()) else {
            unreachable!()
        };
        let mut next = Plan::Source(table);
        for at in 0..depth {
            let V::Query(query) = Query::make(&row, schema.clone(), next, Span::new(at, at + 1))
                .ok()
                .unwrap()
            else {
                unreachable!()
            };
            if at + 1 == depth {
                return query;
            }
            next = Plan::Limit(exact_i128(0, Domain::Natural), query);
        }
        unreachable!()
    }

    #[test]
    fn query_owned_cursor_charges_and_releases_only_proved_unary_capacity() {
        let scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
        let mut unexpected_callback = |_: &V, _: &Type, _: Span| panic!("not a callback stage");
        for depth in [1, 5, OWNED_BARRIERS] {
            let query = unary_limits(depth);
            let baseline = scope.tracked_live_bytes();
            let span = query.span;

            let owned = Ticket::prepare(&query, Some(&mut unexpected_callback))
                .unwrap()
                .open_compact_owned(span)
                .ok()
                .unwrap();
            assert_eq!(
                scope.tracked_live_bytes() - baseline,
                depth * std::mem::size_of::<Visit>() + std::mem::size_of::<V>()
            );
            assert_eq!(owned.tasks.len(), 1);
            assert!(owned.tasks.capacity() >= depth);
            assert!(owned.values.capacity() >= 1);
            drop(owned);
            assert_eq!(scope.tracked_live_bytes(), baseline);

            let legacy_bytes =
                2 * depth * std::mem::size_of::<Visit>() + depth * std::mem::size_of::<V>();
            let preview = Ticket::prepare(&query, Some(&mut unexpected_callback))
                .unwrap()
                .open(span)
                .ok()
                .unwrap();
            assert!(preview.owned);
            assert_eq!(scope.tracked_live_bytes() - baseline, legacy_bytes);
            drop(preview);
            assert_eq!(scope.tracked_live_bytes(), baseline);

            let reference = Ticket::prepare(&query, None)
                .unwrap()
                .open(span)
                .ok()
                .unwrap();
            assert!(!reference.owned);
            assert_eq!(scope.tracked_live_bytes() - baseline, legacy_bytes);
            drop(reference);
            assert_eq!(scope.tracked_live_bytes(), baseline);
            assert!(Ticket::prepare(&query, None)
                .unwrap()
                .open_compact_owned(span)
                .is_err());
        }
    }

    #[test]
    fn query_owned_cursor_cannot_reserve_using_forged_depth() {
        let _scope = resources::enter(RuntimeOptions::default()).ok().unwrap();
        let mut unexpected_callback = |_: &V, _: &Type, _: Span| panic!("not a callback stage");

        for forged in [0, 1, 4, OWNED_BARRIERS as u16 + 1] {
            let mut query = unary_limits(3);
            Rc::get_mut(&mut query).unwrap().depth = forged;
            assert!(Ticket::prepare(&query, Some(&mut unexpected_callback)).is_none());
        }

        // A correct root depth is insufficient when an intermediate claim
        // fails to describe its own remaining chain.
        let mut query = unary_limits(3);
        let Plan::Limit(_, child) = &mut Rc::get_mut(&mut query).unwrap().kind else {
            unreachable!()
        };
        Rc::get_mut(child).unwrap().depth = 1;
        assert!(Ticket::prepare(&query, Some(&mut unexpected_callback)).is_none());
    }
}
