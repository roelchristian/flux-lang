//! Lower implicit pipelines to ordered, checked applications or contextual binds.
use super::{originated, Expr, PResult, Parser};
use crate::lexer::Token;
use std::ops::Range;

// Each stage expands to a continuation and two call nodes. Keep the expanded
// shape bounded, including for a long flat source and before recursive checking.
const MAX_STAGES: usize = 24;

impl Parser {
    pub(super) fn implicit_pipeline(
        &mut self,
        opener: &Token,
        effect: bool,
        implicit_source: Option<String>,
        level: usize,
    ) -> PResult<Expr> {
        let monadic = opener.text == "|>>{";
        let mark = self.origins.len();
        let source = if let Some(name) = implicit_source {
            originated(Expr::Name(name), None, &mut self.origins)
        } else {
            let source = self.expr(effect)?;
            self.expect_item_boundary()?;
            source
        };
        let source_origins = self.origins.split_off(mark);
        let mut stages = Vec::new();
        loop {
            if stages.len() == MAX_STAGES {
                return self.err(format!(
                    "a tacit pipeline supports at most {MAX_STAGES} stages"
                ));
            }
            let start = self.offset();
            let callback = self.unary_stage_callback(
                level,
                &[super::ITEM_BOUNDARY, "}"],
                "expected the end of the tacit pipeline stage",
            )?;
            let span = start..self.toks[self.pos - 1].end;
            let callback_origins = self.origins.split_off(mark);
            stages.push((callback, callback_origins, span));
            self.eat_item_boundary();
            if self.eat("}") {
                break;
            }
        }
        let mut body = None;
        for (index, (callback, callback_origins, span)) in stages.into_iter().enumerate().rev() {
            let continuation_origins = self.origins.split_off(mark);
            let input = format!("\0pipeline:{}:{index}", opener.start);
            self.origins.extend(callback_origins);
            let callback = originated(callback, Some(span.clone()), &mut self.origins);
            let argument = originated(Expr::Name(input.clone()), None, &mut self.origins);
            let operation = if monadic { "@>>" } else { "@" };
            let stage = originated(
                Expr::Call(operation.into(), vec![callback, argument]),
                Some(span.clone()),
                &mut self.origins,
            );
            let body_expr = if let Some(next) = body {
                // The continuation call evaluates the stage argument before its
                // body constructs the next callback, including any @= captures.
                let stage_origins = self.origins.split_off(mark);
                self.origins.extend(continuation_origins);
                self.origins.extend(stage_origins);
                originated(
                    Expr::Call("@".into(), vec![next, stage]),
                    Some(span.clone()),
                    &mut self.origins,
                )
            } else {
                stage
            };
            body = Some(originated(
                Expr::Lambda(vec![input], Box::new(body_expr)),
                Some(span),
                &mut self.origins,
            ));
        }
        self.origins.extend(source_origins);
        let result = Expr::Call("@".into(), vec![body.expect("nonempty stages"), source]);
        validate_expansion(
            &result,
            self.depth + level,
            opener.start..self.toks[self.pos - 1].end,
        )?;
        Ok(result)
    }
}

fn validate_expansion(root: &Expr, depth: usize, span: Range<usize>) -> PResult<()> {
    let mut pending = vec![(root, depth)];
    while let Some((expr, depth)) = pending.pop() {
        if depth >= 128 {
            return Err(crate::Error::new(
                span.start,
                "expanded tacit pipeline depth limit exceeded",
            )
            .with_excerpt(span.end));
        }
        expr.for_each_child(|child| pending.push((child, depth + 1)));
    }
    Ok(())
}
