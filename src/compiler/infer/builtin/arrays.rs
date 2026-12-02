//! Checked signatures and bidirectional elaboration of the array primitives.
use super::super::{f, function, o, p, s, Engine, Env, R};
use crate::types::{Class, Prim, Type};
use crate::{core::derivatio::PAIR_MAP, parser::Expr};

/// Callback operands are resolved after their data inputs, so concrete
/// element types can guide lambdas and instantiate polymorphic references.
/// This is inference order only; evaluation order is unchanged.
const CALLBACKS: &[(&str, usize)] = &[
    ("arr.map", 0),
    ("arr.zip", 0),
    (PAIR_MAP, 0),
    ("arr.outer", 0),
    ("arr.rankmap", 1),
    ("@[]", 1),
    ("@[", 0),
    ("@]", 0),
    ("@][", 1),
    ("arr.@[]", 2),
    ("arr.rank2", 1),
    ("arr.reds", 1),
    ("arr.folds", 1),
    ("arr.scan", 0),
    (crate::core::derivatio::SCAN, 0),
    (crate::core::derivatio::SCAN_AXIS, 1),
    ("arr.grade", 0),
    ("arr.red", 1),
    ("arr.fold", 1),
    ("arr.scana", 1),
];

impl Engine<'_> {
    fn array_signature(&mut self, op: &str) -> (Vec<Type>, Type, Option<Type>) {
        let n = p(Prim::N);
        let dims = s(n.clone());
        let a = self.cx.fresh();
        let b = self.cx.fresh();
        let c = self.cx.fresh();
        let array = Type::dense_array;
        let aa = array(a.clone());
        let sa = s(a.clone());
        let order_key = (op == "arr.grade").then(|| b.clone());
        let (inputs, output) = match op {
            "arr.reshape" => (vec![dims, sa], aa),
            "arr.shape" => (vec![aa], dims),
            "arr.ravel" => (vec![aa], sa),
            "arr.at" => (vec![dims, aa], o(a)),
            "arr.get" => (vec![dims, aa], a),
            "arr.map" => (vec![f(a, b.clone()), aa], array(b)),
            "arr.zip" | "arr.outer" => {
                (vec![f(a, f(b.clone(), c.clone())), aa, array(b)], array(c))
            }
            PAIR_MAP => (vec![f(a, f(b.clone(), c.clone())), sa, s(b)], s(c)),
            "arr.rankmap" => (vec![n, f(aa.clone(), b.clone()), aa], array(b)),
            "arr.rank2" => (
                vec![
                    dims,
                    f(aa.clone(), f(array(b.clone()), c.clone())),
                    aa,
                    array(b),
                ],
                array(c),
            ),
            "\0contractio.contract" => (
                vec![
                    dims.clone(),
                    dims,
                    f(c.clone(), f(c.clone(), c.clone())),
                    f(a, f(b.clone(), c.clone())),
                    aa,
                    array(b),
                ],
                array(o(c)),
            ),
            "arr.stack" => (vec![dims, array(aa.clone())], aa),
            "arr.reds" => (
                vec![dims, f(a.clone(), f(a.clone(), a.clone())), aa],
                array(o(a)),
            ),
            "arr.folds" => (
                vec![dims, f(b.clone(), f(a, b.clone())), b.clone(), aa],
                array(b),
            ),
            "arr.gather" => (vec![n, dims, aa.clone()], o(aa)),
            "arr.scatter" => (vec![n, dims, aa.clone(), aa.clone()], o(aa)),
            "arr.window" => (vec![dims.clone(), dims, aa.clone()], aa),
            "arr.@[]" => (
                vec![dims.clone(), dims, f(aa.clone(), b.clone()), aa],
                array(b),
            ),
            "@[]" | "@][" => (vec![n, f(sa.clone(), b.clone()), sa], s(b)),
            "@[" | "@]" => (vec![f(sa.clone(), b.clone()), sa], s(b)),
            crate::core::derivatio::SCAN => {
                (vec![f(a.clone(), f(a.clone(), a.clone())), sa.clone()], sa)
            }
            crate::core::derivatio::SCAN_AXIS => {
                (vec![n, f(a.clone(), f(a.clone(), a)), aa.clone()], aa)
            }
            "arr.scan" => (vec![f(b.clone(), f(a, b.clone())), b.clone(), aa], array(b)),
            "arr.windows" => (vec![n, sa.clone()], s(sa)),
            "arr.select" => (vec![dims, sa.clone()], o(sa)),
            "arr.grade" => (vec![f(a, b.clone()), sa], dims),
            "arr.permute" => (vec![dims, sa.clone()], sa),
            "arr.sum_axis" => (vec![n, aa.clone()], aa),
            crate::core::derivatio::SUM_AXES => (vec![dims, aa.clone()], aa),
            "arr.axes" => (vec![dims, aa.clone()], aa),
            "arr.sect" => (vec![dims.clone(), dims, aa.clone()], aa),
            "arr.red" => (
                vec![n, f(a.clone(), f(a.clone(), a.clone())), aa],
                array(o(a)),
            ),
            "arr.fold" | "arr.scana" => (
                vec![n, f(b.clone(), f(a, b.clone())), b.clone(), aa],
                array(b),
            ),
            "arr.diag" => (vec![aa.clone()], aa),
            _ => unreachable!("unrecognized array primitive: {op}"),
        };
        (inputs, output, order_key)
    }

    pub(super) fn array_call(
        &mut self,
        env: &Env,
        op: &str,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        use crate::core::applicatio::{CARTESIAN_MAP, RANK_MAP};
        if matches!(op, RANK_MAP | CARTESIAN_MAP) {
            let ranked = op == RANK_MAP;
            let callback_index = usize::from(ranked);
            let rank_type = if ranked {
                let ranks = s(p(Prim::N));
                self.expr(env, &args[0], Some(&ranks), effect)?
            } else {
                p(Prim::N)
            };
            let input = self.expr(env, &args[callback_index + 1], None, effect)?;
            if rank_type == Type::Never || input == Type::Never {
                self.expr(env, &args[callback_index], None, effect)?;
                return Ok(Type::Never);
            }
            let cells = self.dense_many_parameters(&input, ranked)?;
            let result = want
                .and_then(Type::array_element)
                .cloned()
                .unwrap_or_else(|| self.cx.fresh());
            let callback = function(cells.into_iter(), result.clone());
            let actual = self.expr(env, &args[callback_index], Some(&callback), effect)?;
            return Ok(if actual == Type::Never {
                Type::Never
            } else {
                Type::dense_array(result)
            });
        }
        if op == "form" {
            let shape = self.expr(env, &args[0], Some(&s(p(Prim::N))), effect)?;
            let target = want.map(|w| self.resolve(w)).transpose()?;
            let item_type = target.as_ref().and_then(Type::array_element).cloned();
            let items = if matches!(&args[1], Expr::Array(_)) {
                let expected = item_type.map(s);
                self.expr(env, &args[1], expected.as_ref(), effect)?
            } else {
                self.expr(env, &args[1], None, effect)?
            };
            if shape == Type::Never || items == Type::Never {
                return Ok(Type::Never);
            }
            return self.form_type(&items);
        }
        if let Some(axes) = contraction_axes(op) {
            let axis_type = s(p(Prim::N));
            let args = args
                .iter()
                .enumerate()
                .map(|(i, arg)| self.expr(env, arg, (i < axes).then_some(&axis_type), effect))
                .collect::<R<Vec<_>>>()?;
            if args.contains(&Type::Never) {
                return Ok(Type::Never);
            }
            return self.contraction_type(op, &args, want);
        }
        let spec = crate::builtins::lookup(op).and_then(|spec| spec.op);
        let checked_source = if let Some(
            kind @ (crate::hir::CoreOp::SequenceWindowMap | crate::hir::CoreOp::SequenceBlockMap),
        ) = spec
        {
            let mut source_form = &args[2];
            while let Expr::Block(_, Some(tail)) = source_form {
                source_form = tail;
            }
            let hint = self.collection_output_hint(kind, want);
            if hint.is_none()
                && (matches!(source_form, Expr::Array(_))
                    || matches!(source_form, Expr::Call(name, _) if name == "@1")
                    || want.is_some_and(|ty| matches!(self.resolve_hint(ty), Some(Type::Seq(_)))))
            {
                // Keep eager bidirectional context for literals and injections.
                None
            } else {
                let source = self.expr(env, &args[2], hint.as_ref(), effect)?;
                if let Some(kernel) = kind.collection_kernel(&self.resolve(&source)?) {
                    return self.stream_call_with_source(
                        env,
                        kernel,
                        args,
                        Some((2, &source)),
                        want,
                        effect,
                    );
                }
                Some(source)
            }
        } else {
            None
        };
        if op == "\0contractio.contract" {
            let (inputs, output, _) = self.array_signature(op);
            if let Some(w) = want {
                self.unify(&output, w)?;
            }
            let mut bottom = false;
            // Data first for inference only. The generated call still
            // evaluates reducer, pair function, and operands in written order.
            for i in [0, 1, 4, 5, 3, 2] {
                bottom |= self.expr(env, &args[i], Some(&inputs[i]), effect)? == Type::Never;
            }
            return Ok(if bottom { Type::Never } else { output });
        }
        let (inputs, output, order_key) = self.array_signature(op);
        if let Some(w) = want {
            self.unify(&output, w)?;
        }
        let callback = CALLBACKS.iter().find_map(|&(n, i)| (n == op).then_some(i));
        let mut bottom = false;
        for (i, (arg, expected)) in args.iter().zip(&inputs).enumerate() {
            if let (2, Some(source)) = (i, &checked_source) {
                self.unify(source, expected)?;
                bottom |= source == &Type::Never;
            } else if callback != Some(i) {
                bottom |= self.expr(env, arg, Some(expected), effect)? == Type::Never;
            }
        }
        if let Some(i) = callback {
            bottom |= self.expr(env, &args[i], Some(&inputs[i]), effect)? == Type::Never;
        }
        if let Some(key) = order_key {
            self.req(Class::Ord, &key)?;
        }
        if matches!(op, "arr.sum_axis" | crate::core::derivatio::SUM_AXES) {
            self.req(
                Class::Num,
                output.array_element().expect("array sum element"),
            )?;
        }
        Ok(if bottom { Type::Never } else { output })
    }

    fn dense_many_parameters(&mut self, input: &Type, ranked: bool) -> R<Vec<Type>> {
        let Type::Tuple(items) = self.resolve(input)? else {
            return Err(self.err("expected dense array operands"));
        };
        if !(if ranked { 3 } else { 2 }..=crate::core::applicatio::MAX_ALIGNED_WIDTH)
            .contains(&items.len())
        {
            return Err(self.err("invalid number of array operands"));
        }
        items
            .into_iter()
            .map(|item| {
                let resolved = self.resolve(&item)?;
                let element = resolved
                    .array_element()
                    .cloned()
                    .unwrap_or_else(|| self.cx.fresh());
                let cell = Type::dense_array(element.clone());
                self.unify(&item, &cell)?;
                Ok(if ranked { cell } else { element })
            })
            .collect()
    }

    pub(super) fn array_types(&mut self, op: &str, args: &[Type], want: Option<&Type>) -> R<Type> {
        use crate::core::applicatio::{CARTESIAN_MAP, RANK_MAP};
        match op {
            "form" => {
                self.unify(&args[0], &s(p(Prim::N)))?;
                return self.form_type(&args[1]);
            }
            RANK_MAP | CARTESIAN_MAP => {
                let ranked = op == RANK_MAP;
                if ranked {
                    self.unify(&args[0], &s(p(Prim::N)))?;
                }
                let callback_index = usize::from(ranked);
                let cells = self.dense_many_parameters(&args[callback_index + 1], ranked)?;
                let result = want
                    .and_then(Type::array_element)
                    .cloned()
                    .unwrap_or_else(|| self.cx.fresh());
                self.unify(
                    &args[callback_index],
                    &function(cells.into_iter(), result.clone()),
                )?;
                return Ok(Type::dense_array(result));
            }
            op if contraction_axes(op).is_some() => return self.contraction_type(op, args, want),
            _ => {}
        }
        let (inputs, output, order_key) = self.array_signature(op);
        for (got, expected) in args.iter().zip(&inputs) {
            self.unify(got, expected)?;
        }
        if let Some(key) = order_key {
            self.req(Class::Ord, &key)?;
        }
        if matches!(op, "arr.sum_axis" | crate::core::derivatio::SUM_AXES) {
            self.req(
                Class::Num,
                output.array_element().expect("array sum element"),
            )?;
        }
        Ok(output)
    }

    /// Split dense shape from element domains before applying ordinary scalar
    /// typing rules. Once chosen, this path cannot recursively lift elements.
    pub(super) fn array_elementwise(
        &mut self,
        op: &str,
        operands: &[Type],
        want: Option<&Type>,
    ) -> R<Option<Type>> {
        if !operands
            .iter()
            .any(|ty| matches!(ty, Type::Applied(..) | Type::Var(_)))
        {
            return Ok(None);
        }
        let args = operands
            .iter()
            .map(|ty| self.resolve(ty))
            .collect::<R<Vec<_>>>()?;
        if !args.iter().any(|ty| ty.array_element().is_some()) {
            return Ok(None);
        }
        if args.iter().any(|ty| matches!(ty, Type::Seq(_))) {
            return Err(self.err(format!("{op} cannot mix a dense array and a sequence")));
        }
        let elems = args
            .iter()
            .map(|ty| ty.array_element().unwrap_or(ty).clone())
            .collect::<Vec<_>>();
        if elems
            .iter()
            .any(|ty| matches!(ty, Type::Seq(_)) || ty.array_element().is_some())
        {
            return Err(self.err(format!(
                "{op} does not lift recursively into array elements"
            )));
        }
        let expected = want.map(|ty| self.resolve(ty)).transpose()?;
        let expected = expected.as_ref().and_then(Type::array_element);
        if op == "+" && (elems.contains(&p(Prim::S)) || expected == Some(&p(Prim::S))) {
            return Err(self.err("string + takes two scalar strings, not dense arrays"));
        }
        Ok(Some(Type::dense_array(
            self.builtin_types(op, &elems, expected)?,
        )))
    }

    fn form_type(&self, items: &Type) -> R<Type> {
        let ty = self.resolve(items)?;
        match ty {
            Type::Seq(elem) => Ok(Type::dense_array(*elem)),
            t if t.array_element().is_some() => Ok(t),
            Type::Var(_) => Err(self.err("form needs an annotated sequence or dense array input")),
            t => Err(self.err(format!("form expects a sequence or dense array, found {t}"))),
        }
    }

    fn contraction_type(&mut self, op: &str, args: &[Type], want: Option<&Type>) -> R<Type> {
        let a = self.cx.fresh();
        let b = self.cx.fresh();
        let axes = contraction_axes(op).expect("contraction has a checked signature");
        let axis_type = s(p(Prim::N));
        for axis in &args[..axes] {
            self.unify(axis, &axis_type)?;
        }
        self.unify(&args[axes], &Type::dense_array(a.clone()))?;
        self.unify(&args[axes + 1], &Type::dense_array(b.clone()))?;
        let desired = want.map(|t| self.resolve(t)).transpose()?;
        let want = if op != "arr.dot" {
            desired.as_ref().and_then(Type::array_element)
        } else {
            desired.as_ref()
        };
        let out = self.numeric_binary("*", &a, &b, want)?;
        // Contraction requires one numerical domain, not nested array or sequence elements.
        self.req(Class::Num, &out)?;
        Ok(if op != "arr.dot" {
            Type::dense_array(out)
        } else {
            out
        })
    }
}

// Number of natural-axis sequence operands preceding the two numeric
// arrays. Keeping those operands separate prevents treating axis shapes as
// numeric lifting inputs, including when a callable reference is checked.
fn contraction_axes(op: &str) -> Option<usize> {
    match op {
        "arr.dot" | "arr.mul" => Some(0),
        "arr.conv" => Some(1),
        "arr.contract" => Some(2),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::R;
    use crate::infer::{infer, InferResult};

    fn check(source: &str) -> R<InferResult> {
        let program = crate::parser::parse_historical(source).unwrap();
        let names = crate::resolve::resolve(&program).unwrap();
        infer(&program, &names)
    }

    #[test]
    fn signatures_guide_shapes_and_polymorphic_callbacks() {
        check(
            r#"
            << "arr";
            id(x) := x;
            x:array[z] := arr.reshape [2] [1 2];
            y:array[z] := arr.map &id x;
            z0:array[s] := arr.map (\k -> (.label k)) (arr.reshape [1] [.{ label := "a"; }]);
            dims:[n] := arr.shape y;
            at:?z := arr.at [1] x;
            scalar:array[z] := arr.reshape [] [1];
            empty:array[s] := arr.reshape [0] [];
            first:array[z] := arr.map &id scalar;
        "#,
        )
        .unwrap();
    }

    #[test]
    fn grade_needs_ordering_and_arrays_are_not_sequences() {
        let grade = check(r#"<< "arr"; bad := arr.grade (\x -> (\y -> x)) [1];"#).unwrap_err();
        assert!(grade.message.contains("ord"), "{grade}");
        let bad = check(r#"<< "arr"; bad := arr.ravel [1];"#).unwrap_err();
        assert!(bad.message.contains("array"), "{bad}");
    }

    #[test]
    fn builtin_references_preserve_linked_element_types() {
        check(
            r#"
            << "arr";
            reshape := &arr.reshape;
            x:array[n] := @@ reshape ([2], [2n 3n]);
            y:array[s] := @@ reshape ([1], ["a"]);
            grade := &arr.grade;
            order:[n] := @@ grade ((\x -> x), ["b" "a"]);
        "#,
        )
        .unwrap();
    }
    #[test]
    fn dense_array_calculus_keeps_shape_separate_from_element_domains() {
        check(
            r#"
            << "arr";
            add(a:q,b:q):q := + a b;
            rat(x:d):q := :q x;
            row:array[d] := form [2] [1.20d 2.35d];
            other:array[n] := form [2] [2n 3n];
            exact:array[d] := + row other;
            lifted:array[r] := ^/ exact;
            from_scalar:array[z] := ^ 2z other;
            from_arrays:array[d] := ^ exact other;
            converted:array[q] := :q row;
            compared:array[b] := >= converted 0q;
            whole:b := == exact converted;
            negated:array[b] := ~ compared;
            n0:n := # row;
            dims:[n] := dim row;
            copy:array[d] := form [1 2] row;
            cell:?d := .: [1 2] copy;
            values:[d] := ,. copy;
            tr:array[d] := |: copy;
            mapped:array[q] := @: &rat copy;
            red:array[?q] := @/ &add mapped;
            total:array[q] := +/ mapped;
            folded:array[q] := /: &add 0 mapped;
            scanned:array[q] := arr.scana 1 &add 0 mapped;
            dot:d := arr.dot row other;
            product:array[q] := arr.mul mapped (form [2 1] [2q 3q]);
            diag:array[q] := arr.diag product;
            reshape := &arr.reshape;
            strings:array[s] := @@ reshape ([1], ["x"]);
            ref_form:[n]->array[d]->array[d] := &form;
            same:array[d] := @@ ref_form ([2],copy);
            compare:array[d]->d->array[b] := &>;
            mask:array[b] := @@ compare (same,1.20d);
        "#,
        )
        .unwrap();
    }

    #[test]
    fn tensor_ops_share_direct_and_first_class_signatures() {
        check(
            r#"
            << "arr"; << "arr" : other;
            left:array[n] := form [1] [1n];
            right:array[d] := form [1] [2.50d];
            callback(a:array[n], b:array[d]):s := "cell";
            rank := &other.rank2;
            first:array[s] := arr.rank2 [0 0] &callback left right;
            second:array[s] := @@ rank ([0 0], &callback, left, right);
            nested:array[array[n]] := other.rank 0 &. left;
            stacked:array[n] := @@ &arr.stack ([], nested);
            contracts:array[d] := arr.contract [1] [1] left right;
            convolution:array[d] := @@ &arr.conv ([1], left, right);
            reduce:array[?n] := arr.reds [1] &+ left;
            fold:array[z] := @@ &arr.folds ([1], &+, 3z, (form [1] [3z]));
            gather:?array[n] := arr.gather 1 [1 1] left;
            scatter:?array[n] := @@ &arr.scatter (1, [1], left, left);
            window:array[n] := arr.window [1] [1] left;
            "#,
        )
        .unwrap();
    }

    #[test]
    fn tensor_signatures_reject_unlinked_callbacks_elements_and_domains() {
        let cases = [
            "bad := arr.rank2 [0 0] (\\x -> 1z) (form [1] [2z]) (form [1] [1z]);",
            "bad := arr.stack [1] (form [1] [2z]);",
            "bad := arr.reds [1] (\\x -> (\\y -> 1r)) (form [1] [1z]);",
            "bad := arr.folds [1] (\\x -> (\\y -> 1r)) 1z (form [1] [2z]);",
            "bad := arr.gather 1 [1z] (form [1] [2z]);",
            "bad := arr.scatter 1 [1] (form [1] [2z]) (form [1] [1n]);",
            "bad := arr.contract [1] [1] (form [1] [2d]) (form [1] [2r]);",
            "bad := arr.conv [1] (form [1] [[2d]]) (form [1] [3d]);",
        ];
        for source in cases {
            let program = format!(r#"<<"arr"; {source}"#);
            assert!(check(&program).is_err(), "{program}");
        }
    }

    #[test]
    fn dense_array_type_errors_are_not_runtime_shape_choices() {
        for (source, diagnostic) in [
            ("a := form [1] [1q]; bad := + a [2q];", "cannot mix"),
            (
                "a := form [1] [1q]; bad := + a 2r;",
                "does not implicitly mix",
            ),
            ("bad := &form;", "needs an annotated"),
            ("bad := .: 1n (form [1] [1q]);", "cannot unify"),
            (
                "bad := + (form [1] [[1q]]) 2q;",
                "does not lift recursively",
            ),
            (
                r#"bad := == (form [1] [(\x -> x)]) (form [1] [(\x -> x)]);"#,
                "does not satisfy eq",
            ),
            (
                "key(x:~a):~a | hash ~a := x; bad := key (form [1] [1q]);",
                "does not satisfy hash",
            ),
        ] {
            let error = check(source).unwrap_err();
            assert!(error.message.contains(diagnostic), "{source}: {error}");
        }
    }
}
