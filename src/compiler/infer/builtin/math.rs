//! Shared numeric and shape inference for Mathesis calls and references.
use super::super::{p, s, Engine, Env, R};
use crate::parser::Expr;
use crate::types::{Class, Prim, Type};

use crate::builtins::{Builtin, MathShape, MathType, Shape};

impl Engine<'_> {
    pub(super) fn mathesis_call(
        &mut self,
        env: &Env,
        spec: &Builtin,
        args: &[Expr],
        want: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        let signature = spec.math_signature().expect("registry Mathesis signature");
        let numeric = self.cx.fresh();
        let polynomial = spec.polynomial();
        let polynomial_eval = spec.op == Some(crate::hir::CoreOp::PolyEval);
        let mut types = Vec::with_capacity(args.len());
        let wanted = want.map(|ty| self.resolve(ty)).transpose()?;
        for (arg, &param) in args.iter().zip(signature.inputs) {
            let scalar = if param == MathType::QT {
                self.cx.fresh()
            } else {
                param
                    .instantiate(&numeric)
                    .expect("fixed mathematical input type")
            };
            if spec.distribution_grid() && param == MathType::R {
                types.push(self.distribution_observation(
                    env,
                    arg,
                    &scalar,
                    wanted.as_ref(),
                    effect,
                )?);
                continue;
            }
            if polynomial && matches!(param, MathType::SeqT | MathType::T) {
                let coefficient = param == MathType::SeqT;
                let legacy = if coefficient {
                    MathShape::Sequence
                } else {
                    MathShape::Scalar
                };
                let expected_shape = if polynomial_eval && coefficient {
                    None
                } else {
                    wanted.as_ref().and_then(|ty| match ty {
                        Type::Var(_) => None,
                        _ if coefficient && MathShape::of(ty) == MathShape::Scalar => None,
                        ty => Some(MathShape::of(ty)),
                    })
                };
                let actual = self.math_carrier_argument(
                    env,
                    arg,
                    (&numeric, legacy, expected_shape),
                    effect,
                )?;
                if coefficient {
                    // In particular, a named or dense coefficient vector
                    // supplies the numeric context of a later computed point.
                    let resolved = self.resolve(&actual)?;
                    let item = match &resolved {
                        Type::Seq(item) => Some(item.as_ref()),
                        other => other.array_element(),
                    };
                    if let Some(item) = item {
                        self.unify(item, &numeric)?;
                    }
                }
                types.push(actual);
                continue;
            }
            let expected = if spec.mathematical_series(param) && !matches!(arg, Expr::Array(_)) {
                None
            } else if spec.shape != Shape::Elementwise || matches!(arg, Expr::Int(_) | Expr::Num(_))
            {
                Some(scalar)
            } else if matches!(arg, Expr::Array(_)) {
                Some(s(scalar))
            } else if args.len() == 1 {
                wanted.as_ref().and_then(|out| match MathShape::of(out) {
                    MathShape::Scalar => None,
                    shape => Some(shape.wrap(scalar)),
                })
            } else {
                None
            };
            types.push(self.expr(env, arg, expected.as_ref(), effect)?);
        }
        if types.contains(&Type::Never) {
            return Ok(Type::Never);
        }
        self.mathesis_types(spec, &types, want)
    }

    /// Prefer the pre-lifting operand context. A different carrier is
    /// permitted only when independently inferred, and probing is bounded
    /// across the whole inference pass, including nested alternatives.
    fn math_carrier_argument(
        &mut self,
        env: &Env,
        arg: &Expr,
        (element, legacy, preferred): (&Type, MathShape, Option<MathShape>),
        effect: bool,
    ) -> R<Type> {
        let symbol = self.resolver.reference(arg);
        let named = if matches!(arg, Expr::Name(_)) {
            symbol
                .and_then(|id| env.get(&id))
                .map(|scheme| self.resolve(&scheme.ty))
                .transpose()?
                .filter(|ty| !matches!(ty, Type::Var(_)))
                .map(|ty| MathShape::of(&ty))
        } else {
            None
        };
        let dense_form = matches!(arg, Expr::Call(name, _)
            if symbol.is_some_and(|id| self.resolver.symbol(id).kind == crate::resolve::SymbolKind::External)
                && crate::builtins::lookup(name).and_then(|spec| spec.op)
                    == Some(crate::hir::CoreOp::ArrayForm));
        let literal = match arg {
            Expr::Array(_) => Some(MathShape::Sequence),
            _ if dense_form => Some(MathShape::Dense),
            _ => None,
        };
        if let Some(hint) = literal.or(named).or(preferred) {
            let hint = if hint == MathShape::Scalar {
                legacy
            } else {
                hint
            };
            return self.expr(env, arg, Some(&hint.wrap(element.clone())), effect);
        }
        let old = legacy.wrap(element.clone());
        if matches!(arg, Expr::Name(_)) || self.scalar_operand(env, arg) {
            return self.expr(env, arg, Some(&old), effect);
        }

        let cost = 64usize
            .saturating_add(self.result.expressions.len())
            .saturating_add(self.result.bindings.len())
            .saturating_add(self.result.operations.len());
        let Some(remaining) = self.observation_probes.get().checked_sub(cost) else {
            return self.expr(env, arg, Some(&old), effect);
        };
        self.observation_probes.set(remaining);
        let mut alternative = self.clone();
        let first = match self.expr(env, arg, Some(&old), effect) {
            Ok(ty) => return Ok(ty),
            Err(error) => error,
        };
        if self.cx.complexity_error().is_some() {
            return Err(first);
        }
        if let Ok(ty) = alternative.expr(env, arg, None, effect) {
            let actual = alternative.resolve(&ty)?;
            let shape = MathShape::of(&actual);
            if shape != legacy
                && shape != MathShape::Scalar
                && shape.inner(&actual).is_some_and(|item| {
                    MathShape::of(item) == MathShape::Scalar
                        && alternative.unify(item, element).is_ok()
                })
            {
                *self = alternative;
                return Ok(ty);
            }
        }
        Err(first)
    }

    fn distribution_observation(
        &mut self,
        env: &Env,
        point: &Expr,
        real: &Type,
        wanted: Option<&Type>,
        effect: bool,
    ) -> R<Type> {
        if matches!(point, Expr::Array(_)) {
            return self.expr(env, point, Some(&s(real.clone())), effect);
        }
        let expected_shape = match wanted {
            Some(Type::Result(value, _)) => MathShape::of(value),
            _ => MathShape::Scalar,
        };
        let symbol = self.resolver.reference(point);
        let declared = symbol.and_then(|id| env.get(&id));
        let named_collection = matches!(point, Expr::Name(_))
            && declared
                .map(|scheme| self.resolve(&scheme.ty))
                .transpose()?
                .is_some_and(|ty| MathShape::of(&ty) != MathShape::Scalar);
        let dense_form = matches!(point, Expr::Call(name, _)
            if symbol.is_some_and(|id| self.resolver.symbol(id).kind == crate::resolve::SymbolKind::External)
                && crate::builtins::lookup(name).and_then(|spec| spec.op)
                    == Some(crate::hir::CoreOp::ArrayForm));
        if expected_shape != MathShape::Scalar || named_collection || dense_form {
            return self.expr(env, point, None, effect);
        }
        if matches!(point, Expr::Name(_))
            || matches!(wanted, Some(Type::Result(value, _)) if value.as_ref() == real)
            || self.scalar_operand(env, point)
        {
            return self.expr(env, point, Some(real), effect);
        }

        // Keep the old scalar context. Only independently checked real
        // collections may recover. Bound the cumulative cost of speculative
        // snapshots; ordinary contextual scalar checking never needs a probe.
        let cost = 64usize
            .saturating_add(self.result.expressions.len())
            .saturating_add(self.result.bindings.len())
            .saturating_add(self.result.operations.len());
        let Some(remaining) = self.observation_probes.get().checked_sub(cost) else {
            return self.expr(env, point, Some(real), effect);
        };
        self.observation_probes.set(remaining);
        let mut alternative = self.clone();
        let first = match self.expr(env, point, Some(real), effect) {
            Ok(ty) => return Ok(ty),
            Err(error) => error,
        };
        // Complexity admission is sticky across the two states.
        if self.cx.complexity_error().is_some() {
            return Err(first);
        }
        if let Ok(ty) = alternative.expr(env, point, None, effect) {
            let actual = alternative.resolve(&ty)?;
            let shape = MathShape::of(&actual);
            if shape != MathShape::Scalar
                && shape
                    .inner(&actual)
                    .is_some_and(|item| alternative.unify(item, real).is_ok())
            {
                *self = alternative;
                return Ok(ty);
            }
        }
        Err(first)
    }

    pub(super) fn mathesis_types(
        &mut self,
        spec: &Builtin,
        types: &[Type],
        want: Option<&Type>,
    ) -> R<Type> {
        let signature = spec.math_signature().expect("registry Mathesis signature");
        let mut operands = types
            .iter()
            .map(|ty| self.resolve(ty))
            .collect::<R<Vec<_>>>()?;
        if spec.polynomial() {
            use crate::hir::CoreOp;
            let want_shape = want
                .map(|ty| self.resolve(ty))
                .transpose()?
                .as_ref()
                .map(MathShape::of);
            if spec.op == Some(CoreOp::PolyEval) {
                if matches!(operands.get(1), Some(Type::Var(_))) {
                    if let Some(shape @ (MathShape::Sequence | MathShape::Dense)) = want_shape {
                        let points = shape.wrap(self.cx.fresh());
                        self.unify(&operands[1], &points)?;
                        operands[1] = points;
                    }
                }
            } else if spec.op != Some(CoreOp::PolyDegree) {
                // An explicit coefficient operand fixes the carrier of an
                // unresolved peer; otherwise use the output hint or the
                // historical strict-sequence default.
                let shape = operands
                    .iter()
                    .map(MathShape::of)
                    .find(|shape| *shape != MathShape::Scalar)
                    .or(want_shape.filter(|shape| *shape != MathShape::Scalar))
                    .unwrap_or(MathShape::Sequence);
                for ty in &mut operands {
                    if matches!(ty, Type::Var(_)) {
                        let matched = shape.wrap(self.cx.fresh());
                        self.unify(ty, &matched)?;
                        *ty = matched;
                    }
                }
            }
        }
        if spec.distribution_grid() && matches!(operands.get(1), Some(Type::Var(_))) {
            if let Some(Type::Result(points, _)) = want.map(|ty| self.resolve(ty)).transpose()? {
                let shape = MathShape::of(&points);
                if shape != MathShape::Scalar {
                    let source = shape.wrap(p(Prim::R));
                    self.unify(&operands[1], &source)?;
                    operands[1] = source;
                }
            }
        }
        if spec.shape == Shape::Elementwise && matches!(operands.as_slice(), [Type::Var(_)]) {
            // A unary elementwise result proves its operand shape. The
            // registry still checks the scalar domain; the output doesn't
            // need to identify it (floor, for instance, works on every
            // numeric domain).
            if let Some(shape) = want
                .map(|ty| self.resolve(ty))
                .transpose()?
                .as_ref()
                .map(MathShape::of)
                .filter(|shape| *shape != MathShape::Scalar)
            {
                let source = shape.wrap(self.cx.fresh());
                self.unify(&operands[0], &source)?;
                operands[0] = source;
            }
        }
        let inputs = operands.iter().collect::<Vec<_>>();
        let (shape, elements) = spec
            .math_operands(&inputs)
            .map_err(|error| self.err(format!("{}: {error}", spec.canonical)))?;
        let numeric = self.cx.fresh();
        for (actual, &param) in elements.iter().zip(signature.inputs) {
            if param == MathType::QT {
                continue;
            }
            if spec.mathematical_series(param) {
                if let Some(item) = actual.array_element() {
                    self.unify(item, &numeric)?;
                    continue;
                }
            }
            let expected = param
                .instantiate(&numeric)
                .expect("Mathesis input signatures do not coerce");
            self.unify(actual, &expected)?;
        }
        if signature
            .inputs
            .iter()
            .any(|param| param.numeric_parameter())
        {
            self.req(Class::Num, &numeric)?;
        }

        if signature.inputs.contains(&MathType::SeqEq) {
            self.req(Class::Eq, &numeric)?;
        }

        let mut domain = self.resolve(&numeric)?;
        let probability = elements
            .iter()
            .zip(signature.inputs)
            .find_map(|(ty, param)| (*param == MathType::QT).then_some(*ty));
        if (signature.output.domain_dependent() || probability.is_some())
            && matches!(domain, Type::Var(_))
        {
            // A contextual approximate result determines r; all other
            // unresolved operands need explicit input precision, save the
            // established default for ordinary unsuffixed integer literals.
            let wanted = want.map(|ty| self.resolve(ty)).transpose()?;
            if spec.math_output(shape, &p(Prim::R)) == wanted && wanted.is_some()
                || probability.is_some_and(|ty| *ty == p(Prim::R))
            {
                self.unify(&numeric, &p(Prim::R))?;
            } else {
                self.require_exact_numeric(&numeric, spec.canonical)?;
            }
            domain = self.resolve(&numeric)?;
        }
        if let Some(actual) = probability {
            let expected = MathType::QT.instantiate(&domain).ok_or_else(|| {
                self.err(format!("{} needs a known numeric domain", spec.canonical))
            })?;
            self.unify(actual, &expected)?;
        }
        spec.math_output(shape, &domain)
            .ok_or_else(|| self.err(format!("{} needs a known numeric domain", spec.canonical)))
    }
}

#[cfg(test)]
mod tests {
    use super::R;
    use crate::infer::{infer, InferResult};

    fn prepare(source: &str) -> R<InferResult> {
        let parsed = crate::parser::parse(source).unwrap();
        let resolved = crate::resolve::resolve(&parsed).unwrap();
        infer(&parsed, &resolved)
    }

    #[test]
    fn shared_mathesis_signatures_infer_at_direct_and_first_class_calls() {
        let source = r#"<< "math" : m
<< "poly" : p
<< "num" : n0
floor(x:~a):z | num ~a := m.floor x
ff:[q]->[z] := &m.floor
sine:array[r]->array[r] := &m.sin
r0:r := m.sin 0
r1:[r] := m.exp [0 1]
recip:q := m.recip 3
pol:[d] := p.mul [1.20d] [2.30d]
integral:[q] := p.integ pol
prin:[r] := p.integ r1
arr:array[r] := @ sine (form [2] r1)
constants:(r,r,r) := (m.pi,m.e,m.tau)
gc:[n] := m.gcd [-24 0] 12
gt:array[n] := m.gcd (form [2] [2z 4z]) 6
f(x:r):r := - x 3r
outcome:r^solvererr := n0.bisect &f 0 8 .{ max := 100, tol := 0.001r }
rb:(r->r)->r->r->.{tol:r,max:n}->r^solvererr := &n0.bisect
recovered:r := ^= outcome =>
    _ : 0r
"#;
        prepare(source).unwrap();
        let program = crate::parser::parse(source).unwrap();
        crate::semantic::prepare(&program, crate::semantic::Mode::Script).unwrap();
    }

    #[test]
    fn unary_mathesis_reference_uses_expected_shape_without_picking_a_domain() {
        let source = r#"<<"math"
wave : _ -> array[r] := &math.sin
round_seq : _ -> [z] := &math.floor
sample := @ wave form [2n] [0r 0r]
exact := @ round_seq [1.25d -2.75d]
approx := @ round_seq [1.25r -2.75r]
"#;
        let parsed = crate::parser::parse(source).unwrap();
        crate::semantic::prepare(&parsed, crate::semantic::Mode::Script).unwrap();
    }

    #[test]
    fn mathesis_static_types_reject_precision_shape_and_callback_mismatches() {
        for (source, diagnostic) in [
            (
                r#"<< "math"
bad := math.sin 1q
"#,
                "cannot unify",
            ),
            (
                r#"<< "math"
bad := math.hypot (form [1] [1r]) [1r]
"#,
                "cannot mix",
            ),
            (
                r#"<< "math"
bad := math.exp [[1r]]
"#,
                "cannot unify",
            ),
            (
                r#"<< "poly"
bad := poly.eval [1q] 1r
"#,
                "cannot unify",
            ),
            (
                r#"<< "num"
bad := num.diff (\x -> print x) 2r 0.01r
"#,
                "cannot unify",
            ),
        ] {
            let err = prepare(source).unwrap_err();
            assert!(err.message.contains(diagnostic), "{source}: {err}");
        }
    }
}
