//! A render hole may acquire its concrete scalar from context or defaulting.
use super::{p, Engine, Env, R};
use crate::{
    core::textus,
    parser::Expr,
    types::{Prim, Type},
};

#[derive(Clone)]
pub(super) struct RenderCheck {
    value: Type,
    precision: bool,
    span: std::ops::Range<usize>,
}

impl Engine<'_> {
    pub(super) fn text_render_call(
        &mut self,
        env: &Env,
        operand: &Expr,
        options: Option<&Expr>,
    ) -> R<Type> {
        let precision = if let Some(options) = options {
            let Expr::Str(specification) = options else {
                return Err(self.err("text format options must be a literal"));
            };
            self.expr(env, options, Some(&p(Prim::S)), false)?;
            textus::parse_options(specification)
                .map_err(|reason| self.err(reason))?
                .precision
                .is_some()
        } else {
            false
        };
        // An authored renderer must be pure even if placed inside an action.
        // This does not forbid the construction of an explicitly suspended
        // subexpression whose value is not itself rendered.
        let value = self.expr(env, operand, None, false)?;
        if value == Type::Never {
            return Ok(Type::Never);
        }
        let span = self
            .resolver
            .span(operand)
            .or_else(|| self.active.clone())
            .unwrap_or(self.start..self.start);
        self.text_render_checks.push(RenderCheck {
            value,
            span,
            precision,
        });
        Ok(p(Prim::S))
    }

    pub(super) fn finish_text_render_checks(&mut self) -> R<()> {
        for check in &self.text_render_checks {
            let actual = self.resolve(&check.value)?;
            let detail = if matches!(actual, Type::Var(_)) {
                Some(
                    "text hole has no concrete scalar type; annotate the expression or format hole"
                        .to_owned(),
                )
            } else if !textus::scalar(&actual) {
                Some(format!(
                    "text hole expects a scalar; found {actual}; handle or convert it explicitly"
                ))
            } else if check.precision && !textus::supports_precision(&actual) {
                Some(format!(
                    "text format precision expects s or r; found {actual}"
                ))
            } else {
                None
            };
            if let Some(detail) = detail {
                let mut error = self.err(detail);
                error.start = check.span.start;
                error.end = check.span.end;
                return Err(error);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{infer::InferError, parser::Stmt};

    fn check_renderer(source: &str) -> Result<(), InferError> {
        // Exercise the exact synthetic call shape independently of the
        // interpolation parser; '#' is a unary stand-in in these fixtures.
        let mut program = crate::parser::parse(source).unwrap();
        let Some(Stmt::Def { body, .. }) = program.defs.last_mut() else {
            panic!("missing renderer fixture body");
        };
        let body = match body {
            Expr::Action(_, Some(tail)) => tail.as_mut(),
            _ => body,
        };
        let Expr::Call(op, _) = body else {
            panic!("expected a call fixture");
        };
        assert_eq!(op, "#");
        *op = textus::RENDER_SCALAR.into();
        let names = crate::resolve::resolve(&program).unwrap();
        crate::infer::infer(&program, &names).map(|_| ())
    }

    #[test]
    fn rendering_requires_concrete_context_and_disallows_effects() {
        check_renderer("x := # (+ 1 2)").unwrap();
        check_renderer("show(x:s):s := # x").unwrap();
        assert!(check_renderer("x := # (?1 3)")
            .unwrap_err()
            .message
            .contains("expects a scalar"));
        assert!(check_renderer("show(x) := # x")
            .unwrap_err()
            .message
            .contains("no concrete scalar type"));
        assert!(check_renderer("x := ! =>\n    # (! print \"no\")")
            .unwrap_err()
            .message
            .contains("cannot execute an action in a pure context"));
    }
}
