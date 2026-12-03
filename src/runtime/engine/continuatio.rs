//! Split-phase contract for the VM's strict seeded sequence fold.
//!
//! The cursor owns the sequence backing and reducer until completion. A call
//! hands a single, non-cloneable return token to the dispatcher's activation
//! continuation. It must not invoke the reducer itself: both application
//! stages use the shared VM/HIR call ABI, including its work and cancellation
//! checkpoints. A callback failure consumes the token without starting its
//! next stage or another input element.

use super::{error, R, V};
use crate::{
    hir::{CoreOp, ExecutionIr, ExprId, ExprKind, Span, Target},
    hir_eval::resources::SharedValues,
    types::Type,
};

/// The exact authored operands of a checked seeded sequence fold. This does
/// not, by itself, establish either callback body's eligibility for the VM.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FoldSite {
    pub(super) origin: ExprId,
    pub(super) operands: [ExprId; 3],
}

impl FoldSite {
    pub(super) fn admit(ir: ExecutionIr<'_>, origin: ExprId) -> Option<Self> {
        let program = ir.program();
        let node = program.arena.get(origin.0)?;
        let ExprKind::Call(Target::Builtin(CoreOp::Fold), args) = &node.kind else {
            return None;
        };
        let [callback, seed, source] = args[..] else {
            return None;
        };
        let [callback_type, seed_type, source_type] =
            [callback, seed, source].map(|id| &program.node(id).ty);
        let Type::Seq(item_type) = source_type else {
            return None;
        };
        let Type::Fun(first, rest) = callback_type else {
            return None;
        };
        let Type::Fun(second, output) = rest.as_ref() else {
            return None;
        };
        if matches!(seed_type, Type::Prim(_))
            && matches!(item_type.as_ref(), Type::Prim(_))
            && first.as_ref() == seed_type
            && second == item_type
            && output.as_ref() == seed_type
            && &node.ty == seed_type
            && node.lift_mode.is_none()
        {
            Some(Self {
                origin,
                operands: [callback, seed, source],
            })
        } else {
            None
        }
    }

    /// Recheck against independently admitted HIR. The executable verifier
    /// must also check that these exact definitions reach its register window
    /// in order, and keep the return associated with the requesting frame.
    pub(super) fn verify(self, ir: ExecutionIr<'_>) -> bool {
        Self::admit(ir, self.origin) == Some(self)
    }
}

#[must_use = "a ready fold must either finish or issue a checked callback"]
pub(super) struct ReadyFold {
    cursor: Cursor,
    accumulator: V,
}

struct Cursor {
    reducer: V,
    source: SharedValues<V>,
    index: usize,
    span: Span,
}

pub(super) enum Step {
    Done(V),
    Call(Callback),
}

#[must_use = "the machine must issue this callback and retain its return token"]
pub(super) struct Callback {
    pub(super) callee: V,
    pub(super) argument: V,
    pub(super) span: Span,
    pub(super) return_to: PendingFold,
}

enum Stage {
    Prefix,
    Element,
}

#[must_use = "the activation that received this token must return through it"]
pub(super) struct PendingFold {
    cursor: Cursor,
    stage: Stage,
    frame_mark: usize,
}

pub(super) enum Resumed {
    Call(Callback),
    Element(CompletedElement),
}

#[must_use = "complete the per-element scope before entering the next element"]
pub(super) struct CompletedElement {
    fold: ReadyFold,
    frame_mark: usize,
}

impl ReadyFold {
    /// The dispatcher enters only for an admitted strict sequence fold. Like
    /// the reference kernel, reject a malformed source before using a seed or
    /// requesting any callback. Taking the backing never copies its slots.
    pub(super) fn start(reducer: V, seed: V, source: V, span: Span) -> R<Self> {
        let V::Sequence(source) = source else {
            return Err(error(span, "expected a sequence"));
        };
        Ok(Self {
            cursor: Cursor {
                reducer,
                source,
                index: 0,
                span,
            },
            accumulator: seed,
        })
    }

    /// Sample the existing frame-arena mark at the start of the element,
    /// before its first unary application. The empty path touches no reducer.
    pub(super) fn step(self, frame_mark: usize) -> Step {
        let Self {
            cursor,
            accumulator,
        } = self;
        if cursor.index == cursor.source.len() {
            return Step::Done(accumulator);
        }
        Step::Call(Callback {
            callee: cursor.reducer.clone(),
            argument: accumulator,
            span: cursor.span,
            return_to: PendingFold {
                cursor,
                stage: Stage::Prefix,
                frame_mark,
            },
        })
    }
}

impl PendingFold {
    /// The token belongs to the activation that is returning. The first
    /// application need not be a binding-only partial application: it can
    /// execute arbitrary admitted code and produce a new callable. Only
    /// obtain its element operand after it has returned successfully.
    pub(super) fn resume(self, outcome: R<V>) -> R<Resumed> {
        let value = outcome?;
        let Self {
            mut cursor,
            stage,
            frame_mark,
        } = self;
        match stage {
            Stage::Prefix => {
                // An initial call can only be issued with index < source.len.
                // The cursor is immutable until the second stage succeeds.
                let argument = cursor.source[cursor.index].clone();
                Ok(Resumed::Call(Callback {
                    callee: value,
                    argument,
                    span: cursor.span,
                    return_to: Self {
                        cursor,
                        stage: Stage::Element,
                        frame_mark,
                    },
                }))
            }
            Stage::Element => {
                cursor.index += 1;
                Ok(Resumed::Element(CompletedElement {
                    fold: ReadyFold {
                        cursor,
                        accumulator: value,
                    },
                    frame_mark,
                }))
            }
        }
    }
}

impl CompletedElement {
    /// The dispatcher supplies the same lease/reclamation rule as
    /// `checked_frame_scope`. The residual callable was allowed to use the
    /// first application's activation, so reclamation at the first return
    /// instead would be unsound. There's no successful materialisation or
    /// reclamation based on a failure's unrelated payload type.
    pub(super) fn finish(self, reclaim: impl FnOnce(usize, &V)) -> ReadyFold {
        reclaim(self.frame_mark, &self.fold.accumulator);
        self.fold
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hir::BoundaryId,
        hir_eval::engine::{Control, Failure},
    };
    use std::rc::Rc;

    const SPAN: Span = Span::new(12, 19);

    fn ready(source: &[V]) -> ReadyFold {
        ReadyFold::start(V::Bool(false), V::Unit, V::Sequence(source.into()), SPAN)
            .ok()
            .expect("well-formed fold input")
    }

    fn call(step: Step) -> Callback {
        let Step::Call(call) = step else {
            panic!("expected a callback");
        };
        assert_eq!(call.span, SPAN);
        call
    }

    fn element_call(pending: PendingFold, callee: V) -> Callback {
        let Ok(Resumed::Call(call)) = pending.resume(Ok(callee)) else {
            panic!("expected to apply the newly returned callable");
        };
        assert_eq!(call.span, SPAN);
        call
    }

    #[test]
    fn continuatio_fold_site_checks_operation_and_authored_operand_identity() {
        use crate::semantic::{prepare, Mode};
        let source = r#"
add(a:z,b:z):z := + a b
scalar := /: add 1z [2z 3z]
scan := \: add 1z [2z 3z]
dense := /: add 1z [|2z 3z]
optional := /: add 1z (?1 2z)
"#;
        let parsed = crate::parser::parse(source).unwrap();
        let prepared = prepare(&parsed, Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let mut sites = ir
            .program()
            .arena
            .iter()
            .enumerate()
            .filter_map(|(index, _)| FoldSite::admit(ir, ExprId(index)));
        let site = sites.next().expect("strict sequence seeded fold");
        assert!(
            sites.next().is_none(),
            "unsupported shapes and scan stay HIR"
        );
        assert!(site.verify(ir));
        let mut forged = site;
        forged.operands.swap(1, 2);
        assert!(!forged.verify(ir), "operand order is not just an arity");
        forged = site;
        forged.operands[0] = site.operands[1];
        assert!(!forged.verify(ir), "the callback cannot be substituted");
        assert!(FoldSite::admit(ir, ExprId(usize::MAX)).is_none());
    }

    #[test]
    fn continuatio_empty_fold_does_not_request_a_callback() {
        assert!(matches!(ready(&[]).step(7), Step::Done(V::Unit)));
    }

    #[test]
    fn continuatio_callback_returns_preserve_order_and_scope_between_stages() {
        let fold = ready(&[V::Char('a'), V::Char('b')]);
        let first = call(fold.step(7));
        assert!(matches!(first.callee, V::Bool(false)));
        assert!(matches!(first.argument, V::Unit));

        let next = element_call(first.return_to, V::Char('f'));
        assert!(matches!(next.callee, V::Char('f')));
        assert!(matches!(next.argument, V::Char('a')));
        let Ok(Resumed::Element(completed)) = next.return_to.resume(Ok(V::Bool(true))) else {
            panic!("expected one finished element");
        };
        let fold = completed.finish(|mark, value| {
            assert_eq!(mark, 7);
            assert!(matches!(value, V::Bool(true)));
        });

        let first = call(fold.step(11));
        assert!(matches!(first.callee, V::Bool(false)));
        assert!(matches!(first.argument, V::Bool(true)));
        let next = element_call(first.return_to, V::Char('g'));
        assert!(matches!(next.callee, V::Char('g')));
        assert!(matches!(next.argument, V::Char('b')));
        let Ok(Resumed::Element(completed)) = next.return_to.resume(Ok(V::Char('r'))) else {
            panic!("expected final element to finish");
        };
        let fold = completed.finish(|mark, value| {
            assert_eq!(mark, 11);
            assert!(matches!(value, V::Char('r')));
        });
        assert!(matches!(fold.step(13), Step::Done(V::Char('r'))));
    }

    #[test]
    fn continuatio_callback_failure_cannot_issue_another_call_or_close_as_success() {
        let source = [V::Unit, V::Unit];
        let origin = Span::new(3, 9);
        for pending in [
            call(ready(&source).step(7)).return_to,
            element_call(call(ready(&source).step(8)).return_to, V::Bool(true)).return_to,
        ] {
            let original = Failure::new(Rc::new(V::Char('e')), origin, None);
            let Err(Control::Raise { boundary, failure }) = pending.resume(Err(Control::Raise {
                boundary: BoundaryId(10),
                failure: original.clone(),
            })) else {
                panic!("raise must leave the fold immediately");
            };
            assert_eq!(boundary, BoundaryId(10));
            assert_eq!(failure.origin, origin);
            assert!(Rc::ptr_eq(&original, &failure));
        }
        for pending in [
            call(ready(&source).step(7)).return_to,
            element_call(call(ready(&source).step(8)).return_to, V::Bool(true)).return_to,
        ] {
            let Err(Control::Fatal(error)) =
                pending.resume(Err(error(origin, "execution cancelled")))
            else {
                panic!("cancellation must leave the fold immediately");
            };
            assert_eq!(error.start, origin.start);
            assert_eq!(error.message, "R0001: execution cancelled");
        }
    }

    #[test]
    fn continuatio_non_sequence_fails_before_any_reducer_can_be_requested() {
        let Err(Control::Fatal(error)) = ReadyFold::start(V::Unit, V::Unit, V::Unit, SPAN) else {
            panic!("malformed operand must not be admitted");
        };
        assert_eq!(error.start, SPAN.start);
        assert_eq!(error.message, "R0001: expected a sequence");
    }
}
