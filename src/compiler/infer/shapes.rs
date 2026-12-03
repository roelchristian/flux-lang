//! Conservative array shape evidence, independent of element-type unification.
mod facts;

use super::{InferError, InferErrorKind, InferResult, R};
use crate::{
    core::shape::{
        dimension_limit_message, BroadcastFrame, CallableShape, Dimension, DimensionBudget,
        FrameId, Operand, Refinement, MAX_FRAMES, MAX_RANK, MAX_VARIABLES, MAX_WRAPPER_DEPTH,
    },
    hir::CoreOp,
    parser::{
        shape_combinator, ArrayDimension, DimOp, DimOperand, Expr, MatchPattern, MatchPatternKind,
        Program, ShapeCombinator, Stmt, TypeAnnotation, TypeAnnotationKind as K,
    },
    resolve::{Resolution, SymbolId, SymbolKind},
    types::{Scheme, Type},
};
use facts::{
    contradict, core_fact, fact, facts_conflict, frame_shape, match_argument, proves, AxisTemplate,
    Callable, Extent, Fact, Shape, NO_FRAMES,
};
use std::{cmp::Ordering, collections::HashMap, ops::Range, rc::Rc};

// Joining known compositions can share subexpressions. Bound abstract
// execution independently of source limits, never interpreting actual values.
const MAX_SUMMARY_STEPS: usize = 128;

#[derive(Default)]
struct Contract {
    inputs: Vec<Option<Refinement>>,
    output: Option<Refinement>,
    variables: Vec<String>,
    frames: Vec<String>,
    broadcast: Option<BroadcastFrame>,
}

pub(super) fn check(p: &Program, names: &Resolution, inferred: &mut InferResult) -> R<()> {
    let checked_access = inferred
        .operations
        .values()
        .any(|op| matches!(op, super::Operation::Builtin(name) if matches!(name.as_str(), "arr.get" | crate::core::shape::BIND_VECTOR)));
    if !inferred.has_shape_annotations && p.frame_broadcasts.is_empty() && !checked_access {
        return Ok(());
    }
    let mut pass = Pass {
        names,
        types: inferred,
        frame_broadcasts: &p.frame_broadcasts,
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
    inferred.shape_contracts = pass
        .contracts
        .into_iter()
        .filter_map(|(id, c)| {
            let output = c.output.filter(Refinement::requires_return_check);
            (output.is_some() || c.inputs.iter().any(Option::is_some)).then(|| {
                let shape = CallableShape {
                    broadcast: c.broadcast,
                    inputs: c.inputs,
                    output,
                };
                (id, std::sync::Arc::new(shape))
            })
        })
        .collect();
    inferred.shape_signatures = signatures;
    Ok(())
}

impl Contract {
    fn signature(&self, scheme: &Scheme) -> String {
        let mut fields = vec![];
        let mut ty = &scheme.ty;
        for input in &self.inputs {
            let Type::Fun(arg, rest) = ty else {
                return scheme.to_string();
            };
            let arg_text = self.render(arg, input.as_ref());
            fields.push(if matches!(**arg, Type::Fun(..)) {
                format!("({arg_text})")
            } else {
                arg_text
            });
            ty = rest;
        }
        fields.push(self.render(ty, self.output.as_ref()));
        let mut result = fields.join("->");
        for (i, constraint) in scheme.constraints.iter().enumerate() {
            result.push_str(if i == 0 { " | " } else { ", " });
            result.push_str(&constraint.to_string());
        }
        if let Some(broadcast) = self.broadcast {
            let [left, right, output] = [broadcast.left, broadcast.right, broadcast.output]
                .map(|id| self.frames[id.0].as_str());
            let separator = if scheme.constraints.is_empty() {
                " | "
            } else {
                ", "
            };
            result.push_str(&format!("{separator}broadcast {left} {right} {output}"));
        }
        result
    }
    fn render(&self, ty: &Type, refinement: Option<&Refinement>) -> String {
        let operand = |ty, shape| {
            let text = self.render(ty, shape);
            if matches!(ty, Type::Fun(..) | Type::Result(..)) {
                format!("({text})")
            } else {
                text
            }
        };
        match (ty, refinement) {
            (Type::Optional(inner), Some(Refinement::Optional(shape))) => {
                format!("?{}", operand(inner, Some(shape)))
            }
            (Type::Result(ok, err), Some(Refinement::Result { success, failure })) => {
                format!(
                    "{}^{}",
                    operand(ok, success.as_deref()),
                    operand(err, failure.as_deref())
                )
            }
            (ty, Some(shape @ (Refinement::Array(dims) | Refinement::FramedArray(_, dims)))) => {
                let Some(element) = ty.array_element() else {
                    return ty.to_string();
                };
                let frame = match shape {
                    Refinement::FramedArray(FrameId(i), _) => {
                        Some(format!("{}...", self.frames[*i]))
                    }
                    _ => None,
                };
                let dims = frame
                    .into_iter()
                    .chain(dims.iter().map(|d| match d {
                        Dimension::Exact(n) => n.to_string(),
                        Dimension::Slot(i) => self.variables[*i].clone(),
                        Dimension::Computed(op, a, b) => {
                            let name = |i: usize| self.variables[i].clone();
                            format!(
                                "({} {} {})",
                                op.spelling(),
                                a.render(&name),
                                b.render(&name)
                            )
                        }
                        Dimension::Any => "_".into(),
                    }))
                    .collect::<Vec<_>>()
                    .join(" ");
                if dims.is_empty() {
                    format!("array[{element} |]")
                } else {
                    format!("array[{element} | {dims}]")
                }
            }
            _ => ty.to_string(),
        }
    }
}

struct Pass<'a> {
    names: &'a Resolution,
    types: &'a InferResult,
    frame_broadcasts: &'a std::collections::BTreeMap<usize, [String; 3]>,
    contracts: HashMap<SymbolId, Contract>,
    values: HashMap<SymbolId, Fact>,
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
            "shape annotations require a named declaration input or result array, optionally inside Optional or Result",
        )),
        K::Optional(t) | K::Action(t) | K::EffectAction(_, t) | K::EffectComposedAction(_, t) | K::ComposedAction(t) | K::Table(t) | K::Sequence(t) | K::ConstructorApply(_, t) => no_shape(t),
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

fn admit_operand(
    part: &DimOperand,
    variables: &[String],
    guaranteed_inputs: &[bool; MAX_VARIABLES],
    t: &TypeAnnotation,
    depth: usize,
    budget: &mut DimensionBudget,
) -> R<Operand> {
    if !budget.admit(depth) {
        return Err(error(t.span.clone(), dimension_limit_message()));
    }
    Ok(match part {
        DimOperand::Exact(n) => {
            usize::try_from(*n).map_err(|_| {
                error(
                    t.span.clone(),
                    "computed dimension operand exceeds native array size",
                )
            })?;
            Operand::Exact(*n)
        }
        DimOperand::Symbol(name) => variables
            .iter()
            .position(|v| v == name)
            .filter(|&index| guaranteed_inputs[index])
            .map(Operand::Slot)
            .ok_or_else(|| {
                error(
                    t.span.clone(),
                    format!("computed dimension {name} needs an unconditional shaped array input"),
                )
            })?,
        DimOperand::Computed(op, a, b) => Operand::Computed(
            *op,
            Box::new(admit_operand(
                a,
                variables,
                guaranteed_inputs,
                t,
                depth + 1,
                budget,
            )?),
            Box::new(admit_operand(
                b,
                variables,
                guaranteed_inputs,
                t,
                depth + 1,
                budget,
            )?),
        ),
    })
}

fn refinement(
    t: Option<&TypeAnnotation>,
    variables: &mut Vec<String>,
    frames: &mut Vec<String>,
    binder: bool,
    guaranteed_inputs: &[bool; MAX_VARIABLES],
    depth: usize,
) -> R<Option<Refinement>> {
    let Some(t) = t else { return Ok(None) };
    if depth > MAX_WRAPPER_DEPTH {
        no_shape(t).map_err(|_| error(t.span.clone(), "array shape wrapper depth exceeds 16"))?;
        return Ok(None);
    }
    let dims = match &t.kind {
        K::Optional(inner) => {
            return Ok(refinement(
                Some(inner),
                variables,
                frames,
                binder,
                guaranteed_inputs,
                depth + 1,
            )?
            .map(|shape| Refinement::Optional(Box::new(shape))))
        }
        K::Result(ok, err) => {
            let success = refinement(
                Some(ok),
                variables,
                frames,
                binder,
                guaranteed_inputs,
                depth + 1,
            )?
            .map(Box::new);
            let failure = refinement(
                Some(err),
                variables,
                frames,
                binder,
                guaranteed_inputs,
                depth + 1,
            )?
            .map(Box::new);
            return Ok((success.is_some() || failure.is_some())
                .then_some(Refinement::Result { success, failure }));
        }
        K::ShapedArray(element, dims) => {
            no_shape(element)?;
            dims
        }
        _ => {
            no_shape(t)?;
            return Ok(None);
        }
    };
    let (frame, dims) = if let [ArrayDimension::Frame(name), tail @ ..] = dims.as_slice() {
        if binder && depth != 0 {
            return Err(error(
                t.span.clone(),
                "a variadic input frame requires a direct shaped array parameter",
            ));
        }
        let index = match frames.iter().position(|known| known == name) {
            Some(index) => index,
            None if binder && frames.len() < MAX_FRAMES => {
                let index = frames.len();
                frames.push(name.clone());
                index
            }
            None if binder => {
                return Err(error(
                    t.span.clone(),
                    format!(
                    "a callable may use at most {MAX_FRAMES} distinct named variadic array frames",
                ),
                ));
            }
            None => {
                return Err(error(
                    t.span.clone(),
                    "array result frame needs a direct framed array input with the same name",
                ));
            }
        };
        (Some(FrameId(index)), tail)
    } else {
        (None, dims.as_slice())
    };
    let dims = dims
        .iter()
        .map(|dim| {
            Ok(match dim {
                ArrayDimension::Frame(_) => {
                    return Err(error(
                        t.span.clone(),
                        "a variadic array frame must be first",
                    ))
                }
                ArrayDimension::Computed(op, left, right) => {
                    if binder {
                        return Err(error(
                            t.span.clone(),
                            "computed dimensions are allowed only in callable results",
                        ));
                    }
                    let mut budget = DimensionBudget::new();
                    budget.admit(0);
                    let left =
                        admit_operand(left, variables, guaranteed_inputs, t, 1, &mut budget)?;
                    let right =
                        admit_operand(right, variables, guaranteed_inputs, t, 1, &mut budget)?;
                    if !Dimension::valid_computation(*op, &left, &right) {
                        return Err(error(
                            t.span.clone(),
                            "computed dimension overflows native array size",
                        ));
                    }
                    Dimension::Computed(*op, left, right)
                }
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
        .collect::<R<Box<[_]>>>()?;
    Ok(Some(if let Some(frame) = frame {
        Refinement::FramedArray(frame, dims)
    } else {
        Refinement::Array(dims)
    }))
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
                        .map(|a| {
                            refinement(
                                a.as_ref(),
                                &mut c.variables,
                                &mut c.frames,
                                true,
                                &[false; MAX_VARIABLES],
                                0,
                            )
                        })
                        .collect::<R<_>>()?;
                    if let Some([left, right, output]) = self.frame_broadcasts.get(&stmt.start()) {
                        let bad = |message| error(stmt.start()..stmt.start(), message);
                        let input = |name: &str| {
                            c.frames
                                .iter()
                                .position(|frame| frame == name)
                                .map(FrameId)
                                .ok_or_else(|| {
                                    bad("broadcast source frame needs a direct shaped array input")
                                })
                        };
                        let left = input(left)?;
                        let right = input(right)?;
                        if left == right {
                            return Err(bad("broadcast requires two distinct input frame names"));
                        }
                        if c.frames.contains(output) || c.frames.len() == MAX_FRAMES {
                            return Err(bad("broadcast output needs a fresh frame name within the frame slot limit"));
                        }
                        c.broadcast = Some(BroadcastFrame {
                            left,
                            right,
                            output: FrameId(c.frames.len()),
                        });
                        c.frames.push(output.clone());
                    }
                    let guaranteed_inputs = crate::core::shape::unconditional_slots(&c.inputs);
                    c.output = refinement(
                        result_type.as_ref(),
                        &mut c.variables,
                        &mut c.frames,
                        false,
                        &guaranteed_inputs,
                        0,
                    )?;
                    if c.broadcast.is_some_and(|relation| {
                        !c.output
                            .as_ref()
                            .is_some_and(|output| output.uses_frame(relation.output))
                    }) {
                        return Err(error(
                            stmt.start()..stmt.start(),
                            "broadcast output frame must appear in the callable result",
                        ));
                    }
                    if c.inputs.is_empty() && c.output.as_ref().is_some_and(Refinement::computed) {
                        let t = result_type.as_ref().expect("computed result annotation");
                        return Err(error(
                            t.span.clone(),
                            "computed dimensions require a callable result",
                        ));
                    }
                    if c.output.as_ref().is_some_and(|output| {
                        output.requires_return_check()
                            && !output.slots_guaranteed(&guaranteed_inputs)
                    }) {
                        let t = result_type.as_ref().expect("computed result annotation");
                        return Err(error(
                            t.span.clone(),
                            "all slots in a checked result contract must bind unconditionally",
                        ));
                    }
                    if c.frames.iter().any(|name| c.variables.contains(name)) {
                        return Err(error(
                            stmt.start()..stmt.start(),
                            "a variadic frame name cannot also be used as a scalar dimension",
                        ));
                    }
                    for (&param, dims) in self.names.parameters(stmt).iter().zip(&c.inputs) {
                        if let Some(dims) = dims {
                            self.values.insert(
                                param,
                                fact(Some(dims), &|i| Extent::Symbol(id, i), &NO_FRAMES),
                            );
                        }
                    }
                    if let Some(template) = self.axis_template(self.names.parameters(stmt), body) {
                        self.values.insert(
                            id,
                            Fact::Function(Rc::new(Callable::Axis(Rc::new(template), vec![]))),
                        );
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
                let runtime_guard = want.requires_return_check();
                let want = fact(Some(want), &|i| Extent::Symbol(id, i), &NO_FRAMES);
                if !proves(&want, &shape) && (!runtime_guard || facts_conflict(&want, &shape)) {
                    let mut failure =
                        error(self.span(body), "array result shape is not established");
                    failure.expected = Some(want.show());
                    failure.actual = Some(shape.show());
                    return Err(failure);
                }
            }
            if arity == 0 && !matches!(shape, Fact::Unknown) {
                self.values.insert(id, shape);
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

    fn axis_template(&self, formals: &[SymbolId], expr: &Expr) -> Option<AxisTemplate> {
        let (body, lexical_inputs) =
            if let Some((lambda_params, body, args)) = self.inline_application(expr) {
                // Declared tacit arity lowers to an immediate application of a
                // lambda. Follow only formal parameter forwarding, not arbitrary
                // computation or captures in the application.
                let inputs = lambda_params
                    .into_iter()
                    .zip(args.into_iter().rev())
                    .map(|(lambda_param, arg)| {
                        if !matches!(arg, Expr::Name(_)) {
                            return None;
                        }
                        let supplied = self.names.reference(arg)?;
                        let slot = formals.iter().position(|&formal| formal == supplied)?;
                        Some((lambda_param, slot))
                    })
                    .collect::<Option<Vec<_>>>()?;
                (body, inputs)
            } else {
                (expr, formals.iter().copied().zip(0..).collect())
            };
        let Expr::Call(_, args) = body else {
            return None;
        };
        let op = self.builtin(body)?;
        let source_count = axis_source_count(op)?;
        let configuration = literal_fact(args.first()?);
        if !matches!(configuration, Fact::Natural(_) | Fact::NaturalList(_)) {
            return None;
        }
        let first = args.len().checked_sub(source_count)?;
        if first == 0 {
            return None;
        }
        let sources = args[first..]
            .iter()
            .enumerate()
            .map(|(i, arg)| {
                if !matches!(arg, Expr::Name(_)) {
                    return None;
                }
                let id = self.names.reference(arg)?;
                let slot = lexical_inputs.iter().find(|&&(formal, _)| formal == id)?.1;
                Some((first + i, slot))
            })
            .collect::<Option<_>>()?;
        Some(AxisTemplate {
            op,
            arity: formals.len(),
            configuration,
            operand_count: args.len(),
            sources,
        })
    }

    fn expr(&mut self, e: &Expr) -> R<Fact> {
        let shape = match e {
            Expr::Name(_) if self.builtin(e) == Some(CoreOp::Absent) => {
                Fact::optional(true, Fact::Impossible)
            }
            Expr::Name(_) => self
                .names
                .reference(e)
                .and_then(|id| self.values.get(&id))
                .cloned()
                .unwrap_or_default(),
            Expr::Int(_) | Expr::Num(_) => literal_fact(e),
            Expr::Array(items) => {
                for item in items {
                    self.expr(item)?;
                }
                literal_fact(e)
            }
            Expr::Lambda(.., body) | Expr::TypedLambda(.., body) => {
                self.expr(body)?;
                self.axis_template(self.names.lambda_parameters(e), body)
                    .map(|template| {
                        Fact::Function(Rc::new(Callable::Axis(Rc::new(template), vec![])))
                    })
                    .unwrap_or_default()
            }
            Expr::Ref(_) => {
                if let Some(id) = self.names.reference(e) {
                    if self.contracts.contains_key(&id) {
                        return Ok(Fact::Function(Rc::new(Callable::Named(id, vec![]))));
                    }
                    if let Some(Fact::Function(callable)) = self.values.get(&id) {
                        return Ok(Fact::Function(callable.clone()));
                    }
                }
                match self.builtin(e) {
                    Some(op) if summarized_core(op) => {
                        Fact::Function(Rc::new(Callable::Core(op, vec![])))
                    }
                    _ => Fact::Unknown,
                }
            }
            Expr::Call(_, args) => {
                match shape_combinator(e) {
                    Some(ShapeCombinator::Compose(outer, inner)) => {
                        return Ok(match (self.expr(outer)?, self.expr(inner)?) {
                            (Fact::Function(outer), Fact::Function(inner)) => {
                                let steps = 1 + outer.steps() + inner.steps();
                                if steps > MAX_SUMMARY_STEPS {
                                    Fact::Unknown
                                } else {
                                    Fact::Function(Rc::new(Callable::Compose {
                                        outer,
                                        inner,
                                        steps,
                                    }))
                                }
                            }
                            _ => Fact::Unknown,
                        });
                    }
                    Some(ShapeCombinator::ComposeMany(stages)) => {
                        // Check stages in written order, then build the
                        // right-associated shape summary without evaluating them.
                        let stages = stages
                            .iter()
                            .map(|stage| self.expr(stage))
                            .collect::<R<Vec<_>>>()?;
                        let mut result = Fact::Unknown;
                        for (i, stage) in stages.into_iter().rev().enumerate() {
                            if i == 0 {
                                result = stage;
                                continue;
                            }
                            let (Fact::Function(outer), Fact::Function(inner)) = (stage, result)
                            else {
                                return Ok(Fact::Unknown);
                            };
                            let steps = 1 + outer.steps() + inner.steps();
                            if steps > MAX_SUMMARY_STEPS {
                                return Ok(Fact::Unknown);
                            }
                            result = Fact::Function(Rc::new(Callable::Compose {
                                outer,
                                inner,
                                steps,
                            }));
                        }
                        return Ok(result);
                    }
                    Some(ShapeCombinator::Rank {
                        rank,
                        callback,
                        operation,
                    }) if self.builtin(operation) == Some(CoreOp::ArrayRankMap) => {
                        self.expr(rank)?;
                        self.expr(callback)?;
                        let rank = natural(rank)
                            .and_then(|n| usize::try_from(n).ok())
                            .filter(|&n| n <= MAX_RANK);
                        return Ok(rank.map_or(Fact::Unknown, |n| {
                            Fact::Function(Rc::new(Callable::Rank(n)))
                        }));
                    }
                    _ => {}
                }
                if self.builtin(e) == Some(CoreOp::Apply) {
                    if let Some((formals, body, arguments)) = self.inline_application(e) {
                        for (&formal, argument) in formals.iter().zip(arguments.iter().rev()) {
                            let fact = self.expr(argument)?;
                            self.values.insert(formal, fact);
                        }
                        let result = self.expr(body)?;
                        for formal in formals {
                            self.values.remove(&formal);
                        }
                        return Ok(result);
                    }
                }
                if self.builtin(e) == Some(CoreOp::ApplyTuple) {
                    if let [function, Expr::Tuple(arguments)] = args.as_slice() {
                        let callable = self.expr(function)?;
                        let facts = arguments
                            .iter()
                            .map(|a| self.expr(a))
                            .collect::<R<Vec<_>>>()?;
                        return Ok(self.apply_known(&callable, &facts));
                    }
                }
                if self.builtin(e) == Some(CoreOp::ArrayCartesianMany) {
                    if let [callback, Expr::Tuple(arguments)] = args.as_slice() {
                        self.expr(callback)?;
                        let mut shape = Vec::new();
                        let mut known = true;
                        for argument in arguments {
                            let fact = self.expr(argument)?;
                            if let Some(extents) =
                                fact.array().filter(|xs| shape.len() + xs.len() <= MAX_RANK)
                            {
                                shape.extend_from_slice(extents);
                            } else {
                                known = false;
                            }
                        }
                        return Ok(if known {
                            Fact::Array(shape)
                        } else {
                            Fact::Unknown
                        });
                    }
                }
                if self.builtin(e) == Some(CoreOp::ArrayRankMany) {
                    if let [Expr::Array(ranks), callback, Expr::Tuple(arguments)] = args.as_slice()
                    {
                        let mut frame = Some(Vec::new());
                        self.expr(callback)?;
                        if ranks.len() != arguments.len() {
                            return Ok(Fact::Unknown);
                        }
                        for (argument, rank) in arguments.iter().zip(ranks) {
                            let fact = self.expr(argument)?;
                            let rank = natural(rank).and_then(|n| usize::try_from(n).ok());
                            let source = fact
                                .array()
                                .zip(rank)
                                .and_then(|(shape, n)| frame_shape(shape, n));
                            frame = frame
                                .as_ref()
                                .zip(source.as_ref())
                                .and_then(|(a, b)| broadcast(a, b));
                        }
                        return Ok(frame.map_or(Fact::Unknown, Fact::Array));
                    }
                }
                if self.builtin(e) == Some(CoreOp::AlignedMap) {
                    if let [function, Expr::Tuple(arguments)] = args.as_slice() {
                        self.expr(function)?;
                        let mut frame = Some(Vec::new());
                        for argument in arguments {
                            let fact = self.expr(argument)?;
                            frame = frame
                                .as_ref()
                                .zip(fact.array())
                                .and_then(|(a, b)| broadcast(a, b));
                        }
                        return Ok(frame.map_or(Fact::Unknown, Fact::Array));
                    }
                }
                let facts = args.iter().map(|a| self.expr(a)).collect::<R<Vec<_>>>()?;
                if matches!(
                    self.types.operation_of(e),
                    Some(crate::core::operation::Operation::ScalarLift)
                ) {
                    let mut frame = Some(Vec::new());
                    for (arg, fact) in args.iter().zip(&facts) {
                        if self
                            .types
                            .type_of(arg)
                            .and_then(Type::array_element)
                            .is_some()
                        {
                            frame = frame
                                .as_ref()
                                .zip(fact.array())
                                .and_then(|(a, b)| broadcast(a, b));
                        }
                    }
                    return Ok(
                        if self
                            .types
                            .type_of(e)
                            .and_then(Type::array_element)
                            .is_some()
                        {
                            frame.map_or(Fact::Unknown, Fact::Array)
                        } else {
                            Fact::Unknown
                        },
                    );
                }
                if let Some(op) = self.builtin(e) {
                    if op == CoreOp::ArrayGet && self.types.type_of(e) != Some(&Type::Never) {
                        let proved = match facts.as_slice() {
                            [Fact::NaturalList(coords), Fact::Array(shape)] => {
                                coords.len() == shape.len()
                                    && coords.iter().zip(shape).all(|(coord, extent)| {
                                        matches!(extent, Extent::Exact(bound) if *coord > 0 && coord <= bound)
                                    })
                            }
                            _ => false,
                        };
                        if !proved {
                            return Err(error(
                                self.span(e),
                                "arr.get requires statically in-bounds coordinates and a known shape",
                            ));
                        }
                    }
                    if op == CoreOp::ArrayBindVector && self.types.type_of(e) != Some(&Type::Never)
                    {
                        let proved = match facts.as_slice() {
                            [Fact::Natural(width), Fact::Array(shape)] => {
                                matches!(shape.as_slice(), [Extent::Exact(n)] if n == width)
                            }
                            _ => false,
                        };
                        if !proved {
                            return Err(error(
                                self.span(e),
                                "dense binding requires a statically known rank-one extent that matches the pattern",
                            ));
                        }
                    }
                    self.operation(e, op, args, &facts)
                } else if let Some(id) = self.names.reference(e) {
                    if self.contracts.contains_key(&id) {
                        self.direct_call(id, &facts, Some(args))?
                    } else if let Some(function) = self.values.get(&id) {
                        self.apply_known(function, &facts)
                    } else {
                        Fact::Unknown
                    }
                } else {
                    Fact::Unknown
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
                    .unwrap_or_default();
                match e {
                    Expr::Block(..) => shape,
                    Expr::Fallible(..) | Expr::FallibleActionBody(..) => {
                        // The success value comes from the lexical tail;
                        // raised failures may originate in other statements.
                        Fact::result(shape, Fact::Unknown)
                    }
                    _ => Fact::Unknown,
                }
            }
            Expr::Propagate(inner) => match self.expr(inner)? {
                Fact::Result { success, .. } => (*success).clone(),
                Fact::Impossible => Fact::Impossible,
                _ => Fact::Unknown,
            },
            Expr::Cases(arms, otherwise) => {
                let mut combined = Fact::Impossible;
                for (predicate, branch) in arms {
                    self.expr(predicate)?;
                    combined = combined.join(self.expr(branch)?, 0);
                }
                combined.join(self.expr(otherwise)?, 0)
            }
            Expr::Match(subject, arms) => {
                let subject = self.expr(subject)?;
                let mut combined = Fact::Impossible;
                for arm in arms {
                    let possible = self.match_fact(&arm.pattern, &subject);
                    let branch = self.expr(&arm.body)?;
                    if possible {
                        combined = combined.join(branch, 0);
                    }
                }
                combined
            }
            Expr::Recover(subject, arms) => {
                let (mut combined, failure) = match self.expr(subject)? {
                    Fact::Result { success, failure } => ((*success).clone(), (*failure).clone()),
                    Fact::Impossible => (Fact::Impossible, Fact::Impossible),
                    _ => (Fact::Unknown, Fact::Unknown),
                };
                for arm in arms {
                    if matches!(arm.pattern, crate::parser::RecoveryPattern::Bind(_)) {
                        if let [binding] = self.names.recovery_bindings(arm) {
                            self.values.insert(*binding, failure.clone());
                        }
                    }
                    let branch = self.expr(&arm.body)?;
                    if !matches!(failure, Fact::Impossible) {
                        combined = combined.join(branch, 0);
                    }
                }
                combined
            }
            Expr::Pipeline(stages) => {
                let mut previous = Fact::Unknown;
                for stage in stages {
                    if let Some(id) = self.names.placeholder(stage) {
                        self.values.insert(id, previous);
                    }
                    previous = self.expr(stage)?;
                }
                previous
            }
            _ => {
                e.try_for_each_child(|child| self.expr(child).map(|_| ()))?;
                Fact::Unknown
            }
        };
        Ok(if self.types.type_of(e) == Some(&Type::Never) {
            Fact::Impossible
        } else {
            shape
        })
    }

    fn match_fact(&mut self, pattern: &MatchPattern, subject: &Fact) -> bool {
        match (&pattern.kind, subject) {
            (_, Fact::Impossible) => false,
            (MatchPatternKind::Bind(_), value) => {
                if let Some(id) = self.names.match_binding(pattern) {
                    self.values.insert(id, value.clone());
                }
                true
            }
            (MatchPatternKind::Optional(None), Fact::Optional { absent, .. }) => *absent,
            (MatchPatternKind::Optional(Some(inner)), Fact::Optional { present, .. }) => {
                self.match_fact(inner, present)
            }
            _ => true,
        }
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

    fn direct_call(&self, id: SymbolId, facts: &[Fact], authored_args: Option<&[Expr]>) -> R<Fact> {
        let Some(c) = self.contracts.get(&id) else {
            return Ok(Fact::Unknown);
        };
        if facts.len() != c.inputs.len() {
            return Ok(Fact::Unknown);
        }
        let mut bindings = [const { Extent::Unknown }; MAX_VARIABLES];
        let mut frames = NO_FRAMES;
        for (i, (expected, got)) in c.inputs.iter().zip(facts).enumerate() {
            if let Some(expected) = expected {
                if let Err(message) = match_argument(expected, got, &mut bindings, &mut frames) {
                    if let Some(args) = authored_args {
                        return Err(error(self.span(&args[i]), message));
                    }
                    // An indirect guard remains a runtime check. Do not
                    // infer anything from a call that would fail that guard.
                    return Ok(Fact::Unknown);
                }
            }
        }
        if let Some(relation) = c.broadcast {
            if let (Some(left), Some(right)) = (&frames[relation.left.0], &frames[relation.right.0])
            {
                let Some(result) = broadcast(left, right) else {
                    if let Some(arg) = authored_args.and_then(|args| args.first()) {
                        return Err(error(
                            self.span(arg),
                            "incompatible trailing axes for array broadcasting",
                        ));
                    }
                    return Ok(Fact::Unknown);
                };
                frames[relation.output.0] = Some(result);
            }
        }
        Ok(fact(c.output.as_ref(), &|i| bindings[i].clone(), &frames))
    }

    fn apply_known(&self, function: &Fact, args: &[Fact]) -> Fact {
        let Fact::Function(function) = function else {
            return Fact::Unknown;
        };
        let mut remaining = MAX_SUMMARY_STEPS;
        self.apply_callable(function, args, &mut remaining)
    }

    fn apply_callable(&self, callable: &Callable, args: &[Fact], fuel: &mut usize) -> Fact {
        if *fuel == 0 {
            return Fact::Unknown;
        }
        *fuel -= 1;
        match callable {
            Callable::Named(id, bound) => {
                let Some(contract) = self.contracts.get(id) else {
                    return Fact::Unknown;
                };
                let args: Vec<_> = bound.iter().chain(args).cloned().collect();
                if args.len() < contract.inputs.len() {
                    Fact::Function(Rc::new(Callable::Named(*id, args)))
                } else {
                    self.direct_call(*id, &args, None).unwrap_or_default()
                }
            }
            Callable::Core(op, bound) => {
                let args: Vec<_> = bound.iter().chain(args).cloned().collect();
                if crate::builtins::for_operation(*op).is_some_and(|b| args.len() < b.arity) {
                    Fact::Function(Rc::new(Callable::Core(*op, args)))
                } else {
                    summarized_shape(*op, &args)
                }
            }
            Callable::Axis(template, bound) => {
                let args: Vec<_> = bound.iter().chain(args).cloned().collect();
                match args.len().cmp(&template.arity) {
                    Ordering::Less => {
                        Fact::Function(Rc::new(Callable::Axis(template.clone(), args)))
                    }
                    Ordering::Equal => {
                        let mut facts = vec![Fact::Unknown; template.operand_count];
                        facts[0] = template.configuration.clone();
                        for &(operand, input) in &template.sources {
                            facts[operand] = args[input].clone();
                        }
                        summarized_shape(template.op, &facts)
                    }
                    Ordering::Greater => Fact::Unknown,
                }
            }
            Callable::Compose { outer, inner, .. } if args.len() == 1 => {
                let value = self.apply_callable(inner, args, fuel);
                self.apply_callable(outer, &[value], fuel)
            }
            Callable::Rank(rank) => {
                if let [Fact::Array(shape)] = args {
                    frame_shape(shape, *rank).map_or(Fact::Unknown, Fact::Array)
                } else {
                    Fact::Unknown
                }
            }
            Callable::Compose { .. } => Fact::Unknown,
        }
    }

    fn operation(&self, e: &Expr, op: CoreOp, args: &[Expr], facts: &[Fact]) -> Fact {
        match (op, facts) {
            (CoreOp::Apply, [function, arg]) => {
                return self.apply_known(function, std::slice::from_ref(arg));
            }
            (CoreOp::Map | CoreOp::OptMap, [f, Fact::Optional { absent, present }])
                if matches!(self.types.type_of(e), Some(Type::Optional(_))) =>
            {
                let present = if matches!(present.as_ref(), Fact::Impossible) {
                    Fact::Impossible
                } else {
                    self.apply_known(f, std::slice::from_ref(present.as_ref()))
                };
                return Fact::optional(*absent, present);
            }
            (CoreOp::Map | CoreOp::ResMap, [f, Fact::Result { success, failure }])
                if matches!(self.types.type_of(e), Some(Type::Result(..))) =>
            {
                let success = if matches!(success.as_ref(), Fact::Impossible) {
                    Fact::Impossible
                } else {
                    self.apply_known(f, std::slice::from_ref(success.as_ref()))
                };
                return Fact::result(success, (**failure).clone());
            }
            (CoreOp::ContextTraverse, [_, Fact::Array(shape)])
            | (CoreOp::ContextCollect, [Fact::Array(shape)])
                if args
                    .last()
                    .and_then(|arg| self.types.type_of(arg))
                    .and_then(Type::array_element)
                    .is_some() =>
            {
                // The checked dense traversal kernel rebuilds the source
                // structure once, only in the strict success/present branch.
                // Neither the failure payload nor an abstract effect inherits
                // a shape fact from the source.
                let present = Fact::Array(shape.clone());
                match self.types.type_of(e) {
                    Some(Type::Optional(item)) if item.array_element().is_some() => {
                        return Fact::optional(true, present);
                    }
                    Some(Type::Result(item, _)) if item.array_element().is_some() => {
                        return Fact::result(present, Fact::Unknown);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        let shape = summarized_shape(op, facts);
        if matches!(shape, Fact::Unknown) {
            self.array_operation(e, op, args, facts)
                .map_or(Fact::Unknown, Fact::Array)
        } else {
            shape
        }
    }

    fn array_operation(
        &self,
        e: &Expr,
        op: CoreOp,
        args: &[Expr],
        shapes: &[Fact],
    ) -> Option<Shape> {
        use CoreOp::*;
        self.types.type_of(e)?.array_element()?;

        let at = |i: usize| shapes.get(i)?.array();
        let both = |a, b| Some((at(a)?, at(b)?));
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
                (a.len() + b.len() <= MAX_RANK).then(|| a.iter().chain(b).cloned().collect())
            }
            Transpose => Some(at(0)?.iter().rev().cloned().collect()),
            ArrayDiag => {
                let [m, n] = at(0)?.as_slice() else {
                    return None;
                };
                let dim = match (m.clone(), n.clone()) {
                    (a, b) if a == b => a,
                    (Extent::Exact(a), Extent::Exact(b)) => Extent::Exact(a.min(b)),
                    (Extent::Exact(0), _) | (_, Extent::Exact(0)) => Extent::Exact(0),
                    _ => Extent::Unknown,
                };
                Some(vec![dim])
            }
            ArrayStack => {
                let Expr::Array(cells) = args.first()? else {
                    return None;
                };
                let frame = at(1)?;
                (frame.len() + cells.len() <= MAX_RANK).then(|| {
                    frame
                        .iter()
                        .cloned()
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
                        Some(match dim {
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
                if contradict(k, other_k) {
                    return None;
                }
                Some(vec![m.clone(), n.clone()])
            }
            ArrayContract | ArrayDerivedContract => {
                let start = if op == ArrayDerivedContract { 4 } else { 2 };
                let (left, right) = both(start, start + 1)?;
                let (x, y) = (indices(0, left.len())?, indices(1, right.len())?);
                if x.len() != y.len()
                    || x.iter()
                        .zip(&y)
                        .any(|(&l, &r)| contradict(&left[l], &right[r]))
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
                        result = broadcast(&result, shape.array()?)?;
                    }
                }
                Some(result)
            }
            _ => None,
        }
    }
}

fn literal_fact(expr: &Expr) -> Fact {
    if let Expr::Array(items) = expr {
        if items.len() <= MAX_RANK {
            return items
                .iter()
                .map(natural)
                .collect::<Option<_>>()
                .map_or(Fact::Unknown, Fact::NaturalList);
        }
    }
    natural(expr).map_or(Fact::Unknown, Fact::Natural)
}

fn axis_source_count(op: CoreOp) -> Option<usize> {
    use CoreOp::*;
    match op {
        ArrayAxes
        | ArrayReduce
        | ArrayFold
        | ArraySumAxis
        | ArraySumAxes
        | ArrayReduceAxes
        | ArrayFoldAxes
        | ArrayScanAxis
        | ArrayInclusiveScanAxis
        | ArrayRankMap => Some(1),
        ArrayRankPair => Some(2),
        _ => None,
    }
}

fn summarized_core(op: CoreOp) -> bool {
    use CoreOp::*;
    axis_source_count(op).is_some()
        || matches!(
            op,
            LinSolve
                | Transpose
                | Sum
                | Product
                | Max
                | Min
                | All
                | Any
                | Reduce
                | Fold
                | Scan
                | ArrayScan
        )
}

fn summarized_shape(op: CoreOp, args: &[Fact]) -> Fact {
    fn array(op: CoreOp, facts: &[Fact]) -> Option<Shape> {
        use CoreOp::*;
        let last = || facts.last()?.array();
        let integer = || match facts.first()? {
            Fact::Natural(n) => usize::try_from(*n).ok(),
            _ => None,
        };
        let list = || match facts.first()? {
            Fact::NaturalList(ns) => Some(ns.as_slice()),
            _ => None,
        };
        match op {
            ArrayAxes => {
                let shape = last()?;
                let axes = checked_axes(list()?.iter().copied(), shape.len())?;
                (axes.len() == shape.len())
                    .then(|| axes.into_iter().map(|i| shape[i].clone()).collect())
            }
            Sum | Product | Max | Min | All | Any | Reduce | Fold => {
                let mut shape = last()?.clone();
                shape.pop()?;
                Some(shape)
            }
            ArrayReduce | ArrayFold | ArraySumAxis => {
                let mut shape = last()?.clone();
                let axis = integer()?.checked_sub(1)?;
                (axis < shape.len()).then(|| {
                    shape.remove(axis);
                    shape
                })
            }
            ArraySumAxes => {
                let axes = list()?;
                if axes.is_empty() {
                    return Some(Vec::new());
                }
                let shape = last()?;
                let axes = checked_axes(axes.iter().copied(), shape.len())?;
                Some(free_axes(shape, &axes).collect())
            }
            ArrayReduceAxes | ArrayFoldAxes => {
                let shape = last()?;
                let axes = checked_axes(list()?.iter().copied(), shape.len())?;
                Some(free_axes(shape, &axes).collect())
            }
            ArrayInclusiveScanAxis => {
                let shape = last()?;
                let axis = integer()?.checked_sub(1)?;
                (axis < shape.len()).then(|| shape.clone())
            }
            Scan | ArrayScan | ArrayScanAxis => {
                let mut shape = last()?.clone();
                let axis = if op == ArrayScanAxis {
                    integer()?.checked_sub(1)?
                } else {
                    shape.len().checked_sub(1)?
                };
                let axis = shape.get_mut(axis)?;
                *axis = Extent::compute(DimOp::Add, axis.clone(), Extent::Exact(1));
                Some(shape)
            }
            ArrayRankMap => frame_shape(last()?, integer()?),
            ArrayRankPair => {
                let [x, y] = list()? else { return None };
                let [.., left, right] = facts else {
                    return None;
                };
                let frame_left = frame_shape(left.array()?, usize::try_from(*x).ok()?)?;
                let frame_right = frame_shape(right.array()?, usize::try_from(*y).ok()?)?;
                broadcast(&frame_left, &frame_right)
            }
            _ => None,
        }
    }

    array(op, args).map_or_else(|| core_fact(op, args), Fact::Array)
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
    let axes = xs.iter().map(natural).collect::<Option<Vec<_>>>()?;
    checked_axes(axes.into_iter(), rank)
}

fn checked_axes(values: impl Iterator<Item = u64>, rank: usize) -> Option<Vec<usize>> {
    let mut seen = [false; MAX_RANK];
    values
        .map(|n| {
            let a = usize::try_from(n).ok()?.checked_sub(1)?;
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
        .filter(|(i, _)| !selected.contains(i))
        .map(|(_, d)| d.clone())
}

fn broadcast(a: &[Extent], b: &[Extent]) -> Option<Shape> {
    let rank = a.len().max(b.len());
    let axis = |xs: &[Extent], i: usize| {
        i.checked_sub(rank - xs.len())
            .map_or(Extent::Exact(1), |j| xs[j].clone())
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
