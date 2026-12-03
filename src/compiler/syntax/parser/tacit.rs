//! Parse and lower tacit function syntax without adding AST or runtime kinds.
use super::{
    combinators, originated, structural, Binding, Expr, FormattingApplication, Origin, PResult,
    Parser, Stmt, DIRECT_ARITY_LIMIT,
};
use crate::{
    core::applicatio::ApplicationForm,
    lexer::{compact_tacit_prefix, Token},
    Error,
};
use std::ops::Range;

mod arity;
mod modern;
pub(super) use arity::PendingArities;

const INPUT: &str = "\0tacit-input";
const CAPTURE_PREFIX: &str = "\0tacit-capture:";

const MAX_DEPTH: usize = 64;
const MAX_BRANCHES: usize = 64;

#[derive(Clone, Copy)]
struct Context {
    arity: usize,
    extended: bool,
}

impl Context {
    const LEGACY: Self = Self {
        arity: 1,
        extended: false,
    };

    // An implicit function operand, like the combiner of a fork, is not
    // itself an all-input branch. Its old unary rule remains in force.
    fn function(self) -> Self {
        Self { arity: 1, ..self }
    }
}

struct Tacit {
    kind: Kind,
    span: Range<usize>,
}

enum Kind {
    Input(usize),
    Constant(Expr),
    Direct(String, Vec<Tacit>),
    FunctionArg(Box<Tacit>, usize),
    Conditional(Box<Tacit>, Box<Tacit>, Box<Tacit>),
    Reference(String),
    Value(String),
    // Explicit nested function block, with its detached postorder origins.
    Nested(Expr, Vec<Origin>),
    // A comprehension is an expression, not a callable receiving the input
    // again. Only its source may refer to the surrounding input.
    Embedded(Expr, Vec<Origin>),
    Capture(String),
    Compose(Box<Tacit>, Box<Tacit>),
    BindCompose(Box<Tacit>, Box<Tacit>),
    SameKeyJoin(String, Box<Tacit>, Box<Tacit>, Box<Tacit>),
    JoinProjection(Box<Tacit>, Expr, Vec<Origin>, Range<usize>),
    EditBundle(Vec<&'static str>, Vec<Tacit>),
    Chain(Vec<Tacit>),
    Pair(Vec<Tacit>),
    Sequence(Vec<Tacit>),
    Dense(Vec<usize>, Vec<Tacit>),
    Record(Vec<(String, Tacit)>),
    Product(Box<Tacit>, Box<Tacit>),
    Modifier(combinators::Combinator, Option<Box<Tacit>>, Box<Tacit>),
    Permuted(Vec<usize>, Box<Tacit>),
    Fork(Box<Tacit>, Vec<Tacit>),
    Hook(Box<Tacit>, Box<Tacit>),
}

struct Capture {
    start: usize,
    name: String,
    body: Expr,
    origins: Vec<Origin>,
}

pub(super) fn key_source_follows(token: &str) -> bool {
    !modern::boundary(token)
}

pub(crate) fn is_capture(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::Def { name, params, .. }
        if params.is_empty() && name.starts_with(CAPTURE_PREFIX))
}

fn capture_definitions(captures: Vec<Capture>, origins: &mut Vec<Origin>) -> Vec<Stmt> {
    // Capture sites were visited in source order. Initialize them in that
    // order outside the curried closure, even for unused branches.
    captures
        .into_iter()
        .map(|capture| {
            origins.extend(capture.origins);
            Stmt::Def {
                name: capture.name,
                params: Vec::new(),
                param_types: Vec::new(),
                result_type: None,
                body: capture.body,
                start: capture.start,
            }
        })
        .collect()
}

fn input_name(index: usize) -> String {
    if index == 0 {
        INPUT.into()
    } else {
        format!("{INPUT}:{index}")
    }
}

fn input(index: usize, origins: &mut Vec<Origin>, span: Option<Range<usize>>) -> Expr {
    originated(Expr::Name(input_name(index)), span, origins)
}

fn apply(f: Expr, arguments: Vec<Expr>, origins: &mut Vec<Origin>) -> Expr {
    if arguments.len() == 1 {
        Expr::Call("@".into(), vec![f, arguments.into_iter().next().unwrap()])
    } else {
        let args = originated(Expr::Tuple(arguments), None, origins);
        Expr::Call("@@".into(), vec![f, args])
    }
}

fn modifier(
    op: combinators::Combinator,
    count: Option<Box<Tacit>>,
    callback: Tacit,
    cx: Context,
    span: &Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    let mark = origins.len();
    let mut operands = Vec::with_capacity(1 + usize::from(count.is_some()));
    if let Some(count) = count {
        operands.push(branch(*count, cx, origins));
    }
    let callback_context = Context {
        arity: op.modifier_callback_arity().expect("tacit modifier"),
        ..cx
    };
    operands.push(function(callback, callback_context, origins, true));
    let detached = origins.split_off(mark);
    combinators::construct(op, operands, detached, span.clone(), origins)
}

fn branch(tacit: Tacit, cx: Context, origins: &mut Vec<Origin>) -> Expr {
    let Tacit { kind, span } = tacit;
    let body = match kind {
        Kind::Input(index) => return input(index, origins, Some(span)),
        Kind::Constant(value) => value,
        Kind::Embedded(expr, detached) => {
            origins.extend(detached);
            expr
        }
        Kind::Direct(name, mut operands) if structural::path(&name) => {
            let arg = branch(operands.pop().expect("path input"), cx, origins);
            structural::project(&name, arg, span.clone(), origins)
        }
        Kind::Direct(name, operands)
            if ApplicationForm::counted(&name).is_some_and(|(form, _)| form.is_mapping()) =>
        {
            let (form, _) = ApplicationForm::counted(&name).expect("counted mapping");
            let tuple_span = operands
                .get(1)
                .zip(operands.last())
                .map(|(first, last)| first.span.start..last.span.end);
            let mark = origins.len();
            let mut operands = operands
                .into_iter()
                .map(|term| branch(term, cx, origins))
                .collect();
            match form {
                ApplicationForm::Direct | ApplicationForm::Aligned | ApplicationForm::Cartesian => {
                    super::lower_counted_tuple_at(form, &mut operands, tuple_span, origins)
                }
                ApplicationForm::Applicative => {
                    let detached = origins.split_off(mark);
                    super::lower_applicative_lift(operands, detached, span.clone(), origins)
                }
                _ => unreachable!("not a counted mapping"),
            }
        }
        Kind::Direct(name, operands) if ApplicationForm::counted(&name).is_some() => {
            let width = ApplicationForm::counted(&name)
                .and_then(|(_, width)| width)
                .expect("checked combinator width");
            let mark = origins.len();
            let args = operands
                .into_iter()
                .map(|t| branch(t, cx, origins))
                .collect();
            let detached = origins.split_off(mark);
            let constructed =
                combinators::counted_construct(&name, width, args, detached, span.clone(), origins);
            let constructed = originated(constructed, Some(span.clone()), origins);
            let arg = input(0, origins, None);
            apply(constructed, vec![arg], origins)
        }
        Kind::Permuted(order, callback) => {
            let mark = origins.len();
            let callback = function(
                *callback,
                Context {
                    arity: order.len(),
                    ..cx
                },
                origins,
                true,
            );
            let detached = origins.split_off(mark);
            let constructed =
                combinators::permuted_construct(&order, callback, detached, span.clone(), origins);
            let constructed = originated(constructed, Some(span.clone()), origins);
            let args = (0..order.len()).map(|i| input(i, origins, None)).collect();
            apply(constructed, args, origins)
        }
        Kind::Direct(name, operands) => Expr::Call(
            name,
            operands
                .into_iter()
                .map(|term| branch(term, cx, origins))
                .collect(),
        ),
        Kind::FunctionArg(term, arity) => {
            return function(*term, Context { arity, ..cx }, origins, true);
        }
        Kind::Conditional(test, yes, no) => {
            let test = branch(*test, cx, origins);
            let yes = branch(*yes, cx, origins);
            let no = branch(*no, cx, origins);
            Expr::Cases(vec![(test, yes)], Box::new(no))
        }
        Kind::Capture(name) => return originated(Expr::Name(name), Some(span), origins),
        Kind::Compose(g, h) => {
            let g = function(*g, cx.function(), origins, true);
            let h = branch(*h, cx, origins);
            apply(g, vec![h], origins)
        }
        Kind::BindCompose(g, h) => {
            // The continuation is a unary function, not an eagerly evaluated
            // branch. The final branch receives the normal input bundle.
            let g = function(*g, cx.function(), origins, true);
            let h = branch(*h, cx, origins);
            Expr::Call("@>>".into(), vec![g, h])
        }
        Kind::EditBundle(spelling, operands) => {
            let mark = origins.len();
            let edits = operands
                .into_iter()
                .map(|edit| branch(edit, cx, origins))
                .collect();
            let detached = origins.split_off(mark);
            structural::lower_bundle(&spelling, edits, detached, span.clone(), origins)
        }
        Kind::JoinProjection(join, callback, children, projection_span) => {
            let joined = branch(*join, cx, origins);
            super::keys::lower_join_projection(joined, callback, children, projection_span, origins)
        }
        Kind::SameKeyJoin(name, key, left, right) => {
            let key_start = origins.len();
            let key = function(*key, cx.function(), origins, true);
            let operand_mark = origins.len();
            let left = branch(*left, cx, origins);
            let right = branch(*right, cx, origins);
            structural::same_key_join(
                &name,
                key,
                [left, right],
                span.start,
                key_start..operand_mark,
                origins,
            )
        }
        Kind::Chain(mut terms) => {
            // Parse storage stays flat. Emit postorder in the same order as
            // nested applications: all function terms, the final branch,
            // then the applications from right to left.
            let last = terms.pop().expect("nonempty checked composition");
            let end = last.span.end;
            let stages: Vec<_> = terms
                .into_iter()
                .map(|term| {
                    let at = term.span.start;
                    (function(term, cx.function(), origins, true), at)
                })
                .collect();
            let mut result = branch(last, cx, origins);
            let count = stages.len();
            for (i, (stage, start)) in stages.into_iter().rev().enumerate() {
                let range = if i + 1 == count {
                    span.clone()
                } else {
                    start..end
                };
                let expression = apply(stage, vec![result], origins);
                result = originated(expression, Some(range), origins);
            }
            return result;
        }
        Kind::Pair(terms) => Expr::Tuple(
            terms
                .into_iter()
                .map(|term| branch(term, cx, origins))
                .collect(),
        ),
        Kind::Sequence(terms) => Expr::Array(
            terms
                .into_iter()
                .map(|term| branch(term, cx, origins))
                .collect(),
        ),
        Kind::Dense(shape, terms) => {
            let mark = origins.len();
            let elements = terms
                .into_iter()
                .map(|term| branch(term, cx, origins))
                .collect();
            let detached = origins.split_off(mark);
            super::dense_literals::lower(shape, elements, detached, origins)
        }
        Kind::Record(fields) => Expr::Record(
            fields
                .into_iter()
                .map(|(name, value)| (name, branch(value, cx, origins)))
                .collect(),
        ),
        Kind::Product(f, g) => {
            let mark = origins.len();
            let f = function(*f, cx.function(), origins, true);
            let g = function(*g, cx.function(), origins, true);
            let operand_origins = origins.split_off(mark);
            let product = combinators::construct(
                combinators::Combinator::Product,
                vec![f, g],
                operand_origins,
                span.clone(),
                origins,
            );
            let product = originated(product, Some(span.clone()), origins);
            let input = input(0, origins, None);
            apply(product, vec![input], origins)
        }
        Kind::Modifier(op, count, callback) => {
            let modified = modifier(op, count, *callback, cx, &span, origins);
            let modified = originated(modified, Some(span.clone()), origins);
            let args = (0..op.invocation_arity())
                .map(|index| input(index, origins, None))
                .collect();
            apply(modified, args, origins)
        }
        Kind::Fork(f, branches) => {
            let f = function(*f, cx.function(), origins, true);
            let args = branches
                .into_iter()
                .map(|g| branch(g, cx, origins))
                .collect();
            apply(f, args, origins)
        }
        Kind::Hook(f, h) => {
            let f = function(*f, cx.function(), origins, true);
            let x = input(0, origins, None);
            let h = branch(*h, cx, origins);
            apply(f, vec![x, h], origins)
        }
        Kind::Reference(_) | Kind::Value(_) | Kind::Nested(..) => {
            let f = match kind {
                Kind::Reference(name) if structural::path(&name) => {
                    structural::reference(&name, span.clone(), origins)
                }
                Kind::Reference(name) => Expr::Ref(name),
                Kind::Value(name) => Expr::Name(name),
                Kind::Nested(expr, detached) => {
                    origins.extend(detached);
                    expr
                }
                _ => unreachable!(),
            };
            let f = originated(f, Some(span.clone()), origins);
            let args = (0..cx.arity)
                .map(|index| input(index, origins, None))
                .collect();
            apply(f, args, origins)
        }
    };
    originated(body, Some(span), origins)
}

// A function-position atom denotes the function rather than consuming the
// outer arguments. The legacy value-atom eta expansion is intentionally
// retained for old unary forms.
fn function(tacit: Tacit, cx: Context, origins: &mut Vec<Origin>, record_root: bool) -> Expr {
    let Tacit { kind, span } = tacit;
    let expr = match kind {
        Kind::Reference(name) if structural::path(&name) => {
            structural::reference(&name, span.clone(), origins)
        }
        Kind::Reference(name) => Expr::Ref(name),
        Kind::Value(name) if cx.extended => Expr::Name(name),
        Kind::Capture(name) => Expr::Name(name),
        Kind::Permuted(order, callback) => {
            let mark = origins.len();
            let callback = function(
                *callback,
                Context {
                    arity: order.len(),
                    ..cx
                },
                origins,
                true,
            );
            let detached = origins.split_off(mark);
            combinators::permuted_construct(&order, callback, detached, span.clone(), origins)
        }
        Kind::Modifier(op, count, callback) => modifier(op, count, *callback, cx, &span, origins),
        Kind::FunctionArg(term, arity) => function(*term, Context { arity, ..cx }, origins, false),
        Kind::Nested(expr, detached) => {
            origins.extend(detached);
            expr
        }
        _ => closure(
            Tacit {
                kind,
                span: span.clone(),
            },
            cx,
            origins,
        ),
    };
    if record_root {
        originated(expr, Some(span), origins)
    } else {
        expr
    }
}

fn closure(tacit: Tacit, cx: Context, origins: &mut Vec<Origin>) -> Expr {
    Expr::Lambda(
        (0..cx.arity).map(input_name).collect(),
        Box::new(branch(tacit, cx, origins)),
    )
}

pub(super) fn identity(span: Range<usize>, origins: &mut Vec<Origin>) -> Expr {
    function(
        Tacit {
            kind: Kind::Input(0),
            span,
        },
        Context::LEGACY,
        origins,
        false,
    )
}

pub(super) fn checked_number(token: &Token) -> Option<usize> {
    token
        .text
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| token.text.parse::<usize>().ok())
        .flatten()
}

impl Parser {
    pub(super) fn inline_tacit(&mut self) -> PResult<Expr> {
        let tacit = self.tacit(0, Context::LEGACY, &mut Vec::new())?;
        Ok(function(tacit, Context::LEGACY, &mut self.origins, false))
    }

    pub(super) fn tacit_block(&mut self, level: usize) -> PResult<Expr> {
        let cx = if self.at(self.pos + 1) == ":" {
            let arity = self.next()?;
            self.expect(":")?;
            Context {
                arity: checked_number(&arity)
                    .filter(|n| (1..=DIRECT_ARITY_LIMIT).contains(n))
                    .ok_or_else(|| {
                        Error::new(
                            arity.start,
                            format!("tacit arity must be an unsuffixed integer from 1 to {DIRECT_ARITY_LIMIT}"),
                        )
                    })?,
                extended: true,
            }
        } else {
            Context::LEGACY
        };
        let mut captures = Vec::new();
        let tacit = self.tacit(level, cx, &mut captures)?;
        if !matches!(self.peek(), "" | "}" | ";" | super::ITEM_BOUNDARY) {
            return self.err("unexpected additional tacit operand; expected `}`");
        }
        self.expect("}")?;
        if !cx.extended {
            return Ok(function(tacit, cx, &mut self.origins, false));
        }

        Ok(self.finish_tacit_closure(tacit, cx, captures))
    }

    fn finish_tacit_closure(&mut self, tacit: Tacit, cx: Context, captures: Vec<Capture>) -> Expr {
        let defs = capture_definitions(captures, &mut self.origins);
        let span = tacit.span.clone();
        let expr = closure(tacit, cx, &mut self.origins);
        if defs.is_empty() {
            expr
        } else {
            let expr = originated(expr, Some(span), &mut self.origins);
            Expr::Block(defs, Some(Box::new(expr)))
        }
    }

    fn tacit(&mut self, level: usize, cx: Context, captures: &mut Vec<Capture>) -> PResult<Tacit> {
        if level >= MAX_DEPTH || self.depth + level >= 256 {
            return self.err("tacit expression depth limit exceeded");
        }
        let token = self.next()?;
        let start = token.start;
        let adjacent = self.offset() == token.end;
        let kind = match token.text.as_str() {
            "." if cx.arity == 1 => Kind::Input(0),
            "." => {
                return Err(Error::new(
                    start,
                    "bare `.` needs a unary tacit input; use `$1` etc.",
                ));
            }
            "(" => {
                let inner = self.tacit(level + 1, cx, captures)?;
                self.expect(")")?;
                inner.kind
            }
            "&" if compact_tacit_prefix(&token, &self.toks[self.pos..]).is_some() => {
                let mark = self.origins.len();
                let width = compact_tacit_prefix(&token, &self.toks[self.pos..])
                    .expect("recognized compact tacit prefix");
                let nested = self.compact_anonymous_tacit(width, level + 1)?;
                Kind::Nested(nested, self.origins.split_off(mark))
            }
            "&{" if cx.extended => {
                self.computational_opener(&token, "& =>")?;
                let mark = self.origins.len();
                let nested = self.tacit_block(level + 1)?;
                Kind::Nested(nested, self.origins.split_off(mark))
            }
            "@." | "@," | "@&" | "@*" | "@?" => {
                self.tacit_operator(&token, level + 1, cx, captures)?
            }
            "@" if cx.extended && adjacent && self.eat("{") => {
                let brace = &self.toks[self.pos - 1];
                self.computational_scope(start, brace.start..brace.end, "=>")?;
                self.tacit_fork(level + 1, cx, captures)?
            }
            "@" if cx.extended && adjacent && self.eat("=") => {
                let mark = self.origins.len();
                let body = self.expr(false)?;
                let name = format!("{CAPTURE_PREFIX}{start}");
                captures.push(Capture {
                    start,
                    name: name.clone(),
                    body,
                    origins: self.origins.split_off(mark),
                });
                Kind::Capture(name)
            }
            "$" if cx.extended => {
                let index = self
                    .toks
                    .get(self.pos)
                    .filter(|tok| tok.start == token.end)
                    .and_then(checked_number)
                    .ok_or_else(|| {
                        Error::new(start, "tacit argument index must be adjacent, e.g. `$1`")
                    })?;
                if !(1..=cx.arity).contains(&index) {
                    return Err(Error::new(
                        start,
                        format!("tacit argument `${index}` is outside arity {}", cx.arity),
                    ));
                }
                self.pos += 1;
                Kind::Input(index - 1)
            }
            "!" => {
                return Err(Error::new(
                    start,
                    "effect execution is not a tacit function",
                ))
            }
            "$" => {
                return Err(Error::new(
                    start,
                    "pipeline placeholder is not tacit identity",
                ))
            }
            "&" => {
                return Err(Error::new(
                    start,
                    "use a bare callable or `.` inside a tacit block",
                ))
            }
            atom => match self.expression_binding(&token)? {
                Some(Binding::Callable(n, _) | Binding::Constructor(n)) if n > 0 => {
                    Kind::Reference(self.canonical(atom))
                }
                Some(Binding::Value) => Kind::Value(self.canonical(atom)),
                _ => {
                    return Err(Error::new(
                        start,
                        format!("expected tacit callable or `.`, found `{atom}`"),
                    ))
                }
            },
        };
        Ok(Tacit {
            kind,
            span: start..self.toks[self.pos - 1].end,
        })
    }

    fn tacit_operator(
        &mut self,
        token: &Token,
        level: usize,
        cx: Context,
        captures: &mut Vec<Capture>,
    ) -> PResult<Kind> {
        self.admit_tacit_hook(token)?;
        let operator = token.text.as_str();
        let description = match operator {
            "@." => "composition requires two function operands",
            "@," => "pairing requires two function operands",
            "@&" if cx.arity != 1 => {
                return Err(Error::new(
                    token.start,
                    "tacit product `@&` requires one pair input",
                ));
            }
            "@&" => "product requires two function operands",
            "@*" => "fork requires three function operands",
            _ if cx.arity != 1 => {
                return Err(Error::new(
                    token.start,
                    "tacit hook `@?` requires unary input",
                ));
            }
            _ => "hook requires two function operands",
        };
        let mut operand = |parser: &mut Self, cx| {
            if matches!(parser.peek(), "" | "}" | ")" | ";" | super::ITEM_BOUNDARY) {
                return Err(Error::new(token.start, description));
            }
            parser.tacit(level, cx, captures)
        };
        let first = operand(self, if operator == "@," { cx } else { cx.function() })?;
        let second = operand(self, if operator == "@&" { cx.function() } else { cx })?;
        let arity = crate::builtins::syntax_form(operator)
            .and_then(|form| form.arity)
            .expect("fixed-arity tacit syntax");
        let third = if arity == 3 {
            Some(operand(self, cx)?)
        } else {
            None
        };
        if let Some(layout) = &mut self.formatting_applications {
            let operands: Vec<_> = [&first, &second]
                .into_iter()
                .chain(third.iter())
                .map(|t| t.span.clone())
                .collect();
            layout.push(FormattingApplication {
                span: token.start..operands.last().unwrap().end,
                operator: token.start..token.end,
                operands,
                tacit: true,
            });
        }
        let first = Box::new(first);
        Ok(match (operator, third) {
            ("@*", Some(third)) => Kind::Fork(first, vec![second, third]),
            ("@.", None) => Kind::Compose(first, Box::new(second)),
            ("@,", None) => Kind::Pair(vec![*first, second]),
            ("@&", None) => Kind::Product(first, Box::new(second)),
            ("@?", None) => Kind::Hook(first, Box::new(second)),
            _ => unreachable!("known fixed-arity tacit operator"),
        })
    }

    fn tacit_fork(
        &mut self,
        level: usize,
        cx: Context,
        captures: &mut Vec<Capture>,
    ) -> PResult<Kind> {
        let combiner = self.tacit(level, cx.function(), captures)?;
        self.expect_item_boundary()?;
        let mut branches = Vec::new();
        loop {
            if matches!(self.peek(), "" | "}" | ";" | super::ITEM_BOUNDARY) {
                return self.err("tacit fork requires a branch after its item boundary");
            }
            if branches.len() >= MAX_BRANCHES {
                return self.err(format!(
                    "tacit fork supports at most {MAX_BRANCHES} branches"
                ));
            }
            branches.push(self.tacit(level, cx, captures)?);
            if self.eat("}") {
                break;
            }
            self.expect_item_boundary()?;
        }
        Ok(Kind::Fork(Box::new(combiner), branches))
    }
}
