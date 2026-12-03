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
    hir::{ExecutionIr, ExprId, SeededMode, SeededSite, Span},
    hir_eval::resources::{SharedValues, TrackedVec},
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
        let site = SeededSite::admit(ir, origin)?;
        let contract = site.contract(ir)?;
        (site.mode == SeededMode::Fold
            && matches!(contract.accumulator, Type::Prim(_))
            && matches!(contract.item, Type::Prim(_)))
        .then_some(Self {
            origin,
            operands: site.operands,
        })
    }

    /// Recheck against independently admitted HIR. The executable verifier
    /// must also check that these exact definitions reach its register window
    /// in order, and keep the return associated with the requesting frame.
    pub(super) fn verify(self, ir: ExecutionIr<'_>) -> bool {
        Self::admit(ir, self.origin) == Some(self)
    }
}

/// A scan reserves its entire seed-plus-elements prefix before callbacks.
/// Scan and fold have different output policies but share the cursor steps.
#[must_use = "the checked prefix must be published or abandoned"]
pub(in crate::hir_eval) struct SeededPrefix(TrackedVec<V>);

impl SeededPrefix {
    pub(in crate::hir_eval) fn admit(len: usize, seed: &V, span: Span) -> R<Self> {
        let width = len
            .checked_add(1)
            .ok_or_else(|| error(span, "scan allocation exceeds addressable size"))?;
        let mut prefix = TrackedVec::try_with_capacity(width).map_err(|why| error(span, why))?;
        prefix
            .try_push(seed.clone())
            .map_err(|why| error(span, why))?;
        Ok(Self(prefix))
    }

    pub(in crate::hir_eval) fn append(&mut self, value: &V, span: Span) -> R<()> {
        self.0
            .try_push(value.clone())
            .map_err(|why| error(span, why))
    }

    pub(in crate::hir_eval) fn publish(self) -> V {
        V::Sequence(SharedValues::from_tracked(self.0))
    }
}

pub(super) trait SeededOutput {
    fn append(&mut self, value: &V, span: Span) -> R<()>;
    fn finish(self, value: V) -> V;
}

// Keep the existing fold continuation's output state zero-sized.
impl SeededOutput for () {
    fn append(&mut self, _: &V, _: Span) -> R<()> {
        Ok(())
    }
    fn finish(self, value: V) -> V {
        value
    }
}

impl SeededOutput for SeededPrefix {
    fn append(&mut self, value: &V, span: Span) -> R<()> {
        Self::append(self, value, span)
    }
    fn finish(self, _: V) -> V {
        self.publish()
    }
}

// One continuing machine custody class handles Fold and Scan. The former
// has no prefix allocation; the latter admits its full backing up front.
impl SeededOutput for Option<SeededPrefix> {
    fn append(&mut self, value: &V, span: Span) -> R<()> {
        match self {
            Some(prefix) => prefix.append(value, span),
            None => Ok(()),
        }
    }

    fn finish(self, value: V) -> V {
        self.map_or(value, SeededPrefix::publish)
    }
}

#[must_use = "a ready fold must either finish or issue a checked callback"]
pub(super) struct ReadyFold<O = ()> {
    cursor: Cursor<O>,
    accumulator: V,
}

struct Cursor<O> {
    reducer: V,
    source: SharedValues<V>,
    output: O,
    index: usize,
    span: Span,
}

pub(super) enum Step<O = ()> {
    Done(V),
    Call(Callback<O>),
}

#[must_use = "the machine must issue this callback and retain its return token"]
pub(super) struct Callback<O = ()> {
    pub(super) callee: V,
    pub(super) argument: V,
    pub(super) span: Span,
    pub(super) return_to: PendingFold<O>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Stage {
    Prefix,
    Element,
}

#[must_use = "the activation that received this token must return through it"]
pub(super) struct PendingFold<O = ()> {
    cursor: Cursor<O>,
    stage: Stage,
    frame_mark: usize,
}

pub(super) enum Resumed<O = ()> {
    Call(Callback<O>),
    Element(CompletedElement<O>),
}

#[must_use = "complete the per-element scope before entering the next element"]
pub(super) struct CompletedElement<O = ()> {
    fold: ReadyFold<O>,
    frame_mark: usize,
}

impl ReadyFold {
    pub(super) fn start(reducer: V, seed: V, source: V, span: Span) -> R<Self> {
        Self::with_output(reducer, seed, source, span, |_, _, _| Ok(()))
    }
}

impl ReadyFold<Option<SeededPrefix>> {
    pub(super) fn seeded(mode: SeededMode, reducer: V, seed: V, source: V, span: Span) -> R<Self> {
        Self::with_output(
            reducer,
            seed,
            source,
            span,
            |width, seed, span| match mode {
                SeededMode::Fold => Ok(None),
                SeededMode::Scan => SeededPrefix::admit(width, seed, span).map(Some),
            },
        )
    }
}

impl<O: SeededOutput> ReadyFold<O> {
    /// The dispatcher enters only for an admitted strict seeded reduction. Like
    /// the reference kernel, reject a malformed source before using a seed or
    /// requesting any callback. Taking the backing never copies its slots.
    fn with_output(
        reducer: V,
        seed: V,
        source: V,
        span: Span,
        admit: impl FnOnce(usize, &V, Span) -> R<O>,
    ) -> R<Self> {
        let V::Sequence(source) = source else {
            return Err(error(span, "expected a sequence"));
        };
        let output = admit(source.len(), &seed, span)?;
        Ok(Self {
            cursor: Cursor {
                reducer,
                source,
                output,
                index: 0,
                span,
            },
            accumulator: seed,
        })
    }

    /// Sample the existing frame-arena mark at the start of the element,
    /// before its first unary application. The empty path touches no reducer.
    pub(super) fn step(self, frame_mark: usize) -> Step<O> {
        let Self {
            cursor,
            accumulator,
        } = self;
        if cursor.index == cursor.source.len() {
            return Step::Done(cursor.output.finish(accumulator));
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

impl<O: SeededOutput> PendingFold<O> {
    pub(super) fn stamp(&self) -> (Stage, usize) {
        (self.stage, self.cursor.index)
    }

    /// The token belongs to the activation that is returning. The first
    /// application need not be a binding-only partial application: it can
    /// execute arbitrary admitted code and produce a new callable. Only
    /// obtain its element operand after it has returned successfully.
    pub(super) fn resume(self, outcome: R<V>) -> R<Resumed<O>> {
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

impl<O: SeededOutput> CompletedElement<O> {
    /// The dispatcher supplies the same lease/reclamation rule as
    /// `checked_frame_scope`. The residual callable was allowed to use the
    /// first application's activation, so reclamation at the first return
    /// instead would be unsound. There's no successful materialisation or
    /// reclamation based on a failure's unrelated payload type.
    pub(super) fn finish(mut self, reclaim: impl FnOnce(usize, &V)) -> R<ReadyFold<O>> {
        let accumulator = &self.fold.accumulator;
        reclaim(self.frame_mark, accumulator);
        let cursor = &mut self.fold.cursor;
        // Scan publishes a prefix value only after both callback stages
        // have completed and the ordinary per-element scope is settled.
        cursor.output.append(accumulator, cursor.span)?;
        Ok(self.fold)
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

    fn call<O>(step: Step<O>) -> Callback<O> {
        let Step::Call(call) = step else {
            panic!("expected a callback");
        };
        assert_eq!(call.span, SPAN);
        call
    }

    fn element_call<O: SeededOutput>(pending: PendingFold<O>, callee: V) -> Callback<O> {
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
        let Ok(fold) = completed.finish(|mark, value| {
            assert_eq!(mark, 7);
            assert!(matches!(value, V::Bool(true)));
        }) else {
            panic!("fold has no output allocation")
        };

        let first = call(fold.step(11));
        assert!(matches!(first.callee, V::Bool(false)));
        assert!(matches!(first.argument, V::Bool(true)));
        let next = element_call(first.return_to, V::Char('g'));
        assert!(matches!(next.callee, V::Char('g')));
        assert!(matches!(next.argument, V::Char('b')));
        let Ok(Resumed::Element(completed)) = next.return_to.resume(Ok(V::Char('r'))) else {
            panic!("expected final element to finish");
        };
        let Ok(fold) = completed.finish(|mark, value| {
            assert_eq!(mark, 11);
            assert!(matches!(value, V::Char('r')));
        }) else {
            panic!("fold has no output allocation")
        };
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

    fn scan(source: &[V]) -> R<ReadyFold<SeededPrefix>> {
        ReadyFold::with_output(
            V::Unit,
            V::Char('s'),
            V::Sequence(source.into()),
            SPAN,
            SeededPrefix::admit,
        )
    }

    #[test]
    fn continuatio_seeded_prefix_is_admitted_once_and_published_after_return() {
        use crate::hir_eval::{resources, RuntimeOptions};
        let slot = std::mem::size_of::<V>();
        let source = [V::Char('a'), V::Char('b')];
        let mut options = RuntimeOptions::default();
        options.resources.max_memory = 3 * slot - 1;
        {
            let scope = resources::enter_profiled(options).unwrap();
            let Err(Control::Fatal(error)) = scan(&source) else {
                panic!("the complete prefix must be admitted before the first reducer stage")
            };
            assert_eq!(error.start, SPAN.start);
            assert_eq!(
                error.message,
                "R0001: tracked runtime memory limit exceeded"
            );
            assert_eq!(scope.tracked_live_bytes(), 0);
        }

        options.resources.max_memory += 1;
        let scope = resources::enter_profiled(options).unwrap();
        let Ok(mut ready) = scan(&source) else {
            panic!("exact prefix cap")
        };
        assert_eq!(scope.tracked_live_bytes(), 3 * slot);
        for (mark, before, next) in [(1, 's', 'a'), (2, 'a', 'b')] {
            let first = call(ready.step(mark));
            assert!(matches!(first.argument, V::Char(c) if c == before));
            let next_call = element_call(first.return_to, V::Unit);
            assert!(matches!(next_call.argument, V::Char(c) if c == next));
            let Ok(Resumed::Element(completed)) = next_call.return_to.resume(Ok(V::Char(next)))
            else {
                panic!("second stage completes the element")
            };
            let Ok(next_ready) = completed.finish(|at, value| {
                assert_eq!(at, mark);
                assert!(matches!(value, V::Char(c) if *c == next));
            }) else {
                panic!("append must reuse the already admitted prefix")
            };
            ready = next_ready;
            assert_eq!(scope.tracked_live_bytes(), 3 * slot);
        }
        let Step::Done(V::Sequence(prefix)) = ready.step(3) else {
            panic!("complete prefix")
        };
        assert!(matches!(
            &*prefix,
            [V::Char('s'), V::Char('a'), V::Char('b')]
        ));
        assert_eq!(scope.tracked_live_bytes(), 3 * slot);
        drop(prefix);
        assert_eq!(scope.tracked_live_bytes(), 0);

        let Ok(empty) = scan(&[]) else {
            panic!("one seed slot fits")
        };
        let Step::Done(V::Sequence(prefix)) = empty.step(0) else {
            panic!("empty scan has its seed and no calls")
        };
        assert!(matches!(&*prefix, [V::Char('s')]));
    }

    #[test]
    fn continuatio_cancelled_reducer_releases_the_unpublished_prefix_at_either_stage() {
        use crate::hir_eval::{cancellation, resources, CancellationToken, RuntimeOptions};
        let scope = resources::enter_profiled(RuntimeOptions::default()).unwrap();
        for second in [false, true] {
            let Ok(ready) = scan(&[V::Unit, V::Unit]) else {
                panic!("prefix fits")
            };
            let first = call(ready.step(0));
            let pending = if second {
                element_call(first.return_to, V::Unit).return_to
            } else {
                first.return_to
            };
            assert!(scope.tracked_live_bytes() > 0);
            let token = CancellationToken::new();
            let _cancel = cancellation::Scope::enter(Some(&token));
            token.cancel();
            let origin = Span::new(20, 24);
            let Err(Control::Fatal(error)) =
                pending.resume(cancellation::checkpoint(origin).map(|()| V::Unit))
            else {
                panic!("cancellation cannot publish a prefix or schedule another element")
            };
            assert_eq!(error.start, origin.start);
            assert_eq!(error.message, "R0001: execution cancelled");
            assert_eq!(scope.tracked_live_bytes(), 0);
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

#[cfg(test)]
mod gate_tests;
