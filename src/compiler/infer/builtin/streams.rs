//! Lazy stream types. Callback evidence is established at construction.
use super::super::{f, o, p, s, Engine, Env, R};
use crate::{
    hir::CoreOp,
    parser::Expr,
    types::{Prim, Type},
};

impl Engine<'_> {
    fn stream_signature(&mut self, op: CoreOp, want: Option<&Type>) -> (Vec<Type>, Type) {
        use CoreOp::*;
        let natural = p(Prim::N);
        let want = want.and_then(|ty| self.resolve_hint(ty));
        let stream_item = want.as_ref().and_then(Type::stream_element);
        let hinted = match (op, want.as_ref(), stream_item) {
            (
                StreamFlatMap | StreamMap | StreamFold | StreamFoldWith | StreamScan
                | StreamWindowMap | StreamBatchMap,
                _,
                _,
            ) => None,
            (StreamBatch | StreamWindow, _, Some(Type::Seq(item)))
            | (StreamCollect, Some(Type::Seq(item)), _) => Some(item.as_ref()),
            (StreamBatch | StreamWindow | StreamCollect, _, _) => None,
            (_, _, item) => item,
        };
        let item = hinted.cloned().unwrap_or_else(|| self.cx.fresh());
        let source = Type::stream(item.clone());
        match op {
            StreamFrom => (vec![s(item)], source),
            StreamRange => (
                vec![natural.clone(), natural.clone()],
                Type::stream(natural),
            ),
            StreamUnfold => {
                let state = self.cx.fresh();
                let advance = o(Type::Tuple(vec![item, state.clone()]));
                (vec![state.clone(), f(state, advance)], source)
            }
            StreamIterate => (vec![f(item.clone(), item.clone()), item], source),
            StreamRepeat => (vec![item], source),
            StreamConcat | StreamInterleave => (vec![source.clone(), source.clone()], source),
            StreamZip => {
                let (left, right) = match stream_item {
                    Some(Type::Tuple(items)) if items.len() == 2 => {
                        (items[0].clone(), items[1].clone())
                    }
                    _ => (self.cx.fresh(), self.cx.fresh()),
                };
                (
                    vec![Type::stream(left.clone()), Type::stream(right.clone())],
                    Type::stream(Type::Tuple(vec![left, right])),
                )
            }
            StreamFlatMap => {
                let mapped = stream_item.cloned().unwrap_or_else(|| self.cx.fresh());
                let output = Type::stream(mapped);
                (vec![f(item, output.clone()), source], output)
            }
            StreamMap => {
                let mapped = stream_item.cloned().unwrap_or_else(|| self.cx.fresh());
                (vec![f(item, mapped.clone()), source], Type::stream(mapped))
            }
            StreamFilter | StreamTakeWhile => (vec![f(item, p(Prim::B)), source.clone()], source),
            StreamTake | StreamDrop => (vec![natural, source.clone()], source),
            StreamBatch | StreamWindow => (vec![natural, source], Type::stream(s(item))),
            StreamWindowMap | StreamBatchMap => {
                let mapped = stream_item.cloned().unwrap_or_else(|| self.cx.fresh());
                (
                    vec![natural, f(s(item), mapped.clone()), source],
                    Type::stream(mapped),
                )
            }
            StreamFold | StreamFoldWith | StreamScan => {
                let (hint, seed_position) = if op == StreamScan {
                    (stream_item.cloned(), 1)
                } else {
                    (want, op.stream_fold_seed().expect("fold operand roles"))
                };
                let acc = hint.unwrap_or_else(|| self.cx.fresh());
                let callback = f(acc.clone(), f(item, acc.clone()));
                let mut operands = vec![acc.clone(), callback, source];
                operands.swap(0, seed_position);
                let out = if op == StreamScan {
                    Type::stream(acc)
                } else {
                    acc
                };
                (operands, out)
            }
            StreamCollect => (vec![source], s(item)),
            _ => unreachable!("registered stream operation"),
        }
    }

    pub(super) fn stream_types(&mut self, op: CoreOp, xs: &[Type], want: Option<&Type>) -> R<Type> {
        let (expected, out) = self.stream_signature(op, want);
        for (actual, expected) in xs.iter().zip(&expected) {
            self.unify(actual, expected)?;
        }
        Ok(out)
    }

    pub(super) fn stream_call(
        &mut self,
        env: &Env,
        op: CoreOp,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        self.stream_call_with_source(env, op, args, None, want, effect)
    }

    pub(super) fn stream_call_with_source(
        &mut self,
        env: &Env,
        op: CoreOp,
        args: &[Expr],
        source: Option<(usize, &Type)>,
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        use CoreOp::*;
        let (expected, out) = self.stream_signature(op, want);
        // Infer the source before its callback, so an overloaded reference
        // sees the checked element type. Runtime operand order is unchanged.
        let order: &[usize] = match op {
            StreamFlatMap | StreamMap | StreamFilter | StreamTakeWhile | StreamIterate => &[1, 0],
            StreamFold => &[2, 0, 1],
            StreamFoldWith | StreamScan => &[2, 1, 0],
            StreamWindowMap | StreamBatchMap => &[2, 0, 1],
            StreamTake | StreamDrop | StreamBatch | StreamWindow | StreamRange | StreamUnfold
            | StreamZip | StreamConcat | StreamInterleave => &[0, 1],
            _ => &[0],
        };
        let mut never = false;
        for &i in order {
            if let Some((_, checked)) = source.filter(|(index, _)| *index == i) {
                self.unify(checked, &expected[i])?;
                never |= checked == &Type::Never;
            } else {
                let ty = self.expr(env, &args[i], Some(&expected[i]), effect)?;
                never |= ty == Type::Never;
            }
        }
        Ok(if never { Type::Never } else { out })
    }
}
