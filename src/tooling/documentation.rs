use crate::{lexer, Error};

/// A source documentation line. Triple-hyphen comments have no runtime effect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocComment<'a> {
    pub line: usize,
    pub text: &'a str,
}

pub fn documentation_comments(source: &str) -> Result<Vec<DocComment<'_>>, Error> {
    let tokens = lexer::lex_canonical(source)?;
    let mut block_comments = Vec::new();
    let mut at = 0;
    for token in tokens.iter().map(Some).chain([None]) {
        let end = token.map_or(source.len(), |token| token.start);
        while at < end {
            if source[at..].starts_with("--") || source[at..].starts_with("{-") {
                let comment_end = lexer::source_comment_end(source, at)?;
                if source[at..].starts_with("{-") {
                    block_comments.push(at..comment_end);
                }
                at = comment_end;
            } else {
                at += 1; // Gaps outside comments contain only ASCII whitespace.
            }
        }
        if let Some(token) = token {
            at = token.end;
        }
    }
    let mut blocks = block_comments.iter().peekable();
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
            while blocks.peek().is_some_and(|block| block.end <= start) {
                blocks.next();
            }
            // Lines inside literals or block comments are not documentation.
            if tokens.peek().is_none_or(|token| token.start > start)
                && blocks.peek().is_none_or(|block| !block.contains(&start))
            {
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
    use crate::format_source;

    #[test]
    fn documentation_ignores_nested_blocks_and_literal_fences() {
        let source = concat!(
            "-- a line comment containing {-\r\n",
            "--- before\r\n",
            "{- outer\r\n",
            "--- hidden\r\n",
            "{- nested\r\n",
            "--- also hidden\r\n",
            "-} -}\r\n",
            "text := \"\"\"\r\n",
            "    --- literal\r\n",
            "    {- literal -}\r\n",
            "    \"\"\"\r\n",
            "--- after\r\n",
            "value := 1z\r\n",
        );
        assert_eq!(
            documentation_comments(source).unwrap(),
            [
                DocComment {
                    line: 2,
                    text: "before"
                },
                DocComment {
                    line: 12,
                    text: "after"
                },
            ]
        );
    }

    #[test]
    fn preserves_guard_alignment_and_documents_only_standalone_lines() {
        let source =
            "--- absolute value\nabs(x:z):z := ? =>\n    < x 0 : -: x\n    _     : x -- ordinary\n";
        assert_eq!(
            format_source(source).unwrap(),
            "--- absolute value\nabs(x: z): z := ? =>\n    < x 0 : -: x\n    _     : x -- ordinary\n"
        );
        assert_eq!(
            documentation_comments(source).unwrap(),
            [DocComment {
                line: 1,
                text: "absolute value"
            }]
        );
        assert!(
            documentation_comments("---- ruler\ns := \"---not a comment\"")
                .unwrap()
                .is_empty()
        );
    }
}
