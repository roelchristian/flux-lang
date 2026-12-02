//! Static lexical attachments shared by the canonical scanner, parser and tools.
//! This inventory does not resolve user names or select checked operations.

pub(crate) struct AxisForm {
    pub(crate) builtin: &'static str,
    pub(crate) minimum: usize,
    pub(crate) exact: bool,
    pub(crate) list: bool,
}

impl AxisForm {
    pub(crate) const fn exact(builtin: &'static str, minimum: usize, list: bool) -> Self {
        Self {
            builtin,
            minimum,
            exact: true,
            list,
        }
    }

    const fn at_least(builtin: &'static str, minimum: usize) -> Self {
        Self {
            builtin,
            minimum,
            exact: false,
            list: true,
        }
    }

    pub(crate) fn accepts(&self, count: usize) -> bool {
        count == self.minimum || (!self.exact && count > self.minimum)
    }
}

/// One table drives qualifier recognition, lexical dispatch and help.
pub(crate) fn axis_forms(spelling: &str) -> &'static [AxisForm] {
    match spelling {
        "+/" => {
            const {
                &[
                    AxisForm::exact("arr.sum_axis", 1, false),
                    AxisForm::at_least(crate::core::derivatio::SUM_AXES, 2),
                ]
            }
        }
        "@/" => {
            const {
                &[
                    AxisForm::exact("arr.red", 1, false),
                    AxisForm::at_least("arr.reds", 2),
                ]
            }
        }
        "/:" => {
            const {
                &[
                    AxisForm::exact("arr.fold", 1, false),
                    AxisForm::at_least("arr.folds", 2),
                ]
            }
        }
        "\\:" => const { &[AxisForm::exact("arr.scana", 1, false)] },
        "|:" => const { &[AxisForm::at_least("arr.axes", 0)] },
        "#*" => const { &[AxisForm::at_least("form", 0)] },
        ".:#" => const { &[AxisForm::at_least("arr.get", 0)] },
        ".:" => const { &[AxisForm::exact("arr.gather", 1, false)] },
        ".=" => const { &[AxisForm::exact("arr.scatter", 1, false)] },
        "@[]" => const { &[AxisForm::at_least("arr.@[]", 1)] },
        "@:" => {
            const {
                &[
                    AxisForm::exact("arr.rankmap", 1, false),
                    AxisForm::exact("arr.rank2", 2, true),
                    AxisForm::at_least(crate::core::applicatio::RANK_MAP, 3),
                ]
            }
        }
        _ => &[],
    }
}

#[derive(Clone, Copy)]
pub(crate) struct KeyForm {
    pub(crate) spelling: &'static str,
    pub(crate) width: usize,
    pub(crate) sort: bool,
    pub(crate) target: &'static str,
}

pub(crate) fn key_form(spelling: &str) -> Option<KeyForm> {
    let (spelling, width, sort) = match spelling {
        ">:" => (">:", 1, true),
        "<:" => ("<:", 1, true),
        "=:" => ("=:", 1, false),
        "=:/" => ("=:/", 1, false),
        "=." => ("=.", 1, false),
        "*=" => ("*=", 2, false),
        "*?" => ("*?", 2, false),
        "*?+" => ("*?+", 2, false),
        "*?0" => ("*?0", 2, false),
        _ => return None,
    };
    let target = match spelling {
        "=." => "df.distinctby",
        "=:/" => "df.agg",
        "*?+" => "df.semi",
        "*?0" => "df.anti",
        other => other,
    };
    Some(KeyForm {
        spelling,
        width,
        sort,
        target,
    })
}

/// Bracket-only relational modifiers. Outside an immediate qualifier,
/// the older left-join and adjacent operand boundaries remain unchanged.
pub(crate) fn attached_join_variant(bytes: &[u8]) -> Option<&'static str> {
    ["*?+", "*?0"].into_iter().find(|op| {
        bytes
            .strip_prefix(op.as_bytes())
            .is_some_and(|rest| rest.starts_with(b"["))
    })
}

pub(crate) fn bracket_head(spelling: &str) -> bool {
    !axis_forms(spelling).is_empty() || key_form(spelling).is_some()
}

/// Canonical additions, before the common historical symbol vocabulary.
/// The order is deliberate: complete windows win over an open prefix,
/// and the two-token legacy boundary after `@[` remains context-sensitive.
pub(crate) fn compound_at(
    bytes: &[u8],
    neighborhoods: bool,
    block_comments: bool,
) -> Option<&'static str> {
    let fixed: &[&str] = match bytes {
        [b'@', b'~' | b'*' | b'#', ..] => {
            return super::registry::signa_modifier_at(bytes);
        }
        [b'@', b'[', rest @ ..] => {
            if bytes.starts_with(super::registry::WINDOW_MAP.as_bytes()) {
                return Some(super::registry::WINDOW_MAP);
            }
            if neighborhoods
                && (rest.first().is_none_or(|byte| {
                    byte.is_ascii_whitespace() || matches!(byte, b')' | b'}' | b',')
                }) || rest.starts_with(b"--")
                    || block_comments && rest.starts_with(b"{-"))
            {
                return Some("@[");
            }
            return None;
        }
        [b'@', b']', ..] if neighborhoods => &["@][", "@]"],
        [b'@', b'>', ..] => &["@>[]", "@>."],
        [b'@', b'/', ..] => &["@//"],
        [b'#', ..] if bytes.starts_with(b"#.{") => return None,
        [b'#', ..] | [b'*', b'/', ..] => super::registry::TENSOR_SYMBOLS,
        _ => return None,
    };
    fixed
        .iter()
        .copied()
        .find(|spelling| bytes.starts_with(spelling.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_prefix_has_boundary_but_completed_window_wins() {
        for input in [b"@[ ]".as_slice(), b"@[-- comment", b"@[)", b"@["] {
            assert_eq!(compound_at(input, true, true), Some("@["));
            assert_eq!(compound_at(input, false, true), None);
        }
        for input in [b"@[1z]".as_slice(), b"@[: 1n"] {
            assert_eq!(compound_at(input, true, true), None);
        }
        assert_eq!(compound_at(b"@[{- gap -}", true, false), None);
        assert_eq!(compound_at(b"@[{- gap -}", true, true), Some("@["));
        assert_eq!(compound_at(b"@[]", false, false), Some("@[]"));
        assert_eq!(compound_at(b"@>[]", false, false), Some("@>[]"));
        assert_eq!(compound_at(b"@>.", false, false), Some("@>."));
        assert_eq!(compound_at(b"@][", true, true), Some("@]["));
    }

    #[test]
    fn bracket_head_and_lowering_target_share_metadata() {
        assert!(!bracket_head("@"));
        assert!(!bracket_head("#"));
        for head in ["+/", "@/", "/:", "\\:", "|:", ".:", ".=", "@[]", "@:"] {
            assert!(bracket_head(head));
            for form in axis_forms(head) {
                assert!(
                    crate::builtins::lookup(form.builtin).is_some(),
                    "{}",
                    form.builtin
                );
            }
        }
        for head in [">:", "<:", "=:", "=:/", "=.", "*=", "*?"] {
            assert!(bracket_head(head));
            let form = key_form(head).unwrap();
            assert!(
                crate::builtins::lookup(form.target).is_some(),
                "{}",
                form.target
            );
        }
    }
}
