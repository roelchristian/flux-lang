//! Lower implicit pipelines to ordered, checked applications or contextual binds.
use super::{originated, Binding, Expr, MigrationProfile, PResult, Parser};
use crate::lexer::{compact_pipeline_edge, Token};
use std::{collections::HashMap, ops::Range};

// Each stage expands to a continuation and two call nodes. Keep the expanded
// shape bounded, including for a long flat source and before recursive checking.
const MAX_STAGES: usize = 24;

#[derive(Clone, Copy)]
enum PipelineDelimiter {
    Offside,
    Compact,
}

impl PipelineDelimiter {
    fn at(opener: &Token) -> Self {
        if matches!(opener.text.as_str(), "|" | "|>" | "|>>") {
            Self::Compact
        } else {
            Self::Offside
        }
    }

    fn open(self, parser: &mut Parser) -> PResult<()> {
        if let Self::Compact = self {
            parser.expect("(")?;
        }
        Ok(())
    }

    fn close(self) -> &'static str {
        match self {
            Self::Offside => "}",
            Self::Compact => ")",
        }
    }

    fn separator(self, parser: &mut Parser) -> PResult<()> {
        match self {
            Self::Offside => parser.expect_item_boundary(),
            Self::Compact => parser.expect(";"),
        }
    }

    fn ends(self) -> &'static [&'static str] {
        match self {
            Self::Offside => &[super::ITEM_BOUNDARY, "}"],
            Self::Compact => &[";", ")"],
        }
    }
}

impl Parser {
    pub(super) fn compact_pipeline_at(&self, start: usize) -> bool {
        matches!(self.grammar, MigrationProfile::Current)
            && self
                .toks
                .get(start)
                .zip(self.toks.get(start + 1))
                .is_some_and(|(left, right)| {
                    left.end == right.start && compact_pipeline_edge(left, right)
                        // Bare | already applies absolute value. Only a
                        // semicolon at this group's own depth distinguishes
                        // a pipeline from the existing grouped operand.
                        && (left.text != "|" || self.find(start + 2, &[";"], &[")"]).is_some())
                })
    }

    pub(super) fn explicit_pipeline(&mut self, opener: &Token, effect: bool) -> PResult<Expr> {
        let delimiter = PipelineDelimiter::at(opener);
        delimiter.open(self)?;
        let mut stages = vec![self.expr(effect)?];
        delimiter.separator(self)?;
        self.scopes
            .push(HashMap::from([("$".to_owned(), Binding::Value)]));
        let tail = (|| -> PResult<()> {
            loop {
                stages.push(self.expr(effect)?);
                if self.eat(delimiter.close()) {
                    return Ok(());
                }
                delimiter.separator(self)?;
            }
        })();
        self.scopes.pop();
        tail?;
        Ok(Expr::Pipeline(stages))
    }

    pub(super) fn implicit_pipeline(
        &mut self,
        opener: &Token,
        effect: bool,
        implicit_source: Option<String>,
        level: usize,
    ) -> PResult<Expr> {
        let delimiter = PipelineDelimiter::at(opener);
        delimiter.open(self)?;
        let monadic = matches!(opener.text.as_str(), "|>>{" | "|>>");
        let mark = self.origins.len();
        let source = if let Some(name) = implicit_source {
            originated(Expr::Name(name), None, &mut self.origins)
        } else {
            let source = self.expr(effect)?;
            delimiter.separator(self)?;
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
                delimiter.ends(),
                "expected the end of the tacit pipeline stage",
            )?;
            let span = start..self.toks[self.pos - 1].end;
            let callback_origins = self.origins.split_off(mark);
            stages.push((callback, callback_origins, span));
            if let PipelineDelimiter::Offside = delimiter {
                self.eat_item_boundary();
            }
            if self.eat(delimiter.close()) {
                break;
            }
            if let PipelineDelimiter::Compact = delimiter {
                delimiter.separator(self)?;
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
