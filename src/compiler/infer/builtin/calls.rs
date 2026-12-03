//! Builtin call and reference inference, including contextual operand ordering.
use super::super::{a, b, f, function, numeric::num, o, p, result, s, Engine, Env, Operation, R};
use crate::parser::Expr;
use crate::types::{Class, Prim, Row, Type};

fn unavailable_builtin(spec: &crate::builtins::Builtin) -> String {
    let message = format!("{} is recognized but not implemented", spec.canonical);
    match spec.statistica_successor() {
        Some(successor) => format!("{message}; import `stat` and use `{successor}`"),
        None => message,
    }
}

fn fallible_builtin(spec: &crate::builtins::Builtin) -> bool {
    spec.math_signature()
        .is_some_and(|sig| sig.output.fallible())
        || spec.algebra_signature().is_some_and(|sig| sig.fallible())
        || matches!(
            spec.canonical,
            "io.print"
                | "io.read"
                | "io.write"
                | "io.exists"
                | "csv.read"
                | "csv.write"
                | "csv.decode"
                | "csv.encode"
                | "arrow.fold"
                | "arrow.fold_until"
                | "arrow.read"
                | "arrow.write"
                | "parquet.read"
                | "parquet.write"
                | "math.div"
                | "io.readln"
                | "fs.ls"
                | "fs.mkdir"
                | "sys.env"
                | "clock.now"
                | "clock.monotonic"
                | "rx.find"
                | "dt.days"
                | "dt.date"
                | "json.encode"
                | "json.decode"
                | "opt.result"
                | "^0"
                | "^1"
                | "res.map"
                | "res.bind"
                | "res.maperr"
                | "res.collect"
                | "res.partition"
                | "res.ok"
                | "res.optional"
        )
}

/// These binary references admit one level of sequence or dense lifting.
/// A concrete nonnumeric element can't become valid by learning its peer.
fn possible_numeric_operand(ty: &Type) -> bool {
    let element = match ty {
        Type::Seq(element) => element.as_ref(),
        ty => ty.array_element().unwrap_or(ty),
    };
    matches!(element, Type::Var(_))
        || matches!(element, Type::Prim(domain) if num(*domain) || *domain == Prim::Cx)
}

impl Engine<'_> {
    fn composed_payload(ty: &Type) -> Option<Type> {
        if let Some((error, payload)) = ty.actres_parts() {
            Some(result(payload.clone(), error.clone()))
        } else {
            ty.actopt_item().cloned().map(o)
        }
    }

    fn wrap_action_payload(ty: &Type) -> Option<Type> {
        match ty {
            Type::Optional(item) => Some(Type::actopt(item.as_ref().clone())),
            Type::Result(item, error) => {
                Some(Type::actres(error.as_ref().clone(), item.as_ref().clone()))
            }
            _ => None,
        }
    }

    pub(in super::super) fn builtin_ref(&mut self, n: &str, want: Option<&Type>) -> R<Type> {
        if n.starts_with('.') && n != ".:" && n != ".." {
            let src = self.cx.fresh();
            let out = self.cx.fresh();
            let t = f(src.clone(), out.clone());
            if let Some(w) = want {
                self.unify(&t, w)?;
            }
            let actual = self.select(&n[1..], &src)?;
            self.unify(&out, &actual)?;
            return Ok(t);
        }
        let Some(spec) = crate::builtins::lookup(n) else {
            return Err(self.unsupported(format!("unknown builtin reference &{n}")));
        };
        if fallible_builtin(spec) {
            self.saw_result = true;
        }
        if spec.op.is_none() || spec.availability != crate::builtins::Availability::Runtime {
            return Err(self.unsupported(unavailable_builtin(spec)));
        }
        if spec.op == Some(crate::hir::CoreOp::ArrayGet) {
            return Err(self.err(
                "arr.get requires a direct call; use a shaped wrapper for first-class access",
            ));
        }
        if spec.effect == crate::builtins::Effect::ExecuteAction
            || matches!(
                spec.canonical,
                "??" | "@" | "@@" | "rec.path" | "rec.drop" | "!<" | "!>"
            )
        {
            return Err(self.err(format!(
                "{} is a special form, not a function reference",
                spec.canonical
            )));
        }
        let args = (0..spec.arity).map(|_| self.cx.fresh()).collect::<Vec<_>>();
        let out = self.cx.fresh();
        let fun = function(args.iter().cloned(), out.clone());
        if let Some(w) = want {
            self.unify(&fun, w)?;
        }
        let mut typed_args = args
            .iter()
            .map(|t| self.resolve(t))
            .collect::<R<Vec<_>>>()?;
        let op = spec.canonical;
        let pending = match op {
            "@:" if matches!(typed_args[1], Type::Var(_)) => {
                if let Some(hint) = self.map_container_hint(Some(&out)) {
                    self.unify(&typed_args[1], &hint)?;
                    typed_args[1] = hint;
                    false
                } else {
                    true
                }
            }
            "-:" if matches!(typed_args[0], Type::Var(_)) => {
                if let Some(hint) = self.unary_numeric_hint(op, Some(&out)) {
                    self.unify(&typed_args[0], &hint)?;
                    typed_args[0] = hint;
                    false
                } else {
                    true
                }
            }
            "+" | "-" | "*" | "/" => {
                typed_args.iter().any(|ty| matches!(ty, Type::Var(_)))
                    && typed_args.iter().all(possible_numeric_operand)
            }
            _ => false,
        };
        if pending {
            self.defer_builtin(op, typed_args, out)?;
        } else {
            let ret = self.builtin_types(op, &typed_args, Some(&out))?;
            self.unify(&ret, &out)?;
        }
        Ok(fun)
    }

    pub(super) fn known_callee(&self, env: &Env, e: &Expr) -> bool {
        match e {
            Expr::Name(_) | Expr::Ref(_) => self.resolver.reference(e).is_some_and(|id| {
                env.contains_key(&id) || self.result.constructors.contains_key(&id)
            }),
            _ => false,
        }
    }

    /// Known functions supply argument context, whereas overloaded references
    /// need operand information first. This order affects inference only.
    fn check_application_pair(
        &mut self,
        env: &Env,
        args: &[Expr],
        function: &Type,
        operand: &Type,
        effect: bool,
    ) -> R<bool> {
        let operands = [(&args[0], function), (&args[1], operand)];
        let order = if self.known_callee(env, &args[0]) {
            [0, 1]
        } else {
            [1, 0]
        };
        let mut diverges = false;
        for i in order {
            let (expr, expected) = operands[i];
            diverges |= self.expr(env, expr, Some(expected), effect)? == Type::Never;
        }
        Ok(diverges)
    }

    fn bundle_arguments(
        &mut self,
        env: &Env,
        callee: &Expr,
        bundle: &Expr,
        out: Type,
        effect: bool,
    ) -> R<Type> {
        let hint = match bundle {
            Expr::Tuple(args) if crate::parser::is_applicative_lift_bundle(callee) => {
                // The expected output pins the outer applicative constructor,
                // but not the independently checked argument payloads.
                let resolved_out = self.resolve_hint(&out);
                let mut types = vec![self.cx.fresh()];
                for _ in 1..args.len() {
                    types.push(if matches!(resolved_out, Some(Type::Seq(_))) {
                        s(self.cx.fresh())
                    } else {
                        self.map_container_hint(resolved_out.as_ref())
                            .unwrap_or_else(|| self.cx.fresh())
                    });
                }
                Some(Type::Tuple(types))
            }
            _ => None,
        };
        let tuple = self.expr(env, bundle, hint.as_ref(), effect)?;
        if tuple == Type::Never {
            self.expr(env, callee, None, effect)?;
            return Ok(Type::Never);
        }
        let Type::Tuple(xs) = self.resolve(&tuple)? else {
            return Err(self.err("@@ requires a tuple bundle"));
        };
        self.cx
            .admit_function(&xs, &out)
            .map_err(|error| self.err(error))?;
        let expected = function(xs.into_iter(), out.clone());
        let callee = self.expr(env, callee, Some(&expected), effect)?;
        Ok(if callee == Type::Never {
            Type::Never
        } else {
            out
        })
    }

    /// The parser's Kleisli constructor needs checked callback
    /// types before its generated bind can select an outer context. Preserve
    /// expected argument/result types without changing runtime evaluation.
    fn context_composition_bundle(
        &mut self,
        env: &Env,
        callee: &Expr,
        bundle: &Expr,
        out: Type,
        effect: bool,
    ) -> R<Type> {
        let (input, output) = match self.resolve(&out)? {
            Type::Fun(input, output) => (*input, *output),
            _ => (self.cx.fresh(), self.cx.fresh()),
        };
        let Expr::Tuple(items) = bundle else {
            unreachable!("generated Kleisli operands form a tuple");
        };
        let width = items.len();
        let callbacks = (0..width)
            .map(|i| {
                let arg = if i + 1 == width {
                    input.clone()
                } else {
                    self.cx.fresh()
                };
                let result = if i == 0 {
                    output.clone()
                } else {
                    self.cx.fresh()
                };
                f(arg, result)
            })
            .collect::<Vec<_>>();
        let bundle_type = Type::Tuple(callbacks.clone());
        let operands = self.expr(env, bundle, Some(&bundle_type), effect)?;
        let expected = function(callbacks.into_iter(), out.clone());
        let constructor = self.expr(env, callee, Some(&expected), effect)?;
        Ok(if operands == Type::Never || constructor == Type::Never {
            Type::Never
        } else {
            out
        })
    }

    fn unary_fn(
        &mut self,
        env: &Env,
        ex: &Expr,
        arg: &Type,
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        let out = want.cloned().unwrap_or_else(|| self.cx.fresh());
        self.expr(env, ex, Some(&f(arg.clone(), out.clone())), effect)?;
        Ok(out)
    }

    pub(super) fn collection_output_hint(
        &mut self,
        op: crate::hir::CoreOp,
        want: Option<&Type>,
    ) -> Option<Type> {
        use crate::hir::CoreOp::*;
        let ty = self.resolve_hint(want?)?;
        if ty.stream_element().is_some() && matches!(op, Filter | Take | Drop | Concat)
            || ty.query_row().is_some() && matches!(op, Filter | SortAsc | SortDesc)
        {
            Some(ty)
        } else if ty.stream_element().is_some()
            && matches!(op, SequenceWindowMap | SequenceBlockMap | Scan)
        {
            Some(Type::stream(self.cx.fresh()))
        } else {
            None
        }
    }

    pub(in super::super) fn builtin_call(
        &mut self,
        env: &Env,
        call: &Expr,
        n: &str,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        use Prim::*;
        let spec = crate::builtins::lookup(n);
        if let Some(spec) = spec {
            if spec.arity != args.len() {
                return Err(self.err(format!(
                    "{} expects {} operands",
                    spec.canonical, spec.arity
                )));
            }
            if spec.availability == crate::builtins::Availability::Recognized || spec.op.is_none() {
                return Err(self.unsupported(unavailable_builtin(spec)));
            }
        }
        let n = spec.map_or(n, |s| s.canonical);
        if spec.is_some_and(fallible_builtin) {
            self.saw_result = true;
        }
        let result = match n {
            crate::core::shape::BIND_VECTOR => {
                let Expr::Num(width) = &args[0] else {
                    return Err(self.err("dense binding requires a declared width"));
                };
                let width: usize = width
                    .strip_suffix('n')
                    .and_then(|n| n.parse().ok())
                    .filter(|n| crate::core::shape::VECTOR_BIND_WIDTH.contains(n))
                    .ok_or_else(|| self.err("invalid dense binding width"))?;
                self.expr(env, &args[0], Some(&p(N)), effect)?;
                let item = self.cx.fresh();
                let input = self.expr(
                    env,
                    &args[1],
                    Some(&Type::dense_array(item.clone())),
                    effect,
                )?;
                if input == Type::Never {
                    Type::Never
                } else {
                    Type::Tuple(vec![item; width])
                }
            }
            crate::core::applicatio::ALIGNED_MAP => {
                let sources = self.expr(env, &args[1], None, effect)?;
                if sources == Type::Never {
                    self.expr(env, &args[0], None, effect)?;
                    Type::Never
                } else {
                    let (callback, result) = self.aligned_signature(&sources, want)?;
                    let callback = self.expr(env, &args[0], Some(&callback), effect)?;
                    if callback == Type::Never {
                        Type::Never
                    } else {
                        result
                    }
                }
            }
            crate::core::comprehensio::ZIP_PRODUCT
            | crate::core::comprehensio::CARTESIAN_PRODUCT => {
                let hint = want.map(|ty| self.cx.resolve(ty)).and_then(|ty| match ty {
                    Type::Seq(item) => match *item {
                        Type::Tuple(cells) => Some(Type::Tuple(cells.into_iter().map(s).collect())),
                        _ => None,
                    },
                    _ => None,
                });
                let source = self.expr(env, &args[0], hint.as_ref(), effect)?;
                match self.cx.resolve(&source) {
                    Type::Never => Type::Never,
                    Type::Tuple(inputs)
                        if crate::core::comprehensio::PRODUCT_WIDTH.contains(&inputs.len()) =>
                    {
                        let mut fields = Vec::with_capacity(inputs.len());
                        for input in inputs {
                            let item = self.cx.fresh();
                            self.unify(&input, &s(item.clone()))?;
                            fields.push(item);
                        }
                        s(Type::Tuple(fields))
                    }
                    _ => {
                        return Err(self.err("counted sequence product expects two to 64 sequences"))
                    }
                }
            }
            crate::core::comprehensio::ENTRIES => {
                let input = self.expr(env, &args[0], None, effect)?;
                match self.cx.resolve(&input) {
                    Type::Dict(key, value) => s(Type::Tuple(vec![*key, *value])),
                    Type::Seq(_) | Type::Table(_) | Type::Never => input,
                    Type::Var(_) => {
                        let sequence = s(self.cx.fresh());
                        self.unify(&input, &sequence)?;
                        sequence
                    }
                    _ => {
                        return Err(self.err(
                            "entry generator source must be a sequence, table, or dictionary",
                        ))
                    }
                }
            }
            crate::core::comprehensio::ROWS => {
                let input = self.expr(env, &args[0], None, effect)?;
                match self.cx.resolve(&input) {
                    Type::Seq(_) | Type::Never => input,
                    Type::Table(row) => s(*row),
                    Type::Var(_) => {
                        let row = self.cx.fresh();
                        let sequence = s(row);
                        self.unify(&input, &sequence)?;
                        sequence
                    }
                    _ => {
                        return Err(
                            self.err("table comprehension source must be a sequence or table")
                        )
                    }
                }
            }
            crate::core::comprehensio::DICTIONARY => {
                let (key, value) = match want.map(|ty| self.cx.resolve(ty)) {
                    Some(Type::Dict(key, value)) => (*key, *value),
                    _ => (self.cx.fresh(), self.cx.fresh()),
                };
                let item = self.cx.fresh();
                let source = self.expr(env, &args[2], Some(&s(item.clone())), effect)?;
                let k = self.expr(env, &args[0], Some(&f(item.clone(), key.clone())), effect)?;
                let v = self.expr(env, &args[1], Some(&f(item, value.clone())), effect)?;
                if [source, k, v].contains(&Type::Never) {
                    Type::Never
                } else {
                    self.req(Class::Hash, &key)?;
                    Type::Dict(b(key), b(value))
                }
            }
            crate::core::textus::RENDER_SCALAR => self.text_render_call(env, &args[0], None)?,
            crate::core::textus::RENDER_FORMAT => {
                self.text_render_call(env, &args[0], Some(&args[1]))?
            }
            _ if spec
                .and_then(|s| s.op)
                .is_some_and(|op| op.record_operation()) =>
            {
                self.record_call(env, n, args, want, effect)?
            }
            "df.schema" | "df.describe" => {
                let table = self.expr(env, &args[0], None, effect)?;
                if table == Type::Never {
                    Type::Never
                } else {
                    self.tabular_inspection(n, &table)?
                }
            }
            _ if spec
                .and_then(|entry| entry.op)
                .is_some_and(|op| op.grouped_summary() || op.tabular_window()) =>
            {
                self.tabular_call(
                    env,
                    spec.and_then(|entry| entry.op).expect("checked operation"),
                    args,
                    effect,
                )?
            }
            _ if spec
                .and_then(|entry| entry.op)
                .is_some_and(|op| op.lazy_stream()) =>
            {
                self.stream_call(
                    env,
                    spec.and_then(|entry| entry.op).expect("checked operation"),
                    args,
                    want,
                    effect,
                )?
            }
            op if op.starts_with("query.") && spec.is_some() => {
                self.query_call(env, op, args, want, effect)?
            }
            _ if spec
                .and_then(|b| b.algebra_signature())
                .is_some_and(|sig| sig.complex())
                && self.lifting_result_possible(want)? =>
            {
                let sig = spec.unwrap().algebra_signature().unwrap();
                let unit = p(Unit);
                let formals: Vec<_> = sig
                    .inputs
                    .iter()
                    .map(|param| param.instantiate(&unit))
                    .collect();
                self.scalar_application(
                    env,
                    call,
                    args,
                    (&formals, sig.output(&unit).expect("complex scalar result")),
                    effect,
                )?
            }
            _ if spec.is_some_and(|b| b.algebra_signature().is_some()) => {
                self.algebra_call(env, spec.unwrap(), args, want, effect)?
            }
            _ if spec.is_some_and(|b| b.math_signature().is_some()) => {
                self.mathesis_call(env, spec.unwrap(), args, want, effect)?
            }
            op if op == "form"
                || matches!(
                    op,
                    crate::core::derivatio::SCAN
                        | crate::core::derivatio::SCAN_AXIS
                        | crate::core::derivatio::SUM_AXES
                )
                || matches!(
                    op,
                    "\0contractio.contract"
                        | crate::core::derivatio::PAIR_MAP
                        | crate::core::applicatio::RANK_MAP
                        | crate::core::applicatio::CARTESIAN_MAP
                )
                || (op.starts_with("arr.") && spec.is_some())
                || spec
                    .and_then(|entry| entry.op)
                    .is_some_and(|op| op.sequence_window_map()) =>
            {
                self.array_call(env, op, args, want, effect)?
            }
            "*=" | "*?" | "df.semi" | "df.anti" | "df.right" | "df.full" | "df.cross"
            | "df.asof" | "df.union" | "df.distinct" | "df.select" | "df.dropna" | "df.fill"
            | "df.present" => self.relational_call(env, n, args, want, effect)?,

            _ if spec
                .and_then(|entry| entry.op)
                .is_some_and(|op| op.context_alias()) =>
            {
                self.context_alias_call(
                    env,
                    spec.and_then(|entry| entry.op).unwrap(),
                    args,
                    want,
                    effect,
                )?
            }
            "iter.repeat" => {
                let item = want.cloned().unwrap_or_else(|| self.cx.fresh());
                let count = self.expr(env, &args[0], Some(&p(N)), effect)?;
                let seed = self.expr(env, &args[2], Some(&item), effect)?;
                let callback =
                    self.expr(env, &args[1], Some(&f(item.clone(), item.clone())), effect)?;
                if count == Type::Never || seed == Type::Never || callback == Type::Never {
                    Type::Never
                } else {
                    item
                }
            }

            _ if spec
                .and_then(|entry| entry.op)
                .is_some_and(|op| op.context_combinator()) =>
            {
                self.context_call(
                    env,
                    spec.and_then(|entry| entry.op).unwrap(),
                    args,
                    want,
                    effect,
                )?
            }

            "^0" | "opt.result" | "res.maperr" | "res.partition" | "res.ok" | "res.optional" => {
                self.native_combinator(env, n, args, want, effect)?
            }
            "@" => {
                let arg = self.cx.fresh();
                let out = want.cloned().unwrap_or_else(|| self.cx.fresh());
                let expected = f(arg.clone(), out.clone());
                let diverges = if crate::parser::combinator_operands(call).is_some() {
                    let left = self.expr(env, &args[0], Some(&expected), effect)?;
                    let right = self.expr(env, &args[1], Some(&arg), effect)?;
                    left == Type::Never || right == Type::Never
                } else {
                    self.check_application_pair(env, args, &expected, &arg, effect)?
                };
                if diverges {
                    Type::Never
                } else {
                    out
                }
            }
            "@@" => {
                let out = want.cloned().unwrap_or_else(|| self.cx.fresh());
                if let Expr::Tuple(xs) = &args[1] {
                    if crate::parser::is_context_composition(&args[0]) {
                        self.context_composition_bundle(env, &args[0], &args[1], out, effect)?
                    } else if self.known_callee(env, &args[0])
                        || crate::parser::combinator_operands(call).is_some()
                    {
                        let params = (0..xs.len()).map(|_| self.cx.fresh()).collect::<Vec<_>>();
                        self.cx
                            .admit_function(&params, &out)
                            .map_err(|error| self.err(error))?;
                        let expected = function(params.iter().cloned(), out.clone());
                        let callee = self.expr(env, &args[0], Some(&expected), effect)?;
                        let args = self.expr(env, &args[1], Some(&Type::Tuple(params)), effect)?;
                        if callee == Type::Never || args == Type::Never {
                            Type::Never
                        } else {
                            out
                        }
                    } else {
                        self.bundle_arguments(env, &args[0], &args[1], out, effect)?
                    }
                } else {
                    self.bundle_arguments(env, &args[0], &args[1], out, effect)?
                }
            }
            "@:" => {
                let hint = self.map_container_hint(want);
                let src = self.expr(env, &args[1], hint.as_ref(), effect)?;
                let mut source = self.resolve(&src)?;
                if src == Type::Never {
                    let signature = match &hint {
                        Some(hint) => self.map_signature(hint, want)?,
                        None => None,
                    };
                    if let Some((callback, _)) = signature {
                        self.expr(env, &args[0], Some(&callback), effect)?;
                    } else {
                        self.expr(env, &args[0], None, effect)?;
                    }
                    Type::Never
                } else {
                    if matches!(source, Type::Var(_)) {
                        // A direct map with no container evidence defaults to a sequence.
                        // Explicit evidence still selects generic mapping.
                        source = s(self.collection(&src)?);
                    }
                    let (callback, output) =
                        self.map_signature(&source, want)?.ok_or_else(|| {
                            self.err(format!("expected a sequence or table, found {source}"))
                        })?;
                    if self.expr(env, &args[0], Some(&callback), effect)? == Type::Never {
                        Type::Never
                    } else {
                        output
                    }
                }
            }
            "?:" | "=:" | "df.distinctby" | ">:" | "<:" => {
                let op = spec
                    .and_then(|entry| entry.op)
                    .expect("collection operation");
                let hint = self.collection_output_hint(op, want);
                let src = self.expr(env, &args[1], hint.as_ref(), effect)?;
                if let Some(kernel) = op.collection_kernel(&self.resolve(&src)?) {
                    let id = self.syntax_id(call);
                    self.result
                        .operations
                        .insert(id, Operation::Builtin(n.to_owned()));
                    return if kernel.lazy_stream() {
                        self.stream_call_with_source(
                            env,
                            kernel,
                            args,
                            Some((1, &src)),
                            want,
                            effect,
                        )
                    } else {
                        self.query_collection_call(env, kernel, &args[0], src, effect)
                    };
                }
                let elt = self.collection(&src)?;
                match n {
                    "?:" => {
                        let predicate = &args[0];
                        if matches!(
                            predicate,
                            Expr::Lambda(..) | Expr::TypedLambda(..) | Expr::Ref(_)
                        ) {
                            self.unary_fn(env, predicate, &elt, Some(&p(B)), effect)?;
                        } else {
                            let pred = self.expr(env, predicate, None, effect)?;
                            match self.resolve(&pred)? {
                                Type::Never => return Ok(Type::Never),
                                Type::Seq(_) => self.unify(&pred, &s(p(B)))?,
                                _ => self.unify(&pred, &f(elt, p(B)))?,
                            }
                        }
                        src
                    }
                    "df.distinctby" => {
                        let k = self.unary_fn(env, &args[0], &elt, None, effect)?;
                        self.req(Class::Hash, &k)?;
                        src
                    }
                    "=:" => {
                        let k = self.unary_fn(env, &args[0], &elt, None, effect)?;
                        self.req(Class::Hash, &k)?;
                        Type::Dict(b(k), b(src))
                    }
                    _ => {
                        let k = self.unary_fn(env, &args[0], &elt, None, effect)?;
                        self.req(Class::Ord, &k)?;
                        src
                    }
                }
            }
            "=:/" => {
                let src = self.expr(env, &args[2], None, effect)?;
                let row = if src == Type::Never {
                    self.cx.fresh()
                } else {
                    self.table_row(&src, n)?
                };
                let key = self.cx.fresh();
                let summary = self.cx.fresh();
                if let Some(want) = want {
                    self.unify(want, &Self::grouped_output(key.clone(), summary.clone()))?;
                }
                let key_fn =
                    self.expr(env, &args[0], Some(&f(row.clone(), key.clone())), effect)?;
                let summary_fn = self.expr(
                    env,
                    &args[1],
                    Some(&f(Type::Table(b(row)), summary.clone())),
                    effect,
                )?;
                if [src, key_fn, summary_fn].contains(&Type::Never) {
                    Type::Never
                } else {
                    self.req(Class::Hash, &key)?;
                    Self::grouped_output(key, summary)
                }
            }
            "df.agg" => {
                let src = self.expr(env, &args[2], None, effect)?;
                let row = self.table_row(&src, n)?;
                let key = self.unary_fn(env, &args[0], &row, None, effect)?;
                self.req(Class::Hash, &key)?;
                let summary = match want.map(|x| self.resolve(x)).transpose()? {
                    Some(Type::Table(row)) => *row,
                    _ => self.cx.fresh(),
                };
                self.expr(
                    env,
                    &args[1],
                    Some(&f(key, f(src, summary.clone()))),
                    effect,
                )?;
                self.row(&summary)?;
                Type::Table(b(summary))
            }
            "df.extend" => {
                let src = self.expr(env, &args[1], None, effect)?;
                let Type::Table(row) = self.resolve(&src)? else {
                    return Err(self.err("df.extend expects a table"));
                };
                let out = self.row(&row)?;
                let columns = self.expr(env, &args[0], None, effect)?;
                self.extend_columns(out, &columns)?
            }
            "#[" => {
                let row = match want.map(|x| self.resolve(x)).transpose()? {
                    Some(Type::Table(row)) => *row,
                    _ => self.cx.fresh(),
                };
                if let Expr::Array(rows) = &args[0] {
                    for ex in rows {
                        self.expr(env, ex, Some(&row), effect)?;
                    }
                    self.result
                        .expressions
                        .insert(self.syntax_id(&args[0]), s(row.clone()));
                } else if self.expr(env, &args[0], Some(&s(row.clone())), effect)? == Type::Never {
                    return Ok(Type::Never);
                }
                match self.resolve(&row)? {
                    Type::Record(_) | Type::Tuple(_) => {}
                    ref ty if self.is_record_schema(ty) => {}
                    _ => return Err(self.err("table rows need a tuple or record schema")),
                }
                Type::Table(b(row))
            }
            ":[]" => {
                let source = self.expr(env, &args[0], None, effect)?;
                if source == Type::Never {
                    Type::Never
                } else {
                    self.materialized_sequence(&source)?
                }
            }
            "#:" => {
                let target = match want.map(|x| self.resolve(x)).transpose()? {
                    Some(Type::Table(row)) => Some(*row),
                    _ => None,
                };
                let struct_want = match target.as_ref() {
                    Some(Type::Record(r)) if matches!(&args[0], Expr::Record(_)) => {
                        Some(Type::Record(Row {
                            fields: r
                                .fields
                                .iter()
                                .map(|(n, t)| (n.clone(), s(t.clone())))
                                .collect(),
                            tail: r.tail,
                        }))
                    }
                    _ => None,
                };
                let src = self.expr(env, &args[0], struct_want.as_ref(), effect)?;
                if src == Type::Never {
                    return Ok(Type::Never);
                }
                let checked = self.resolve(&src)?;
                let r = match checked {
                    ref ty if ty.query_row().is_some() => {
                        ty.query_row().expect("checked query").clone()
                    }
                    Type::Seq(t) => match self.resolve(&t)? {
                        Type::Record(_) | Type::Tuple(_) => *t,
                        ref ty if self.is_record_schema(ty) => *t,
                        _ => return Err(self.err("#: expects tuple or record rows")),
                    },
                    ref ty if matches!(ty, Type::Record(_)) || self.is_record_schema(ty) => {
                        self.column_record(&src)?
                    }
                    _ => {
                        return Err(self
                            .err("#: expects row sequence, record of columns, or deferred query"))
                    }
                };
                Type::Table(b(r))
            }
            "!" => {
                if !effect {
                    return Err(self.err("cannot execute an action in a pure context"));
                }
                let out = want.cloned().unwrap_or_else(|| self.cx.fresh());
                let hint = a(out.clone());
                let operand_hint = match &args[0] {
                    Expr::Action(..) => Some(hint.clone()),
                    Expr::Call(op, _) if op == "!<" => self
                        .resolve_hint(&out)
                        .as_ref()
                        .and_then(Self::wrap_action_payload),
                    Expr::Call(op, _)
                        if op == "@1"
                            || crate::builtins::lookup(op).is_some_and(|spec| {
                                spec.effect == crate::builtins::Effect::ConstructAction
                            }) =>
                    {
                        Some(hint.clone())
                    }
                    // Only a result or optional outcome can be produced by
                    // direct forcing of a composed action. Preserve the old
                    // expected Action type wherever the output rules it out.
                    _ if self.resolve_hint(&out).is_some_and(|ty| {
                        !matches!(
                            ty,
                            Type::Optional(_)
                                | Type::Result(..)
                                | Type::Var(_)
                                | Type::ApplyCtor(..)
                        )
                    }) =>
                    {
                        Some(hint.clone())
                    }
                    _ => None,
                };
                let source = self.expr(env, &args[0], operand_hint.as_ref(), effect)?;
                let source = self.resolve(&source)?;
                match source {
                    Type::Never => Type::Never,
                    ty if ty.actres_parts().is_some() || ty.actopt_item().is_some() => {
                        Self::composed_payload(&ty).expect("checked composed action")
                    }
                    ty => {
                        self.unify(&ty, &hint)?;
                        out
                    }
                }
            }
            "!<" | "!>" => {
                let wrapping = n == "!<";
                let hint = if wrapping {
                    want.and_then(|ty| self.resolve_hint(ty))
                        .as_ref()
                        .and_then(Self::composed_payload)
                        .map(a)
                } else {
                    match want.and_then(|ty| self.resolve_hint(ty)) {
                        Some(Type::Action(inner)) => Self::wrap_action_payload(&inner),
                        _ => None,
                    }
                };
                let source = self.expr(env, &args[0], hint.as_ref(), effect)?;
                match self.resolve(&source)? {
                    Type::Never => Type::Never,
                    Type::Action(inner) if wrapping => Self::wrap_action_payload(&inner)
                        .ok_or_else(|| {
                            self.err("!< expects an action returning an Optional or Result")
                        })?,
                    ty if !wrapping => a(Self::composed_payload(&ty).ok_or_else(|| {
                        self.err("!> expects a composed Optional or Result action")
                    })?),
                    _ => {
                        return Err(self.err("!< expects an action returning an Optional or Result"))
                    }
                }
            }
            "arrow.fold" | "arrow.fold_until" => {
                let until = n == "arrow.fold_until";
                let path = self.expr(env, &args[0], Some(&p(S)), effect)?;
                let wanted = self.binary_fold_seed(want);
                let seed = self.expr(env, &args[1], wanted.as_ref(), effect)?;
                let row = self.cx.fresh();
                let callback_type = Self::binary_fold_callback(&seed, row, until);
                let callback = self.expr(env, &args[2], Some(&callback_type), effect)?;
                if [path, seed.clone(), callback.clone()].contains(&Type::Never) {
                    Type::Never
                } else {
                    self.binary_fold_type(&seed, &callback, until)?
                }
            }
            "arrow.read" | "parquet.read" => {
                let path = self.expr(env, &args[0], Some(&p(S)), effect)?;
                if path == Type::Never {
                    Type::Never
                } else {
                    self.binary_read_type(want)?
                }
            }
            "arrow.write" | "parquet.write" => {
                let path = self.expr(env, &args[0], Some(&p(S)), effect)?;
                let table = self.expr(env, &args[1], None, effect)?;
                if path == Type::Never || table == Type::Never {
                    Type::Never
                } else {
                    self.binary_write_type(&table)?
                }
            }
            "csv.read" => {
                let path = self.expr(env, &args[0], Some(&p(S)), effect)?;
                if path == Type::Never {
                    Type::Never
                } else {
                    self.csv_read_type(want)?
                }
            }
            "csv.decode" => {
                let text = self.expr(env, &args[0], Some(&p(S)), effect)?;
                if text == Type::Never {
                    Type::Never
                } else {
                    self.csv_decode_type(want)?
                }
            }
            "csv.write" => {
                let path = self.expr(env, &args[0], Some(&p(S)), effect)?;
                let tt = self.expr(env, &args[1], None, effect)?;
                if path == Type::Never || tt == Type::Never {
                    Type::Never
                } else {
                    let Type::Table(row) = self.resolve(&tt)? else {
                        return Err(self.err("csv.write expects a named or structural table"));
                    };
                    self.csv_row(&row)?;
                    a(result(p(Unit), Self::standard_type("csverr")))
                }
            }
            "?0" => {
                let x = self.cx.fresh();
                o(x)
            }
            "??" => {
                let t = want.cloned().unwrap_or_else(|| self.cx.fresh());
                self.expr(env, &args[1], Some(&o(t.clone())), effect)?;
                self.expr(env, &args[0], Some(&t), effect)?;
                t
            }
            ".:" => {
                let t = self.expr(env, &args[1], None, effect)?;
                match self.resolve(&t)? {
                    Type::Dict(k, v) => {
                        self.expr(env, &args[0], Some(&k), effect)?;
                        o(*v)
                    }
                    Type::Seq(t) | Type::Table(t) => {
                        self.expr(env, &args[0], Some(&p(N)), effect)?;
                        o(*t)
                    }
                    t if t.array_element().is_some() => {
                        self.expr(env, &args[0], Some(&s(p(N))), effect)?;
                        o(t.array_element().unwrap().clone())
                    }
                    x => return Err(self.err(format!("cannot index {x}"))),
                }
            }
            "@/" => {
                let wanted = want.map(|w| self.resolve(w)).transpose()?;
                let optional = wanted.as_ref().and_then(|t| t.array_element().or(Some(t)));
                let item = match optional {
                    Some(Type::Optional(t)) => t.as_ref().clone(),
                    _ => self.cx.fresh(),
                };
                let expected = f(item.clone(), f(item.clone(), item.clone()));
                let source_want = if wanted.as_ref().and_then(Type::array_element).is_some() {
                    Some(Type::dense_array(item.clone()))
                } else if matches!(wanted, Some(Type::Optional(_)))
                    || matches!(&args[1], Expr::Array(_))
                {
                    Some(s(item.clone()))
                } else {
                    None
                };
                let known = self.known_callee(env, &args[0]);
                let mut bottom = false;
                if known {
                    bottom |= self.expr(env, &args[0], Some(&expected), effect)? == Type::Never;
                }
                let source = self.expr(env, &args[1], source_want.as_ref(), effect)?;
                let dense = self.resolve(&source)?.array_element().is_some();
                if source == Type::Never {
                    bottom = true;
                } else {
                    let shape = if dense {
                        Type::dense_array(item.clone())
                    } else {
                        s(item.clone())
                    };
                    self.unify(&source, &shape)?;
                }
                if !known {
                    bottom |= self.expr(env, &args[0], Some(&expected), effect)? == Type::Never;
                }
                if bottom {
                    Type::Never
                } else if dense {
                    Type::dense_array(o(item))
                } else {
                    o(item)
                }
            }
            "/:" | "\\:" => {
                let wanted = want.map(|w| self.resolve(w)).transpose()?;
                // A sequential fold can return an array-valued seed; only
                // the scan result uniquely determines its input shape.
                let source_hint = wanted
                    .as_ref()
                    .and_then(Type::array_element)
                    .filter(|_| n == "\\:")
                    .map(|_| Type::dense_array(self.cx.fresh()));
                let op = spec
                    .and_then(|entry| entry.op)
                    .expect("fold or scan operation");
                let source_hint = source_hint.or_else(|| self.collection_output_hint(op, want));
                let source = self.expr(env, &args[2], source_hint.as_ref(), effect)?;
                let resolved = self.resolve(&source)?;
                if let Some(kernel) = op.collection_kernel(&resolved) {
                    let id = self.syntax_id(call);
                    self.result
                        .operations
                        .insert(id, Operation::Builtin(n.to_owned()));
                    return self.stream_call_with_source(
                        env,
                        kernel,
                        args,
                        Some((2, &source)),
                        want,
                        effect,
                    );
                }
                let dense = resolved.array_element().is_some();
                let acc_expect = if dense {
                    wanted.as_ref().and_then(Type::array_element)
                } else {
                    match (n, wanted.as_ref()) {
                        ("/:", w) => w,
                        (_, Some(Type::Seq(t))) => Some(t.as_ref()),
                        _ => None,
                    }
                };
                let acc = self.expr(env, &args[1], acc_expect, effect)?;
                let (item, dense) = self.fold_or_scan_element(n, &source)?;
                self.expr(
                    env,
                    &args[0],
                    Some(&f(acc.clone(), f(item, acc.clone()))),
                    effect,
                )?;
                if dense {
                    Type::dense_array(acc)
                } else if n == "/:" {
                    acc
                } else {
                    s(acc)
                }
            }
            _ => {
                let xs = args
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        let context = match (n, i) {
                            ("**", 1) if matches!(x, Expr::Int(_) | Expr::Num(_)) => Some(p(N)),
                            ("+", _)
                                if want.is_some_and(|ty| self.resolve_hint(ty) == Some(p(S))) =>
                            {
                                Some(p(S))
                            }
                            ("-:" | "|", 0) => self.unary_numeric_hint(n, want),
                            ("+/" | "*/" | ">/" | "</" | "&&/" | "||/", 0) => {
                                self.reduction_source_hint(n, want)
                            }
                            ("[:" | ":]" | "math.quantize", 0) | ("sect", 0 | 1) => Some(p(N)),
                            ("[:" | ":]", 1) | ("sect", 2) | ("rev" | "=.", 0) | ("+:", 0 | 1) => {
                                want.map(|w| self.resolve(w)).transpose()?.filter(|t| {
                                    matches!(t, Type::Seq(_) | Type::Table(_) | Type::Prim(Prim::S))
                                        || (n != "sect"
                                            && n != "rev"
                                            && n != "=."
                                            && t.stream_element().is_some())
                                })
                            }
                            ("|:", 0) => want.map(|w| self.resolve(w)).transpose()?.filter(|t| {
                                t.array_element().is_some()
                                    || matches!(
                                        t,
                                        Type::Seq(_) | Type::Table(_) | Type::Prim(Prim::S)
                                    )
                            }),
                            (",.", 0) if matches!(x, Expr::Array(_)) => {
                                match want.map(|w| self.resolve(w)).transpose()? {
                                    Some(t @ Type::Seq(_)) => Some(s(t)),
                                    _ => None,
                                }
                            }
                            ("*." | "*:", i @ (0 | 1)) => {
                                match want.map(|w| self.resolve(w)).transpose()? {
                                    Some(Type::Seq(pair)) => match *pair {
                                        Type::Tuple(ts) if ts.len() == 2 => Some(s(ts[i].clone())),
                                        _ => None,
                                    },
                                    Some(Type::Table(pair)) if n == "*:" => match *pair {
                                        Type::Tuple(ts) if ts.len() == 2 => {
                                            Some(Type::Table(b(ts[i].clone())))
                                        }
                                        _ => None,
                                    },
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        self.expr(env, x, context.as_ref(), effect)
                    })
                    .collect::<crate::infer::R<Vec<_>>>()?;
                if xs.contains(&Type::Never) {
                    Type::Never
                } else {
                    self.builtin_types(n, &xs, want)?
                }
            }
        };
        self.result
            .operations
            .entry(self.syntax_id(call))
            .or_insert_with(|| {
                if matches!(n, "+" | "-" | "*" | "/" | "//" | "%" | "**" | "-:" | "|")
                    && !(n == "+" && result == p(S))
                {
                    Operation::Numeric {
                        operator: n.to_owned(),
                        result: result.clone(),
                    }
                } else {
                    Operation::Builtin(n.to_owned())
                }
            });
        Ok(result)
    }
}
