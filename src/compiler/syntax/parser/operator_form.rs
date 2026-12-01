//! Recognition of attached operator forms and their lexical operand contracts.
//! Looking up names is supplied by the caller: arity discovery can suspend on
//! a forward declaration without constructing an expression or consulting types.
use super::{
    axes::AxisQualifier, contractions::Contraction, derivations::Derivative, keys::KeyQualifier,
    Binding, FormattingApplication, Parser,
};
use crate::{lexer::Token, Error};
use std::ops::Range;

pub(super) enum OperatorForm {
    Contraction(Contraction),
    Derivative(Derivative),
    Axis(AxisQualifier, usize),
    Key(KeyQualifier, usize),
}

#[derive(Clone, Copy)]
pub(super) enum OperatorPosition {
    Ordinary,
    Tacit,
    Reference,
}

impl OperatorForm {
    pub(super) fn end(&self) -> usize {
        match self {
            Self::Contraction(form) => form.end,
            Self::Derivative(form) => form.end,
            Self::Axis(_, end) | Self::Key(_, end) => *end,
        }
    }

    pub(super) fn authored_operands(&self) -> Range<usize> {
        match self {
            Self::Contraction(form) => 0..form.arity,
            Self::Derivative(form) => 0..form.source_arity(),
            Self::Axis(form, _) => 1..form.builtin.arity,
            Self::Key(form, _) => 0..form.width(),
        }
    }

    pub(super) fn callback_arity(&self, operand: usize) -> Option<usize> {
        match self {
            Self::Axis(form, _) => form.builtin.tacit_operands().callback_arity(operand),
            _ => None,
        }
    }

    // Preserve the existing arity evidence of explicit derived forms.
    pub(super) fn bare_arity(&self) -> Option<usize> {
        match self {
            Self::Contraction(form) => Some(form.arity),
            Self::Derivative(form) => form.lift_arity(),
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
    if second == "["
        && (super::axes::qualifier_head(first) || super::keys::key_qualifier_head(first))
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
