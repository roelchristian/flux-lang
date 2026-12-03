//! Recognition of attached operator forms and their lexical operand contracts.
//! Looking up names is supplied by the caller: arity discovery can suspend on
//! a forward declaration without constructing an expression or consulting types.
use super::{
    axes::AxisQualifier, contractions::Contraction, derivations::Derivative, keys::KeyQualifier,
    products::ProductForm, Binding, FormattingApplication, Parser,
};
use crate::{builtins::Builtin, lexer::Token, Error};
use std::ops::Range;

pub(super) enum OperatorForm {
    Contraction(Contraction),
    Derivative(Derivative),
    Axis(AxisQualifier, usize),
    Key(KeyQualifier, usize),
    Product(ProductForm),
}

#[derive(Clone, Copy)]
pub(super) enum OperatorPosition {
    Ordinary,
    Tacit,
    Reference,
}

#[derive(Clone, Copy, Default)]
pub(super) struct OperandLayout {
    first: usize,
    end: usize,
    roles: Option<&'static Builtin>,
    wide_callback: Option<usize>,
}

impl OperandLayout {
    pub(super) fn authored(self) -> Range<usize> {
        self.first..self.end
    }

    pub(super) fn callback(self, operand: usize) -> Option<usize> {
        if let Some(width) = self.wide_callback {
            return (operand == 1).then_some(width);
        }
        self.roles
            .and_then(|builtin| builtin.tacit_operands().callback_arity(operand))
    }

    pub(super) fn implicit_unary_source(self, operand: usize) -> bool {
        operand + 1 == self.end
            && self
                .roles
                .is_some_and(|builtin| builtin.tacit_operands().implicit_unary_source)
    }
}

impl OperatorForm {
    pub(super) fn end(&self) -> usize {
        match self {
            Self::Contraction(form) => form.end,
            Self::Derivative(form) => form.end,
            Self::Product(form) => form.end,
            Self::Axis(_, end) | Self::Key(_, end) => *end,
        }
    }

    pub(super) fn layout(&self) -> OperandLayout {
        fn data(end: usize) -> OperandLayout {
            OperandLayout {
                end,
                ..Default::default()
            }
        }
        match self {
            Self::Contraction(form) => data(form.arity),
            Self::Derivative(form) => data(form.source_arity()),
            Self::Product(form) => data(form.width),
            Self::Axis(form, _) => OperandLayout {
                first: 1,
                end: form
                    .wide_rank()
                    .map_or(form.builtin.arity, |width| width + 2),
                roles: Some(form.builtin),
                wide_callback: form.wide_rank(),
            },
            Self::Key(form, _) => data(form.width()),
        }
    }

    // A bare derivative supplies the same fixed evidence as a lexical
    // callable alias. A keyed non-join has an implicit unary source.
    pub(super) fn bare_arity(&self) -> Option<usize> {
        match self {
            Self::Contraction(form) => Some(form.arity),
            Self::Derivative(form) => Some(form.source_arity()),
            Self::Product(form) => Some(form.width),
            Self::Key(form, _) if !form.join() => Some(1),
            _ => None,
        }
    }

    pub(super) fn consumes_tacit_operands(&self, root: bool) -> bool {
        root || matches!(self, Self::Axis(..) | Self::Key(..))
    }
}

/// Preserve the lexical attachment of supported operator components
/// without trying to infer a callable or parse a standalone token group.
pub(crate) fn attached_operator_edge(tokens: &[Token], i: usize, canonical: bool) -> bool {
    let Some(left) = i.checked_sub(1).and_then(|j| tokens.get(j)) else {
        return false;
    };
    let Some(right) = tokens.get(i) else {
        return false;
    };
    let (first, second) = (left.text.as_str(), right.text.as_str());
    if canonical && super::structural::projection_bundle_close(tokens, i - 1).is_some() {
        return true;
    }
    if first == "]" && second == "{" && canonical {
        // Preserve authored relational record attachments, without manufacturing one
        // when the input separates the brace from its qualifier.
        let floor = i.saturating_sub(2 * super::DIRECT_ARITY_LIMIT + 2);
        if let Some(head) = (floor..i - 1).rev().find(|&at| tokens[at].text == "[") {
            if head > 0
                && matches!(tokens[head - 1].text.as_str(), "*=" | "*?" | "=:/")
                && tokens[head - 1].end == tokens[head].start
                && tokens[head + 1..i - 1]
                    .iter()
                    .all(|t| t.text == "," || super::structural::selector(&t.text))
            {
                return true;
            }
        }
    }
    if canonical
        && (crate::lexer::compact_pipeline_edge(left, right)
            || first == ".:" && second == "#["
            || first == "!" && second == "^" && left.end == right.start)
    {
        return true;
    }
    if second == "["
        && (crate::core::morphology::bracket_head(first) || (canonical && first == "@~"))
    {
        return true;
    }
    canonical
        && ((super::derivations::derivation_pair(first, second)
            && super::derivations::lift_boundary(right, tokens.get(i + 1)))
            || (second == "["
                && first != "@"
                && i >= 2
                && super::derivations::derivation_pair(&tokens[i - 2].text, first)
                && tokens[i - 2].end == left.start)
            || super::derivations::application_edge(tokens, i)
            || super::contractions::contraction_edge(tokens, i))
}

impl Parser {
    pub(super) fn record_operator_application(
        &mut self,
        operator: Range<usize>,
        operands: impl IntoIterator<Item = Range<usize>>,
        tacit: bool,
    ) {
        if let Some(layout) = &mut self.formatting_applications {
            let operands: Vec<_> = operands.into_iter().collect();
            if let Some(last) = operands.last() {
                layout.push(FormattingApplication {
                    span: operator.start..last.end,
                    operator,
                    operands,
                    tacit,
                });
            }
        }
    }

    pub(super) fn resolved_operator_form(
        &self,
        start: usize,
        position: OperatorPosition,
    ) -> Result<Option<OperatorForm>, Error> {
        self.operator_form_with(start, position, |i| self.expression_binding(&self.toks[i]))
    }

    pub(super) fn operator_form_with<E: From<Error>>(
        &self,
        start: usize,
        position: OperatorPosition,
        mut lookup: impl FnMut(usize) -> Result<Option<Binding>, E>,
    ) -> Result<Option<OperatorForm>, E> {
        if self.uses_current_morphology() {
            if let Some((operation, width)) =
                crate::core::comprehensio::product_form(self.at(start))
            {
                let token = &self.toks[start];
                let span = token.start..token.end;
                let width = width.ok_or_else(|| {
                    Error::new(
                        token.start,
                        "counted sequence product needs an unsuffixed width from 2 to 64",
                    )
                    .with_excerpt(token.end)
                })?;
                return Ok(Some(OperatorForm::Product(ProductForm {
                    operation,
                    width,
                    span,
                    end: start + 1,
                })));
            }
        }
        if let Some(lex) = self.contraction_skeleton(start) {
            if let Some(form) =
                self.contraction_at(lex, lookup(lex.reduction)?, lookup(lex.mapping)?)?
            {
                return Ok(Some(OperatorForm::Contraction(form)));
            }
        }
        if self.derivative_candidate(start) {
            if let Some(form) = self.derivative_at(start, lookup(start)?)? {
                return Ok(Some(OperatorForm::Derivative(form)));
            }
        }
        if matches!(position, OperatorPosition::Reference) {
            return Ok(None);
        }
        if let Some((form, end)) = self.axis_qualifier_at(start)? {
            return Ok(Some(OperatorForm::Axis(form, end)));
        }
        let key = if matches!(position, OperatorPosition::Tacit) {
            self.tacit_key_qualifier_at(start)?
        } else {
            self.key_qualifier_at(start)?
        };
        Ok(key.map(|(form, end)| OperatorForm::Key(form, end)))
    }
}
