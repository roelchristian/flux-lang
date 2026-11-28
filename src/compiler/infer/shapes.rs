//! Optional, shallow array refinements, independent of element-type unification.
use super::{InferError, InferErrorKind, InferResult, R};
use crate::{
    core::shape::{Dimension, Inputs, MAX_RANK, MAX_VARIABLES},
    hir::CoreOp,
    parser::{ArrayDimension, Expr, Program, Stmt, TypeAnnotation, TypeAnnotationKind as K},
    resolve::{Resolution, SymbolId, SymbolKind},
    types::{Scheme, Type},
};
use std::{collections::HashMap, ops::Range};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Extent {
    Exact(u64),
    Symbol(SymbolId, usize),
    Unknown,
}
type Shape = Vec<Extent>;

#[derive(Default)]
struct Contract {
    inputs: Vec<Option<Vec<Dimension>>>,
    output: Option<Vec<Dimension>>,
    variables: Vec<String>,
}

pub(super) fn check(p: &Program, names: &Resolution, inferred: &mut InferResult) -> R<()> {
    if !inferred.has_shape_annotations {
        return Ok(());
    }
    let mut pass = Pass {
        names,
        types: inferred,
        contracts: HashMap::new(),
        values: HashMap::new(),
    };
    pass.collect(&p.defs)?;
    if let Some(entry) = &p.entry {
        pass.collect_expr(entry)?;
    }
    for group in &names.groups {
        for &i in group {
            pass.declaration(&p.defs[i])?;
        }
    }
    if let Some(entry) = &p.entry {
        pass.expr(entry)?;
    }
    let signatures: HashMap<_, _> = pass
        .contracts
        .iter()
        .filter_map(|(&id, c)| Some((id, c.signature(inferred.binding_type(id)?))))
        .collect();
    inferred.shape_inputs = pass
        .contracts
        .into_iter()
        .filter_map(|(id, c)| {
            c.inputs.iter().any(Option::is_some).then(|| {
                let params: Inputs = c
                    .inputs
                    .into_iter()
                    .map(|dims| dims.map(Vec::into_boxed_slice))
                    .collect();
                (id, params)
            })
        })
        .collect();
    inferred.shape_signatures = signatures;
    Ok(())
}

impl Contract {
    fn signature(&self, scheme: &Scheme) -> String {
        let render = |ty: &Type, dims: Option<&[Dimension]>| -> String {
            if let (Some(element), Some(dims)) = (ty.array_element(), dims) {
                let dims = dims
                    .iter()
                    .map(|d| match *d {
                        Dimension::Exact(n) => n.to_string(),
                        Dimension::Slot(i) => self.variables[i].clone(),
                        Dimension::Any => "_".into(),
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                if dims.is_empty() {
                    format!("array[{element} |]")
                } else {
                    format!("array[{element} | {dims}]")
                }
            } else {
                ty.to_string()
            }
        };
        let mut fields = vec![];
        let mut ty = &scheme.ty;
        for input in &self.inputs {
            let Type::Fun(arg, rest) = ty else {
                return scheme.to_string();
            };
            let arg_text = render(arg, input.as_deref());
            fields.push(if matches!(**arg, Type::Fun(..)) {
                format!("({arg_text})")
            } else {
                arg_text
            });
            ty = rest;
        }
        fields.push(render(ty, self.output.as_deref()));
        let mut result = fields.join("->");
        for (i, constraint) in scheme.constraints.iter().enumerate() {
            result.push_str(if i == 0 { " | " } else { ", " });
            result.push_str(&constraint.to_string());
        }
        result
    }
}

struct Pass<'a> {
    names: &'a Resolution,
    types: &'a InferResult,
    contracts: HashMap<SymbolId, Contract>,
    values: HashMap<SymbolId, Shape>,
}

fn error(span: Range<usize>, message: impl Into<String>) -> InferError {
    InferError {
        kind: InferErrorKind::TypeError,
        start: span.start,
        end: span.end,
        message: message.into(),
        expected: None,
        actual: None,
        constraint: Some("array shape".into()),
    }
}

fn no_shape(t: &TypeAnnotation) -> R<()> {
    match &t.kind {
        K::ShapedArray(..) => Err(error(
            t.span.clone(),
            "shape annotations are only supported on the outer array type of named declaration inputs and results",
        )),
        K::Optional(t) | K::Action(t) | K::Table(t) | K::Sequence(t) => no_shape(t),
        K::Dictionary(a, b) | K::Result(a, b) => {
            no_shape(a)?;
            no_shape(b)
        }
        K::NamedApply(_, ts) | K::Tuple(ts) | K::PositionalTable(ts) => {
            ts.iter().try_for_each(no_shape)
        }
        K::Record(fields) | K::OpenRecord(fields, _) => {
            fields.iter().try_for_each(|(_, t)| no_shape(t))
        }
        K::Function(args, out) => {
            args.iter().try_for_each(no_shape)?;
            no_shape(out)
        }
        _ => Ok(()),
    }
}

fn dimensions(
    t: Option<&TypeAnnotation>,
    variables: &mut Vec<String>,
    binder: bool,
) -> R<Option<Vec<Dimension>>> {
    let Some(t) = t else { return Ok(None) };
    let K::ShapedArray(element, dims) = &t.kind else {
        no_shape(t)?;
        return Ok(None);
    };
    no_shape(element)?;
    let dims = dims
        .iter()
        .map(|dim| {
            Ok(match dim {
                ArrayDimension::Exact(n) => Dimension::Exact(*n),
                ArrayDimension::Any => Dimension::Any,
                ArrayDimension::Symbol(name) => {
                    if let Some(i) = variables.iter().position(|v| v == name) {
                        Dimension::Slot(i)
                    } else if !binder {
                        return Err(error(
                            t.span.clone(),
                            format!("array result dimension {name} must occur in an input shape"),
                        ));
                    } else {
                        if variables.len() == MAX_VARIABLES {
                            return Err(error(
                                t.span.clone(),
                                "callable shape contains more than 64 distinct dimension variables",
                            ));
                        }
                        let i = variables.len();
                        variables.push(name.clone());
                        Dimension::Slot(i)
                    }
                }
            })
        })
        .collect::<R<_>>()?;
    Ok(Some(dims))
}

fn fact(id: SymbolId, dims: &[Dimension]) -> Shape {
    dims.iter()
        .map(|dim| match *dim {
            Dimension::Exact(n) => Extent::Exact(n),
            Dimension::Slot(i) => Extent::Symbol(id, i),
            Dimension::Any => Extent::Unknown,
        })
        .collect()
}

fn show(dims: impl IntoIterator<Item = impl std::fmt::Display>) -> String {
    let s = dims.into_iter().map(|d| d.to_string()).collect::<Vec<_>>();
    format!("[{}]", s.join(" "))
}

fn show_extent(e: Extent) -> String {
    match e {
        Extent::Exact(n) => n.to_string(),
        Extent::Symbol(_, index) => format!("~dim{}", index + 1),
        Extent::Unknown => "_".into(),
    }
}

fn accepts(required: &[Extent], actual: &[Extent]) -> bool {
    required.len() == actual.len()
        && required
            .iter()
            .zip(actual)
            .all(|(&want, &got)| want == Extent::Unknown || want == got)
}

impl Pass<'_> {
    fn span(&self, e: &Expr) -> Range<usize> {
        self.names.span(e).unwrap_or_else(|| {
            let start = self.names.offset(e).unwrap_or(0);
            start..start
        })
    }

    fn collect(&mut self, defs: &[Stmt]) -> R<()> {
        for stmt in defs {
            match stmt {
                Stmt::Def {
                    param_types,
                    result_type,
                    body,
                    ..
                } => {
                    let id = self
                        .names
                        .declaration(stmt)
                        .expect("resolved shape declaration");
                    let mut c = Contract::default();
                    c.inputs = param_types
                        .iter()
                        .map(|a| dimensions(a.as_ref(), &mut c.variables, true))
                        .collect::<R<_>>()?;
                    c.output = dimensions(result_type.as_ref(), &mut c.variables, false)?;
                    for (&param, dims) in self.names.parameters(stmt).iter().zip(&c.inputs) {
                        if let Some(dims) = dims {
                            self.values.insert(param, fact(id, dims));
                        }
                    }
                    if c.output.is_some() || c.inputs.iter().any(Option::is_some) {
                        self.contracts.insert(id, c);
                    }
                    self.collect_expr(body)?;
                }
                Stmt::Schema { fields, .. } => {
                    fields.iter().try_for_each(|(_, t)| no_shape(t))?;
                }
                Stmt::Sum { variants, .. } => {
                    for v in variants {
                        v.payload.iter().try_for_each(no_shape)?;
                    }
                }
                Stmt::Effect { body, .. } => self.collect_expr(body)?,
            }
        }
        Ok(())
    }

    fn collect_expr(&mut self, e: &Expr) -> R<()> {
        match e {
            Expr::TypedLambda(_, types, _) => types.iter().flatten().try_for_each(no_shape)?,
            Expr::Block(stmts, tail)
            | Expr::Action(stmts, tail)
            | Expr::Fallible(stmts, tail)
            | Expr::FallibleActionBody(stmts, tail) => {
                self.collect(stmts)?;
                if let Some(tail) = tail {
                    self.collect_expr(tail)?;
                }
                return Ok(());
            }
            _ => {}
        }
        e.try_for_each_child(|child| self.collect_expr(child))
    }

    fn declaration(&mut self, stmt: &Stmt) -> R<()> {
        let Some((body, arity)) = stmt.body_and_arity() else {
            return Ok(());
        };
        let shape = self.expr(body)?;
        if let Some(id) = self.names.declaration(stmt) {
            let declared = self.contracts.get(&id).and_then(|c| c.output.as_ref());
            if let Some(want) = declared {
                let want = fact(id, want);
                if self.types.type_of(body) != Some(&Type::Never)
                    && !shape.as_ref().is_some_and(|got| accepts(&want, got))
                {
                    let mut failure =
                        error(self.span(body), "array result shape is not established");
                    failure.expected = Some(show(want.into_iter().map(show_extent)));
                    failure.actual = Some(shape.map_or_else(
                        || "dynamic shape".into(),
                        |got| show(got.into_iter().map(show_extent)),
                    ));
                    return Err(failure);
                }
            }
            if arity == 0 {
                if let Some(shape) = shape {
                    self.values.insert(id, shape);
                }
            }
        }
        Ok(())
    }

    fn builtin(&self, e: &Expr) -> Option<CoreOp> {
        let s = self.names.symbol(self.names.reference(e)?);
        (s.kind == SymbolKind::External)
            .then(|| crate::builtins::lookup(&s.name).and_then(|b| b.op))
            .flatten()
    }

    fn expr(&mut self, e: &Expr) -> R<Option<Shape>> {
        let shape = match e {
            Expr::Name(_) => self
                .names
                .reference(e)
                .and_then(|id| self.values.get(&id))
                .cloned(),
            Expr::Call(_, args) => {
                if self.builtin(e) == Some(CoreOp::Apply) {
                    if let Some((formals, body, arguments)) = self.inline_application(e) {
                        for (&formal, argument) in formals.iter().zip(arguments.iter().rev()) {
                            if let Some(shape) = self.expr(argument)? {
                                self.values.insert(formal, shape);
                            }
                        }
                        let result = self.expr(body)?;
                        for formal in formals {
                            self.values.remove(&formal);
                        }
                        return Ok(result);
                    }
                }
                let shapes = args.iter().map(|a| self.expr(a)).collect::<R<Vec<_>>>()?;
                if let Some(op) = self.builtin(e) {
                    self.array_operation(e, op, args, &shapes)
                } else if let Some(id) = self.names.reference(e) {
                    self.direct_call(id, args, &shapes)?
                } else {
                    None
                }
            }
            Expr::Block(stmts, tail)
            | Expr::Action(stmts, tail)
            | Expr::Fallible(stmts, tail)
            | Expr::FallibleActionBody(stmts, tail) => {
                for stmt in stmts {
                    self.declaration(stmt)?;
                }
                let shape = tail
                    .as_ref()
                    .map(|tail| self.expr(tail))
                    .transpose()?
                    .flatten();
                if matches!(e, Expr::Block(..)) {
                    shape
                } else {
                    None
                }
            }
            Expr::Cases(arms, otherwise) => {
                let mut candidates = Vec::with_capacity(arms.len() + 1);
                for (predicate, branch) in arms {
                    self.expr(predicate)?;
                    candidates.push((branch, self.expr(branch)?));
                }
                candidates.push((otherwise.as_ref(), self.expr(otherwise)?));
                self.join(candidates)
            }
            Expr::Match(subject, arms) => {
                self.expr(subject)?;
                let candidates = arms
                    .iter()
                    .map(|a| Ok((&a.body, self.expr(&a.body)?)))
                    .collect::<R<Vec<_>>>()?;
                self.join(candidates)
            }
            Expr::Pipeline(stages) => {
                let mut previous = None;
                for stage in stages {
                    if let Some(id) = self.names.placeholder(stage) {
                        if let Some(shape) = previous.take() {
                            self.values.insert(id, shape);
                        }
                    }
                    previous = self.expr(stage)?;
                }
                previous
            }
            _ => {
                e.try_for_each_child(|child| self.expr(child).map(|_| ()))?;
                None
            }
        };
        Ok(shape)
    }

    // Parser-lowered tacit declarations use immediately applied hygienic
    // lambdas. Derive facts for this single lexical invocation without trying
    // to interpret an arbitrary first-class function or follow recursive calls.
    fn inline_application<'e>(
        &self,
        mut e: &'e Expr,
    ) -> Option<(Vec<SymbolId>, &'e Expr, Vec<&'e Expr>)> {
        let mut args = Vec::new();
        while let Expr::Call(_, pair) = e {
            if self.builtin(e) != Some(CoreOp::Apply) || pair.len() != 2 || args.len() == 64 {
                break;
            }
            args.push(&pair[1]);
            e = &pair[0];
        }
        let Expr::Lambda(_, body) = e else {
            return None;
        };
        let formals = self.names.lambda_parameters(e);
        (formals.len() == args.len()).then(|| (formals.to_vec(), body.as_ref(), args))
    }

    fn join(&self, candidates: Vec<(&Expr, Option<Shape>)>) -> Option<Shape> {
        let mut candidates = candidates
            .into_iter()
            .filter(|(e, _)| self.types.type_of(e) != Some(&Type::Never));
        let mut shape = candidates.next()?.1?;
        for (_, next) in candidates {
            let next = next?;
            if next.len() != shape.len() {
                return None;
            }
            for (known, alternative) in shape.iter_mut().zip(next) {
                if *known != alternative {
                    *known = Extent::Unknown;
                }
            }
        }
        Some(shape)
    }

    fn direct_call(
        &self,
        id: SymbolId,
        args: &[Expr],
        shapes: &[Option<Shape>],
    ) -> R<Option<Shape>> {
        let Some(c) = self.contracts.get(&id) else {
            return Ok(None);
        };
        let mut bindings = [Extent::Unknown; MAX_VARIABLES];
        for ((expected, got), arg) in c.inputs.iter().zip(shapes).zip(args) {
            let (Some(expected), Some(got)) = (expected, got) else {
                continue;
            };
            let mismatch = |message| error(self.span(arg), message);
            if expected.len() != got.len() {
                return Err(mismatch(format!(
                    "array argument rank mismatch: expected {}, got {}",
                    expected.len(),
                    got.len(),
                )));
            }
            for (&expected, &actual) in expected.iter().zip(got) {
                let required = match expected {
                    Dimension::Exact(n) => Extent::Exact(n),
                    Dimension::Slot(i) => {
                        let bound = bindings[i];
                        if bound == Extent::Unknown
                            || matches!((bound, actual), (Extent::Symbol(..), Extent::Exact(_)))
                        {
                            bindings[i] = actual;
                        }
                        bound
                    }
                    Dimension::Any => Extent::Unknown,
                };
                if let (Extent::Exact(x), Extent::Exact(y)) = (required, actual) {
                    if x != y {
                        return Err(mismatch(format!(
                            "array argument dimension mismatch: expected {x}, got {y}",
                        )));
                    }
                }
            }
        }
        Ok(c.output.as_ref().map(|dims| {
            dims.iter()
                .map(|d| match *d {
                    Dimension::Exact(n) => Extent::Exact(n),
                    Dimension::Slot(i) => bindings[i],
                    Dimension::Any => Extent::Unknown,
                })
                .collect()
        }))
    }

    fn array_operation(
        &self,
        e: &Expr,
        op: CoreOp,
        args: &[Expr],
        shapes: &[Option<Shape>],
    ) -> Option<Shape> {
        use CoreOp::*;
        self.types.type_of(e)?.array_element()?;

        let at = |i: usize| shapes.get(i)?.as_ref();
        let both = |a, b| Some((at(a)?, at(b)?));
        let integer = |i: usize| args.get(i).and_then(natural);
        let indices = |i: usize, rank: usize| axes(args.get(i)?, rank);
        match op {
            ArrayForm | ArrayReshape => {
                let Expr::Array(dims) = args.first()? else {
                    return None;
                };
                (dims.len() <= MAX_RANK).then(|| {
                    dims.iter()
                        .map(|d| natural(d).map_or(Extent::Unknown, Extent::Exact))
                        .collect()
                })
            }
            ArrayMap | Map => Some(at(1)?.clone()),
            ArrayZip => {
                let (a, b) = both(1, 2)?;
                broadcast(a, b)
            }
            ArrayOuter => {
                let (a, b) = both(1, 2)?;
                (a.len() + b.len() <= MAX_RANK).then(|| a.iter().chain(b).copied().collect())
            }
            Transpose => Some(at(0)?.iter().rev().copied().collect()),
            ArrayAxes => {
                let a = at(1)?;
                let axes = indices(0, a.len())?;
                (axes.len() == a.len()).then(|| axes.into_iter().map(|i| a[i]).collect())
            }
            Sum | Product | Max | Min | All | Any | Reduce | Fold => {
                let mut shape = at(args.len() - 1)?.clone();
                shape.pop()?;
                Some(shape)
            }
            ArrayReduce | ArrayFold => {
                let mut shape = at(args.len() - 1)?.clone();
                let axis = usize::try_from(integer(0)?).ok()?.checked_sub(1)?;
                if axis >= shape.len() {
                    return None;
                }
                shape.remove(axis);
                Some(shape)
            }
            ArrayReduceAxes | ArrayFoldAxes => {
                let shape = at(args.len() - 1)?;
                let ax = indices(0, shape.len())?;
                Some(free_axes(shape, &ax).collect())
            }
            Scan | ArrayScan | ArrayScanAxis => {
                let mut shape = at(args.len() - 1)?.clone();
                let axis = if op == ArrayScanAxis {
                    usize::try_from(integer(0)?).ok()?.checked_sub(1)?
                } else {
                    shape.len().checked_sub(1)?
                };
                let axis = shape.get_mut(axis)?;
                *axis = match *axis {
                    Extent::Exact(n) => Extent::Exact(n.checked_add(1)?),
                    _ => Extent::Unknown,
                };
                Some(shape)
            }
            ArrayDiag => {
                let [m, n] = at(0)?.as_slice() else {
                    return None;
                };
                let dim = match (*m, *n) {
                    (a, b) if a == b => a,
                    (Extent::Exact(a), Extent::Exact(b)) => Extent::Exact(a.min(b)),
                    (Extent::Exact(0), _) | (_, Extent::Exact(0)) => Extent::Exact(0),
                    _ => Extent::Unknown,
                };
                Some(vec![dim])
            }
            ArrayRankMap => {
                let shape = at(2)?;
                let cell_rank = usize::try_from(integer(0)?).ok()?;
                Some(shape.get(..shape.len().checked_sub(cell_rank)?)?.to_vec())
            }
            ArrayRankPair => {
                let Expr::Array(ranks) = args.first()? else {
                    return None;
                };
                let [x, y] = ranks.as_slice() else {
                    return None;
                };
                let (left, right) = both(2, 3)?;
                let (x, y) = (
                    usize::try_from(natural(x)?).ok()?,
                    usize::try_from(natural(y)?).ok()?,
                );
                broadcast(
                    &left[..left.len().checked_sub(x)?],
                    &right[..right.len().checked_sub(y)?],
                )
            }
            ArrayStack => {
                let Expr::Array(cells) = args.first()? else {
                    return None;
                };
                let frame = at(1)?;
                (frame.len() + cells.len() <= MAX_RANK).then(|| {
                    frame
                        .iter()
                        .copied()
                        .chain(
                            cells
                                .iter()
                                .map(|d| natural(d).map_or(Extent::Unknown, Extent::Exact)),
                        )
                        .collect()
                })
            }
            ArraySection => {
                let (Expr::Array(starts), Expr::Array(counts)) = (args.first()?, args.get(1)?)
                else {
                    return None;
                };
                let shape = at(2)?;
                if starts.len() != shape.len() || counts.len() != shape.len() {
                    return None;
                }
                shape
                    .iter()
                    .zip(starts.iter().zip(counts))
                    .map(|(dim, (s, c))| {
                        let s = natural(s)?.checked_sub(1)?;
                        let c = natural(c)?;
                        Some(match *dim {
                            Extent::Exact(n) => Extent::Exact(n.saturating_sub(s).min(c)),
                            _ if c == 0 => Extent::Exact(0),
                            _ => Extent::Unknown,
                        })
                    })
                    .collect()
            }
            ArrayMatMul => {
                let (left, right) = both(0, 1)?;
                let ([m, k], [other_k, n]) = (left.as_slice(), right.as_slice()) else {
                    return None;
                };
                if contradict(*k, *other_k) {
                    return None;
                }
                Some(vec![*m, *n])
            }
            ArrayContract => {
                let (left, right) = both(2, 3)?;
                let (x, y) = (indices(0, left.len())?, indices(1, right.len())?);
                if x.len() != y.len()
                    || x.iter()
                        .zip(&y)
                        .any(|(&l, &r)| contradict(left[l], right[r]))
                {
                    return None;
                }
                let result: Shape = free_axes(left, &x).chain(free_axes(right, &y)).collect();
                (result.len() <= MAX_RANK).then_some(result)
            }
            _ if op.lift_arity().is_some() => {
                let mut result = vec![];
                for (arg, shape) in args.iter().zip(shapes) {
                    if self.types.type_of(arg)?.array_element().is_some() {
                        result = broadcast(&result, shape.as_ref()?)?;
                    }
                }
                Some(result)
            }
            _ => None,
        }
    }
}

fn natural(e: &Expr) -> Option<u64> {
    match e {
        Expr::Int(i) => u64::try_from(*i).ok(),
        Expr::Num(raw) => raw.strip_suffix('n').unwrap_or(raw).parse().ok(),
        _ => None,
    }
}

fn axes(e: &Expr, rank: usize) -> Option<Vec<usize>> {
    let Expr::Array(xs) = e else { return None };
    let mut seen = [false; MAX_RANK];
    xs.iter()
        .map(|a| {
            let a = usize::try_from(natural(a)?).ok()?.checked_sub(1)?;
            if a >= rank || std::mem::replace(&mut seen[a], true) {
                return None;
            }
            Some(a)
        })
        .collect()
}

fn free_axes<'a>(dims: &'a [Extent], selected: &'a [usize]) -> impl Iterator<Item = Extent> + 'a {
    dims.iter()
        .enumerate()
        .filter_map(|(i, d)| (!selected.contains(&i)).then_some(*d))
}

fn contradict(a: Extent, b: Extent) -> bool {
    matches!((a, b), (Extent::Exact(x), Extent::Exact(y)) if x != y)
}

fn broadcast(a: &[Extent], b: &[Extent]) -> Option<Shape> {
    let rank = a.len().max(b.len());
    let axis = |xs: &[Extent], i: usize| {
        i.checked_sub(rank - xs.len())
            .map_or(Extent::Exact(1), |j| xs[j])
    };
    (0..rank)
        .map(|i| {
            let (a, b) = (axis(a, i), axis(b, i));
            match (a, b) {
                (a, b) if a == b => Some(a),
                (Extent::Exact(1), b) => Some(b),
                (a, Extent::Exact(1)) => Some(a),
                (Extent::Exact(_), Extent::Exact(_)) => None,
                // At successful broadcast any other actual axis must be 1 or
                // this exact non-singleton extent, so the result is fixed.
                (d @ Extent::Exact(_), _) | (_, d @ Extent::Exact(_)) => Some(d),
                _ => Some(Extent::Unknown),
            }
        })
        .collect()
}
