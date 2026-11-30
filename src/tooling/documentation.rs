use crate::{lexer, Error};

/// A source documentation line. Triple-hyphen comments have no runtime effect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocComment<'a> {
    pub line: usize,
    pub text: &'a str,
}

pub fn documentation_comments(source: &str) -> Result<Vec<DocComment<'_>>, Error> {
    let tokens = lexer::lex_canonical(source).or_else(|_| lexer::lex(source))?;
    let mut tokens = tokens.iter().peekable();
    let mut comments = Vec::new();
    let mut from = 0;
    let mut line = 1;
    while from < source.len() {
        let end = source[from..]
            .find(['\r', '\n'])
            .map_or(source.len(), |pos| from + pos);
        let content = &source[from..end];
        let trimmed = content.trim_start_matches([' ', '\t']);
        if let Some(comment) = trimmed
            .strip_prefix("---")
            .filter(|text| !text.starts_with('-'))
        {
            let start = from + content.len() - trimmed.len();
            while tokens.peek().is_some_and(|token| token.end <= start) {
                tokens.next();
            }
            // Lines inside one literal token are data, not documentation.
            if tokens.peek().is_none_or(|token| token.start > start) {
                comments.push(DocComment {
                    line,
                    text: comment.strip_prefix(' ').unwrap_or(comment).trim_end(),
                });
            }
        }
        from = end + lexer::line_break_len(source.as_bytes(), end);
        line += 1;
    }
    Ok(comments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{format_source_with_syntax, SyntaxPolicy};

    #[test]
    fn preserves_guard_alignment_and_documents_only_standalone_lines() {
        let source = "--- absolute value\nabs(x:z):z := ?{\n    < x 0 : -: x;\n    _     : x;\n}; -- ordinary\n";
        assert_eq!(
            format_source_with_syntax(source, SyntaxPolicy::Historical).unwrap(),
            "--- absolute value\nabs(x: z): z := ?{\n    < x 0 : -: x;\n    _     : x;\n}; -- ordinary\n"
        );
        assert_eq!(
            documentation_comments(source).unwrap(),
            [DocComment {
                line: 1,
                text: "absolute value"
            }]
        );
        assert!(
            documentation_comments("---- ruler\ns := \"---not a comment\";")
                .unwrap()
                .is_empty()
        );
    }
}
