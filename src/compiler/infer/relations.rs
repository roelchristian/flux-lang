//! Finite overload obligations that must commit to ordinary checked types
//! before generalization (if exposed) or HIR admission (in all cases).

use super::{Engine, R};
use crate::types::{InferCtx, Prim, Row, Type};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Range,
};

type Id = usize;

struct Relation {
    op: &'static str,
    operands: Vec<Type>,
    output: Type,
    span: Range<usize>,
    vars: BTreeSet<u32>,
}

#[derive(Default)]
pub(super) struct Relations {
    next: Id,
    pending: BTreeMap<Id, Relation>,
    watching: HashMap<u32, BTreeSet<Id>>,
    ready: BTreeSet<Id>,
}

impl Relations {
    pub(super) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    fn store(&mut self, id: Id, relation: Relation) {
        for var in &relation.vars {
            self.watching.entry(*var).or_default().insert(id);
        }
        self.pending.insert(id, relation);
    }

    fn take(&mut self, id: Id) -> Relation {
        self.ready.remove(&id);
        let relation = self.pending.remove(&id).expect("pending overload");
        for var in &relation.vars {
            let ids = self.watching.get_mut(var).expect("indexed overload");
            ids.remove(&id);
            if ids.is_empty() {
                self.watching.remove(var);
            }
        }
        relation
    }

    /// Inference unifies through one committing path. Only obligations
    /// watching a variable that may have changed are revisited.
    pub(super) fn wake_after_unify(&mut self, cx: &InferCtx, left: &Type, right: &Type) {
        if self.watching.is_empty() || left == right {
            return;
        }
        for ty in [left, right] {
            ty.visit(|ty| {
                if let Type::Var(id) | Type::Record(Row { tail: Some(id), .. }) = ty {
                    if let Some(entries) = self.watching.get(id) {
                        if cx.variable_linked(*id) {
                            self.ready.extend(entries);
                        }
                    }
                }
            });
        }
    }

    fn watching_any(&self, vars: &BTreeSet<u32>) -> Option<Id> {
        vars.iter()
            .filter_map(|var| self.watching.get(var).and_then(BTreeSet::first))
            .min()
            .copied()
    }
}

impl Engine<'_> {
    /// Initializer/application hints may not have fixed every operand yet.
    /// Retain the existing metavariables; neither clone typing state nor
    /// speculatively bind one of the alternative numeric/collection shapes.
    pub(in crate::infer) fn defer_builtin(
        &mut self,
        op: &'static str,
        operands: Vec<Type>,
        output: Type,
    ) -> R<()> {
        debug_assert!(matches!(op, "@:" | "+" | "-" | "*" | "/" | "-:"));
        let id = self.relations.next;
        self.relations.next += 1;
        let vars = self.relation_vars(&operands, &output);
        self.relations.store(
            id,
            Relation {
                op,
                operands,
                output,
                span: self.active.clone().unwrap_or(self.start..self.start),
                vars,
            },
        );
        self.relations.ready.insert(id);
        Ok(())
    }

    fn relation_vars(&self, operands: &[Type], output: &Type) -> BTreeSet<u32> {
        operands
            .iter()
            .chain([output])
            .flat_map(|ty| self.cx.free_vars(ty))
            .collect()
    }

    fn process_relation(&mut self, id: Id, force: bool) -> R<()> {
        let mut relation = self.relations.take(id);
        let mut operands = relation
            .operands
            .iter()
            .map(|ty| self.cx.resolve(ty))
            .collect::<Vec<_>>();
        let output = self.cx.resolve(&relation.output);
        let start = std::mem::replace(&mut self.start, relation.span.start);
        let span = self.active.replace(relation.span.clone());
        let committed = (|| {
            let ready = if relation.op == "@:" {
                // Source shape alone determines a map contract. Some output
                // constructors (not sequence: a table can map to a sequence)
                // determine the source constructor as well.
                if matches!(operands[1], Type::Var(_)) {
                    if let Some(hint) = self.map_container_hint(Some(&output)) {
                        self.unify(&operands[1], &hint)?;
                        operands[1] = self.cx.resolve(&hint);
                        true
                    } else {
                        false
                    }
                } else {
                    true
                }
            } else {
                // Invert a unique unary domain when possible. A dense
                // shape alone need not yet determine the element domain.
                if relation.op == "-:" && matches!(operands[0], Type::Var(_)) {
                    if let Some(hint) = self.unary_numeric_hint("-:", Some(&output)) {
                        self.unify(&operands[0], &hint)?;
                        operands[0] = self.cx.resolve(&hint);
                    }
                }
                // These scalar results rule out lifted or mixed operands.
                (relation.op != "-:" && matches!(output, Type::Prim(Prim::R | Prim::Cx)))
                    || (matches!(relation.op, "+" | "-" | "*") && output == Type::Prim(Prim::N))
                    || operands.iter().all(|arg| {
                        arg.find_map(|ty| {
                            matches!(ty, Type::Var(_) | Type::Record(Row { tail: Some(_), .. }))
                                .then_some(())
                        })
                        .is_none()
                    })
            };
            if ready || force {
                let ty = self.builtin_types(relation.op, &operands, Some(&output))?;
                self.unify(&ty, &relation.output)?;
                Ok(true)
            } else {
                Ok(false)
            }
        })();
        self.start = start;
        self.active = span;
        if !committed? {
            // Aliasing two metavariables can change the representative watched
            // by this obligation without making a builtin rule selectable.
            relation.vars = self.relation_vars(&relation.operands, &relation.output);
            self.relations.store(id, relation);
        }
        Ok(())
    }

    /// Preserve the established contextual typing of unsuffixed integral
    /// literals without binding an unrelated undecided operand. Restrict
    /// lookup to literal variables in this defaulting region and their
    /// subscribed numeric relations.
    pub(super) fn hint_relation_literals(&mut self, from: usize) -> R<()> {
        fn numeric_leaf(ty: &Type) -> Option<Type> {
            let leaf = match ty {
                Type::Seq(item) => item,
                other => other.array_element().unwrap_or(other),
            };
            matches!(
                leaf,
                Type::Prim(Prim::N | Prim::Z | Prim::D | Prim::Q | Prim::R)
            )
            .then(|| leaf.clone())
        }

        if self.relations.is_empty() || self.literals.len() == from {
            return Ok(());
        }
        let literal_ids = self.literals[from..]
            .iter()
            .filter_map(|(ty, _, _, _)| match self.cx.resolve(ty) {
                Type::Var(id) => Some(id),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        let pending = literal_ids
            .iter()
            .filter_map(|id| self.relations.watching.get(id))
            .flatten()
            .copied()
            .collect::<BTreeSet<_>>();
        for id in pending {
            let Some(relation) = self.relations.pending.get(&id) else {
                continue;
            };
            let op = relation.op;
            if !matches!(op, "+" | "-" | "*" | "/") {
                continue;
            }
            let args = [
                self.cx.resolve(&relation.operands[0]),
                self.cx.resolve(&relation.operands[1]),
            ];
            let output = self.cx.resolve(&relation.output);
            for (i, arg) in args.iter().enumerate() {
                let Type::Var(var) = arg else {
                    continue;
                };
                if literal_ids.contains(var) && !self.cx.variable_linked(*var) {
                    let peer = self.cx.resolve(&args[1 - i]);
                    let hint = numeric_leaf(&peer).or_else(|| {
                        if op != "/" && matches!(output, Type::Prim(_)) {
                            numeric_leaf(&output)
                        } else {
                            None
                        }
                    });
                    if let Some(hint) = hint {
                        self.unify(arg, &hint)?;
                    }
                }
            }
            self.settle_relations()?;
        }
        Ok(())
    }

    pub(super) fn type_has_relations(&self, ty: &Type) -> bool {
        self.relations
            .watching_any(&self.cx.free_vars(ty))
            .is_some()
    }

    /// Run only obligations whose operands or output have changed.
    pub(in crate::infer) fn settle_relations(&mut self) -> R<()> {
        while let Some(&id) = self.relations.ready.first() {
            self.process_relation(id, false)?;
        }
        Ok(())
    }

    /// Schemes have only ordinary rank-one constraints. Before quantifying a
    /// variable watched here, apply an existing type rule (or report its
    /// ambiguity). A monomorphic continuation may still provide evidence
    /// later, but an instance must never lose an unresolved obligation.
    pub(super) fn seal_relations(&mut self, binders: impl Fn(&Self) -> BTreeSet<u32>) -> R<()> {
        self.settle_relations()?;
        while !self.relations.is_empty() {
            let Some(id) = self.relations.watching_any(&binders(self)) else {
                break;
            };
            self.process_relation(id, true)?;
            // Recompute the candidate quantifiers after commitments; selecting
            // an outer constructor may have exposed new element variables.
            self.settle_relations()?;
        }
        Ok(())
    }

    /// Before HIR construction every remaining monomorphic relation must use
    /// the established fallback when available or diagnose its ambiguity.
    pub(super) fn finish_relations(&mut self) -> R<()> {
        self.settle_relations()?;
        while let Some((&id, _)) = self.relations.pending.first_key_value() {
            self.process_relation(id, true)?;
            self.settle_relations()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{InferCtx, Relation, Relations, Row, Type};
    use std::collections::BTreeSet;

    #[test]
    fn worklist_only_wakes_representatives_that_acquire_substitutions() {
        let mut cx = InferCtx::new();
        let left = cx.fresh();
        let right = cx.fresh();
        let row = cx.fresh_row();
        let mut worklist = Relations::default();
        for (id, term) in [left.clone(), right.clone()].into_iter().enumerate() {
            worklist.store(
                id,
                Relation {
                    op: "-:",
                    vars: cx.free_vars(&term),
                    operands: vec![term.clone()],
                    output: term,
                    span: 0..1,
                },
            );
        }
        worklist.store(
            2,
            Relation {
                op: "@:",
                vars: BTreeSet::from([row]),
                operands: vec![],
                output: Type::Record(Row {
                    fields: vec![],
                    tail: Some(row),
                }),
                span: 1..2,
            },
        );

        cx.unify(&left, &right).unwrap();
        worklist.wake_after_unify(&cx, &left, &right);
        assert_eq!(worklist.ready, BTreeSet::from([0]));

        let mut aliased = worklist.take(0);
        aliased.vars = cx.free_vars(&left);
        worklist.store(0, aliased);
        let closed = Type::Record(Row {
            fields: vec![("value".into(), Type::Prim(crate::types::Prim::Z))],
            tail: None,
        });
        let open = worklist.pending[&2].output.clone();
        cx.unify(&open, &closed).unwrap();
        worklist.wake_after_unify(&cx, &open, &closed);
        assert_eq!(worklist.ready, BTreeSet::from([2]));

        let scalar = Type::Prim(crate::types::Prim::Z);
        cx.unify(&right, &scalar).unwrap();
        worklist.wake_after_unify(&cx, &right, &scalar);
        assert_eq!(worklist.ready, BTreeSet::from([0, 1, 2]));
    }
}
