//! Attached structural syntax lowers to checked projections and lenses.
use super::{originated, Expr, Origin, PResult, Parser, Stmt};
use crate::{
    builtins,
    core::operation::CoreOp,
    lexer::{is_ident, Token},
    Error,
};
use std::ops::Range;

pub(crate) fn update_builtin(spelling: &str) -> Option<&'static builtins::Builtin> {
    let op = match spelling {
        ".=" => CoreOp::RecSet,
        ".@" => CoreOp::RecOver,
        _ => return None,
    };
    builtins::for_operation(op)
}

const MAX_PATH: usize = 24;

pub(super) fn selector(text: &str) -> bool {
    text.strip_prefix('.').is_some_and(|rest| {
        rest.split('.').all(|part| {
            is_ident(part) || (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
    })
}

pub(super) fn optional_path(text: &str) -> bool {
    let Some((before, after)) = text.rsplit_once("?.") else {
        return false;
    };
    !after.is_empty()
        && !after.contains('?')
        && selector(&before.replace("?.", "."))
        && selector(&format!(".{after}"))
}

pub(super) fn path(text: &str) -> bool {
    (selector(text) && text[1..].contains('.')) || optional_path(text)
}

pub(super) fn segments(text: &str) -> usize {
    text.bytes().filter(|&byte| byte == b'.').count()
}

pub(super) fn check_path(text: &str, span: Range<usize>) -> PResult<()> {
    if segments(text) > MAX_PATH {
        return Err(Error::new(
            span.start,
            "attached projection path exceeds the segment limit",
        )
        .with_excerpt(span.end));
    }
    Ok(())
}

// Input origin already emitted. Return the last projection without its root
// origin, which belongs to the enclosing authored expression.
pub(super) fn project(
    text: &str,
    mut input: Expr,
    span: Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    if let Some(marker) = text.find("?.") {
        let prefix = &text[..marker];
        let suffix = &text[marker + 1..];
        let projected = project(prefix, input, span.clone(), origins);
        let projected = originated(projected, Some(span.clone()), origins);
        let at = span.start + marker;
        let selected_name = format!("\0optional-projection-selected-{at}");
        let argument_name = format!("\0optional-projection-payload-{at}");
        let reference = originated(Expr::Name(argument_name.clone()), None, origins);
        let suffix_span = at + 1..span.end;
        let body = project(suffix, reference, suffix_span, origins);
        let body = originated(body, Some(span.clone()), origins);
        let callback = originated(
            Expr::Lambda(vec![argument_name], Box::new(body)),
            Some(span.clone()),
            origins,
        );
        let selected = originated(Expr::Name(selected_name.clone()), None, origins);
        let value = originated(
            Expr::Call(
                if optional_path(suffix) {
                    "opt.bind"
                } else {
                    "opt.map"
                }
                .into(),
                vec![callback, selected],
            ),
            Some(span.clone()),
            origins,
        );
        return Expr::Block(
            vec![Stmt::Def {
                name: selected_name,
                params: Vec::new(),
                param_types: Vec::new(),
                result_type: None,
                body: projected,
                start: at,
            }],
            Some(Box::new(value)),
        );
    }
    let mut fields = text[1..].split('.').peekable();
    while let Some(field) = fields.next() {
        input = Expr::Call(format!(".{field}"), vec![input]);
        if fields.peek().is_some() {
            origins.push(Origin::new(&input, Some(span.clone())));
        }
    }
    input
}

pub(super) fn reference(text: &str, span: Range<usize>, origins: &mut Vec<Origin>) -> Expr {
    let name = "\0projection-path-input".to_owned();
    let input = originated(Expr::Name(name.clone()), None, origins);
    let body = project(text, input, span.clone(), origins);
    let body = originated(body, Some(span), origins);
    Expr::Lambda(vec![name], Box::new(body))
}

pub(super) fn lens(token: &Token, origins: &mut Vec<Origin>) -> PResult<Expr> {
    let span = token.start..token.end;
    check_path(&token.text, span.clone())?;
    let Some(fields) = token
        .text
        .strip_prefix('.')
        .filter(|s| s.split('.').all(is_ident))
    else {
        return Err(Error::new(
            token.start,
            "structural update requires an attached named field path",
        )
        .with_excerpt(token.end));
    };
    let mut result = None;
    for field in fields.split('.') {
        let select = originated(Expr::Ref(format!(".{field}")), Some(span.clone()), origins);
        let step = originated(
            Expr::Call("rec.path".into(), vec![select]),
            Some(span.clone()),
            origins,
        );
        result = Some(if let Some(previous) = result {
            originated(
                Expr::Call("rec.then".into(), vec![previous, step]),
                Some(span.clone()),
                origins,
            )
        } else {
            step
        });
    }
    Ok(result.expect("nonempty field path"))
}

// Accept only a complete selector list. Existing adjacent identity/sequence
// expressions that are not selector lists keep their tokenization.
pub(crate) fn projection_bundle_close(tokens: &[Token], dot: usize) -> Option<usize> {
    let (head, open) = (tokens.get(dot)?, tokens.get(dot + 1)?);
    if head.text != "." || open.text != "[" || head.end != open.start {
        return None;
    }
    let mut at = dot + 2;
    let named = tokens.get(at + 1).is_some_and(|t| t.text == ":=");
    let mut count = 0;
    loop {
        if named {
            if !is_ident(&tokens.get(at)?.text) || tokens.get(at + 1)?.text != ":=" {
                return None;
            }
            at += 2;
        }
        if !selector(&tokens.get(at)?.text) {
            return None;
        }
        at += 1;
        count += 1;
        match tokens.get(at)?.text.as_str() {
            "]" if named || count > 1 => return Some(at),
            "," => {
                at += 1;
                if tokens.get(at)?.text == "]" && (named || count > 1) {
                    return Some(at);
                }
            }
            _ if !named && selector(&tokens.get(at)?.text) => {}
            _ => return None,
        }
    }
}

impl Parser {
    pub(super) fn projection_bundle_reference(
        &mut self,
        dot: usize,
        close: usize,
    ) -> PResult<Expr> {
        let span = self.toks[dot].start..self.toks[close].end;
        let root = format!("\0projection-bundle:{}", span.start);
        self.pos = dot + 2;
        let mut fields = Vec::new();
        let mut items = Vec::new();
        let named = self.at(self.pos + 1) == ":=";
        while self.pos < close {
            if fields.len() + items.len() >= MAX_PATH {
                return self.err("projection bundle exceeds the field limit");
            }
            let label = if named {
                let label = self.ident()?;
                self.expect(":=")?;
                if fields.iter().any(|(other, _)| other == &label) {
                    return self.err(format!("duplicate projection bundle label `{label}`"));
                }
                Some(label)
            } else {
                None
            };
            let select = self.next()?;
            let at = select.start..select.end;
            check_path(&select.text, at.clone())?;
            if self.depth + segments(&select.text) + 3 >= 256 {
                return self.err("expression depth limit exceeded");
            }
            let input = originated(Expr::Name(root.clone()), None, &mut self.origins);
            let projected = project(&select.text, input, at.clone(), &mut self.origins);
            let projected = originated(projected, Some(at), &mut self.origins);
            if let Some(label) = label {
                fields.push((label, projected));
            } else {
                items.push(projected);
            }
            self.eat(",");
        }
        self.expect("]")?;
        let body = if named {
            Expr::Record(fields)
        } else {
            Expr::Tuple(items)
        };
        let body = originated(body, Some(span), &mut self.origins);
        Ok(Expr::Lambda(vec![root], Box::new(body)))
    }

    pub(super) fn projection_bundle_end(&self, dot: usize) -> Option<usize> {
        self.uses_current_morphology()
            .then(|| projection_bundle_close(&self.toks, dot))
            .flatten()
    }
}

const SAME_KEY_BINDING: &str = "\0same-key:";

pub(crate) fn is_same_key_scope(definitions: &[Stmt]) -> bool {
    matches!(definitions, [Stmt::Def { name, params, .. }]
        if params.is_empty() && (name.starts_with(SAME_KEY_BINDING) || name.starts_with("\0optional-projection-selected-")))
}

// A static selector or selector-product can be checked separately against
// two nominal row layouts. It has no captures and executes no user code
// when reified. Computed callbacks use one ordinary eager binding instead.
fn projection_expression(expr: &Expr, input: Option<&str>) -> bool {
    match expr {
        Expr::Name(name) => input == Some(name),
        Expr::Ref(name) => selector(name),
        Expr::Call(name, args) if name == "@" => {
            matches!(args.as_slice(), [f, x]
                if projection_expression(f, None) && projection_expression(x, input))
        }
        Expr::Call(name, args) if selector(name) => {
            matches!(args.as_slice(), [x] if projection_expression(x, input))
        }
        Expr::Tuple(fields) if fields.len() > 1 => {
            input.is_some() && fields.iter().all(|x| projection_expression(x, input))
        }
        Expr::Lambda(params, body) => {
            matches!(params.as_slice(), [param] if projection_expression(body, Some(param)))
        }
        _ => false,
    }
}

pub(super) fn same_key_join(
    name: &str,
    key: Expr,
    [left, right]: [Expr; 2],
    at: usize,
    key_marks: Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    let base = name.strip_suffix(':').expect("same-key suffix");
    let operands = origins.split_off(key_marks.end);
    if projection_expression(&key, None) {
        origins.extend_from_within(key_marks);
        origins.extend(operands);
        return Expr::Call(base.into(), vec![key.clone(), key, left, right]);
    }
    let key_name = format!("{SAME_KEY_BINDING}{at}");
    // Emit both generated reads before the detached operand origins in
    // checked AST postorder.
    let first = originated(Expr::Name(key_name.clone()), None, origins);
    let second = originated(Expr::Name(key_name.clone()), None, origins);
    origins.extend(operands);
    let result = originated(
        Expr::Call(base.into(), vec![first, second, left, right]),
        None,
        origins,
    );
    Expr::Block(
        vec![Stmt::Def {
            name: key_name,
            params: Vec::new(),
            param_types: Vec::new(),
            result_type: None,
            body: key,
            start: at,
        }],
        Some(Box::new(result)),
    )
}

impl Parser {
    pub(super) fn ordinary_same_key_join(&mut self, t: &Token, effect: bool) -> PResult<Expr> {
        let key_start = self.origins.len();
        let key = self.callback_operand(effect)?;
        let operand_mark = self.origins.len();
        let left = self.expr(effect)?;
        let right = self.expr(effect)?;
        Ok(same_key_join(
            &t.text,
            key,
            [left, right],
            t.start,
            key_start..operand_mark,
            &mut self.origins,
        ))
    }

    pub(super) fn structural_update(&mut self, token: &Token, effect: bool) -> PResult<Expr> {
        let field = self.next()?;
        if self.depth + segments(&field.text) >= 256 {
            return self.err("expression depth limit exceeded");
        }
        let lens = lens(&field, &mut self.origins)?;
        let builtin = update_builtin(&token.text).expect("registered structural update");
        let value = if builtin.op == Some(CoreOp::RecOver) {
            self.callback_operand(effect)?
        } else {
            self.expr(effect)?
        };
        let root = self.expr(effect)?;
        Ok(Expr::Call(
            builtin.canonical.into(),
            vec![lens, value, root],
        ))
    }
}

pub(super) const MAX_EDITS: usize = 12;

pub(super) fn check_edit_path(fields: &mut Vec<String>, field: &Token) -> PResult<()> {
    let prefix = |a: &str, b: &str| {
        a == b
            || b.strip_prefix(a)
                .is_some_and(|suffix| suffix.starts_with('.'))
    };
    if fields.len() >= MAX_EDITS {
        return Err(Error::new(
            field.start,
            "structural edit bundle exceeds the field limit",
        )
        .with_excerpt(field.end));
    }
    if fields
        .iter()
        .any(|other| prefix(other, &field.text) || prefix(&field.text, other))
    {
        return Err(
            Error::new(field.start, "overlapping paths in structural edit bundle")
                .with_excerpt(field.end),
        );
    }
    fields.push(field.text.clone());
    Ok(())
}

// Construct lenses and edit operands in authored order, then evaluate the
// root exactly once. Applying the generated lambda subsequently performs
// disjoint edits left to right. No source names can capture its parameters.
pub(super) fn lower_bundle(
    operations: &[&'static str],
    edits: Vec<Expr>,
    detached: Vec<Origin>,
    span: Range<usize>,
    origins: &mut Vec<Origin>,
) -> Expr {
    let formals: Vec<_> = (0..edits.len())
        .map(|i| format!("\0edit:{}:{i}", span.start))
        .collect();
    let pair_count = (formals.len() - 1) / 2;
    // Each nested update visits its lens/value first. Emit those child
    // origins outermost-first, followed by the innermost (root) argument.
    let pairs: Vec<_> = formals[..formals.len() - 1]
        .chunks_exact(2)
        .rev()
        .map(|pair| {
            [
                originated(Expr::Name(pair[0].clone()), None, origins),
                originated(Expr::Name(pair[1].clone()), None, origins),
            ]
        })
        .collect();
    let mut root = originated(Expr::Name(formals[pair_count * 2].clone()), None, origins);
    for (name, [lens, value]) in operations.iter().zip(pairs.into_iter().rev()) {
        root = originated(
            Expr::Call((*name).into(), vec![lens, value, root]),
            Some(span.clone()),
            origins,
        );
    }
    let function = originated(Expr::Lambda(formals, Box::new(root)), None, origins);
    origins.extend(detached);
    let args = originated(Expr::Tuple(edits), None, origins);
    Expr::Call("@@".into(), vec![function, args])
}

impl Parser {
    pub(super) fn bundled_path(&mut self) -> PResult<Token> {
        let mut token = self.next()?;
        if !token.text.split('.').all(is_ident) {
            return Err(Error::new(
                token.start,
                "expected a bare named path in structural edit bundle",
            )
            .with_excerpt(token.end));
        }
        token.text.insert(0, '.');
        while let Some(next) = self
            .toks
            .get(self.pos)
            .filter(|next| next.start == token.end && selector(&next.text))
        {
            token.end = next.end;
            token.text.push_str(&next.text);
            self.pos += 1;
            check_path(&token.text, token.start..token.end)?;
        }
        Ok(token)
    }

    pub(super) fn bundle_entry_operator(&mut self, spelling: &str) -> PResult<&'static str> {
        if self.uses_current_morphology() && spelling == ".={" && self.eat("=>") {
            Ok(".@")
        } else {
            self.expect(":=")?;
            Ok(if spelling == ".@{" { ".@" } else { ".=" })
        }
    }

    pub(super) fn structural_update_bundle(
        &mut self,
        token: &Token,
        effect: bool,
    ) -> PResult<Expr> {
        let mut fields = Vec::new();
        let mut edits = Vec::new();
        let mut operations = Vec::new();
        let mark = self.origins.len();
        while !self.eat("}") {
            let field = self.bundled_path()?;
            check_edit_path(&mut fields, &field)?;
            if self.depth + segments(&field.text) + MAX_EDITS + 3 >= 256 {
                return self.err("expression depth limit exceeded");
            }
            edits.push(lens(&field, &mut self.origins)?);
            let op = self.bundle_entry_operator(&token.text)?;
            operations.push(update_builtin(op).expect("edit operation").canonical);
            edits.push(if op == ".@" {
                self.callback_operand(effect)?
            } else {
                self.expr(effect)?
            });
            self.data_separator()?;
        }
        if fields.is_empty() {
            return self.err("structural edit bundle requires at least one field");
        }
        edits.push(self.expr(effect)?);
        let span = token.start..self.toks[self.pos - 1].end;
        let detached = self.origins.split_off(mark);
        Ok(lower_bundle(
            &operations,
            edits,
            detached,
            span,
            &mut self.origins,
        ))
    }
}
