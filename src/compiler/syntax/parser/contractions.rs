//! Fused spelling for ordered map-then-reduce and paired-axis contractions.
use super::{originated, structural, Binding, Expr, Origin, PResult, Parser};
use crate::{
    lexer::{is_ident, Token},
    Error,
};
use std::ops::Range;

const CONTRACT: &str = "\0contractio.contract";
const LEFT: &str = "\0contractio.left";
const RIGHT: &str = "\0contractio.right";
const PAIR: &str = "\0contractio.pair";
const MAP: &str = "\0contractio.map";

fn named(name: &str) -> bool {
    name.split_once('.')
        .map_or_else(|| is_ident(name), |(a, b)| is_ident(a) && is_ident(b))
}

fn mapper(name: &str) -> bool {
    // `*/.1 VALUE` is an admitted older spelling of product after a
    // positional projection. Require an explicitly parenthesized section
    // when a contraction mapper starts with a numerical selector.
    let named_projection =
        structural::selector(name) && !name.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
    named(name) || named_projection || matches!(name, "(" | "+" | "-" | "*" | "/" | "//" | "%")
}

pub(crate) fn contraction_edge(tokens: &[Token], i: usize) -> bool {
    let (Some(left), Some(right)) = (i.checked_sub(1).and_then(|j| tokens.get(j)), tokens.get(i))
    else {
        return false;
    };
    if mapper(&right.text) {
        if matches!(left.text.as_str(), "+/" | "*/") {
            return true;
        }
        if left.text == "/" && i >= 2 {
            let head = &tokens[i - 2];
            if named(&head.text) && head.end == left.start {
                return true;
            }
        }
    }
    if right.text != "[" {
        return false;
    }
    // Axis brackets follow a compact mapper and should not be moved onto
    // it or separated during formatting.
    let Some(lead) = i.checked_sub(2).and_then(|j| tokens.get(j)) else {
        return false;
    };
    if lead.end != left.start {
        return false;
    }
    (mapper(&left.text) && matches!(lead.text.as_str(), "+/" | "*/"))
        || (mapper(&left.text)
            && lead.text == "/"
            && i >= 3
            && named(&tokens[i - 3].text)
            && tokens[i - 3].end == lead.start)
}

#[derive(Clone, Copy)]
pub(super) struct Skeleton {
    pub(super) reduction: usize,
    pub(super) mapping: usize,
}

pub(super) struct Contraction {
    pub(super) end: usize,
    pub(super) lex: Skeleton,
    pub(super) arity: usize,
    pub(super) span: Range<usize>,
    axes: Option<[usize; 2]>,
}

fn call(op: &str, args: Vec<Expr>, span: &Range<usize>, origins: &mut Vec<Origin>) -> Expr {
    originated(Expr::Call(op.into(), args), Some(span.clone()), origins)
}

fn value(name: &str, origins: &mut Vec<Origin>) -> Expr {
    originated(Expr::Name(name.into()), None, origins)
}

fn reference(name: &str, span: Range<usize>, origins: &mut Vec<Origin>) -> Expr {
    originated(Expr::Ref(name.into()), Some(span), origins)
}

pub(super) type Located = (Expr, Vec<Origin>);

fn attach((expr, detached): Located, origins: &mut Vec<Origin>) -> Expr {
    origins.extend(detached);
    expr
}

impl Contraction {
    fn lower(
        &self,
        reducer: &str,
        reduce_span: Range<usize>,
        mapping: Located,
        inputs: Vec<Located>,
        origins: &mut Vec<Origin>,
    ) -> Expr {
        if let Some(axes) = self.axes {
            let mut args: Vec<_> = axes
                .into_iter()
                .map(|axis| {
                    let axis = originated(Expr::Num(format!("{axis}n")), None, origins);
                    originated(Expr::Array(vec![axis]), Some(self.span.clone()), origins)
                })
                .collect();
            let op = if reducer == "+/" && matches!(&mapping.0, Expr::Ref(name) if name == "*") {
                "arr.contract"
            } else {
                let reduce_name = match reducer {
                    "+/" => "+",
                    "*/" => "*",
                    other => other,
                };
                args.push(reference(reduce_name, reduce_span, origins));
                args.push(attach(mapping, origins));
                CONTRACT
            };
            args.extend(inputs.into_iter().map(|input| attach(input, origins)));
            return Expr::Call(op.into(), args);
        }
        let intrinsic = matches!(reducer, "+/" | "*/");
        let reduce = (!intrinsic).then(|| reference(reducer, reduce_span, origins));
        let mut inputs = inputs.into_iter();
        let left = inputs.next().expect("contract source");
        let mapped = if let Some(right) = inputs.next() {
            let f = value(MAP, origins);
            let pair = value(PAIR, origins);
            let applied = call("@@", vec![f, pair], &self.span, origins);
            let unpack = originated(
                Expr::Lambda(vec![PAIR.into()], Box::new(applied)),
                None,
                origins,
            );
            // Evaluate the mapper once, before either source operand, and
            // finish the complete checked map before folding.
            let left = attach(left, origins);
            let right = attach(right, origins);
            let zip = call("*.", vec![left, right], &self.span, origins);
            let mapped = call("@:", vec![unpack, zip], &self.span, origins);
            let apply = originated(
                Expr::Lambda(vec![MAP.into()], Box::new(mapped)),
                None,
                origins,
            );
            let mapping = attach(mapping, origins);
            call("@", vec![apply, mapping], &self.span, origins)
        } else {
            let mapping = attach(mapping, origins);
            let left = attach(left, origins);
            call("@:", vec![mapping, left], &self.span, origins)
        };
        if let Some(f) = reduce {
            Expr::Call("@/".into(), vec![f, mapped])
        } else {
            Expr::Call(reducer.into(), vec![mapped])
        }
    }
}

impl Parser {
    pub(super) fn contraction_skeleton(&self, start: usize) -> Option<Skeleton> {
        if !self.uses_current_morphology() {
            return None;
        }
        let head = self.toks.get(start)?;
        let (slash, mapping) = if matches!(head.text.as_str(), "+/" | "*/") {
            (head, start + 1)
        } else if named(&head.text)
            && self.at(start + 1) == "/"
            && head.end == self.toks[start + 1].start
            && !self.arity_header_at(start)
        {
            (&self.toks[start + 1], start + 2)
        } else {
            return None;
        };
        let token = self.toks.get(mapping)?;
        (slash.end == token.start && mapper(&token.text)).then_some(Skeleton {
            reduction: start,
            mapping,
        })
    }

    pub(super) fn contraction_at(
        &self,
        lex: Skeleton,
        reduction: Option<Binding>,
        mapping: Option<Binding>,
    ) -> PResult<Option<Contraction>> {
        let head = &self.toks[lex.reduction];
        let map = &self.toks[lex.mapping];
        let arity = if map.text == "(" || structural::selector(&map.text) {
            1
        } else if let Some(Binding::Callable(arity @ (1 | 2))) = mapping {
            arity
        } else {
            return Ok(None);
        };
        if !matches!(head.text.as_str(), "+/" | "*/")
            && !matches!(reduction, Some(Binding::Callable(2)))
        {
            return Ok(None);
        }
        let after_map = if map.text == "(" {
            self.end_of_group(lex.mapping).ok_or_else(|| {
                Error::new(map.start, "unclosed contraction mapper section").with_excerpt(map.end)
            })? + 1
        } else {
            lex.mapping + 1
        };
        let (axes, end) = if self.at(after_map) == "["
            && self.toks[after_map - 1].end == self.toks[after_map].start
        {
            let open = &self.toks[after_map];
            let close = self.end_of_group(after_map).ok_or_else(|| {
                Error::new(open.start, "unclosed contraction axis qualifier").with_excerpt(open.end)
            })?;
            if arity != 2 || close != after_map + 3 {
                return Err(Error::new(open.start, "contraction axes require a binary mapper and exactly two one-based axis literals")
                    .with_excerpt(self.toks[close].end));
            }
            let axis = |i: usize| {
                let token = &self.toks[i];
                let n = token.text.strip_suffix('n').unwrap_or(&token.text);
                n.parse::<usize>()
                    .ok()
                    .filter(|size| *size > 0 && n.bytes().all(|b| b.is_ascii_digit()))
                    .ok_or_else(|| {
                        Error::new(
                            token.start,
                            "contraction axes are positive natural literals",
                        )
                        .with_excerpt(token.end)
                    })
            };
            (
                Some([axis(after_map + 1)?, axis(after_map + 2)?]),
                close + 1,
            )
        } else {
            (None, after_map)
        };
        Ok(Some(Contraction {
            lex,
            arity,
            axes,
            end,
            span: head.start..self.toks[end - 1].end,
        }))
    }

    pub(super) fn resolved_contraction(&self, start: usize) -> PResult<Option<Contraction>> {
        let Some(lex) = self.contraction_skeleton(start) else {
            return Ok(None);
        };
        self.contraction_at(
            lex,
            self.expression_binding(&self.toks[start])?,
            self.expression_binding(&self.toks[lex.mapping])?,
        )
    }

    pub(super) fn contraction_mapper(&mut self, form: &Contraction) -> PResult<Expr> {
        let token = self.toks[form.lex.mapping].clone();
        self.pos = form.lex.mapping;
        let span = token.start..token.end;
        let result = if token.text == "(" {
            if self.depth >= 256 {
                return self.err("expression depth limit exceeded");
            }
            self.depth += 1;
            let result = self.unary_callback_section();
            self.depth -= 1;
            let expr = result?;
            originated(
                expr,
                Some(token.start..self.toks[self.pos - 1].end),
                &mut self.origins,
            )
        } else if structural::selector(&token.text) {
            structural::check_path(&token.text, span.clone())?;
            let expr = structural::reference(&token.text, span.clone(), &mut self.origins);
            originated(expr, Some(span), &mut self.origins)
        } else {
            reference(&self.canonical(&token.text), span, &mut self.origins)
        };
        self.pos = form.end;
        Ok(result)
    }

    pub(super) fn lower_contraction(
        &mut self,
        form: &Contraction,
        mapping: Located,
        inputs: Vec<Located>,
    ) -> Expr {
        let token = &self.toks[form.lex.reduction];
        form.lower(
            &self.canonical(&token.text),
            token.start..token.end,
            mapping,
            inputs,
            &mut self.origins,
        )
    }

    pub(super) fn contraction_reference(&mut self, form: &Contraction, mapping: Located) -> Expr {
        let params = if form.arity == 1 {
            &([LEFT][..])
        } else {
            &([LEFT, RIGHT][..])
        };
        let inputs = params
            .iter()
            .map(|name| {
                let mark = self.origins.len();
                let input = value(name, &mut self.origins);
                (input, self.origins.split_off(mark))
            })
            .collect();
        let body = self.lower_contraction(form, mapping, inputs);
        let body = originated(body, Some(form.span.clone()), &mut self.origins);
        Expr::Lambda(
            params.iter().map(|name| (*name).into()).collect(),
            Box::new(body),
        )
    }
}
