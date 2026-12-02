//! Lexically counted application forms. Counts are attached to the head;
//! checked callable types never determine how many operands the parser reads.
use crate::{lexer::Token, Error};

pub(crate) const CARTESIAN_MAP: &str = "\0applicatio.cartesian-map";
pub(crate) const ALIGNED_MAP: &str = "\0applicatio.aligned-map";
pub(crate) const RANK_MAP: &str = "\0applicatio.rank-map";
pub(crate) const MAX_DIRECT_WIDTH: usize = 64;
pub(crate) const MAX_ALIGNED_WIDTH: usize = MAX_DIRECT_WIDTH - 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ApplicationForm {
    Direct,
    Applicative,
    Aligned,
    Cartesian,
    Compose,
    BindCompose,
    FanOut,
    Components,
    Fork,
}

impl ApplicationForm {
    const HEADS: [(&'static str, Self); 9] = [
        ("@::", Self::Applicative),
        ("@@", Self::Direct),
        ("@:", Self::Aligned),
        ("@>.", Self::BindCompose),
        ("@.", Self::Compose),
        ("@,", Self::FanOut),
        ("@&", Self::Components),
        ("@*:", Self::Cartesian),
        ("@*", Self::Fork),
    ];

    /// Match only an attached numeral, not an uncounted operator or a
    /// source-level symbol with an unrelated prefix.
    pub(crate) fn attached(bytes: &[u8], extended: bool) -> Option<(&'static str, Self)> {
        Self::HEADS.into_iter().find(|&(head, form)| {
            (extended || matches!(form, Self::Direct | Self::Applicative))
                && bytes
                    .strip_prefix(head.as_bytes())
                    .is_some_and(|suffix| suffix.first().is_some_and(u8::is_ascii_digit))
        })
    }

    pub(crate) fn counted(spelling: &str) -> Option<(Self, Option<usize>)> {
        let (head, form) = Self::attached(spelling.as_bytes(), true)?;
        let suffix = &spelling[head.len()..];
        let count = if suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            suffix
                .parse()
                .ok()
                .filter(|width| (2..=form.max_width()).contains(width))
        } else {
            None
        };
        Some((form, count))
    }

    pub(crate) fn head(self) -> &'static str {
        Self::HEADS
            .into_iter()
            .find_map(|(head, form)| (form == self).then_some(head))
            .expect("every counted form has a lexical head")
    }

    pub(crate) fn max_width(self) -> usize {
        match self {
            Self::Direct | Self::Compose | Self::BindCompose | Self::FanOut | Self::Components => {
                MAX_DIRECT_WIDTH
            }
            Self::Applicative | Self::Fork | Self::Cartesian => MAX_DIRECT_WIDTH - 1,
            Self::Aligned => MAX_ALIGNED_WIDTH,
        }
    }

    pub(crate) fn width(self, token: &Token) -> Result<usize, Error> {
        let (head, _) = Self::attached(token.text.as_bytes(), true)
            .expect("width validation only applies to counted heads");
        Self::counted(&token.text)
            .and_then(|(_, width)| width)
            .ok_or_else(|| {
                let max = self.max_width();
                let message = match self {
                    Self::Direct => format!(
                        "direct application requires an unsuffixed arity from 2 to {max} after `@@`"
                    ),
                    Self::Applicative => format!(
                        "applicative lift requires an unsuffixed arity from 2 to {max}"
                    ),
                    _ => format!(
                        "counted application requires an unsuffixed arity from 2 to {max} after `{head}`"
                    ),
                };
                Error::new(token.start, message).with_excerpt(token.end)
            })
    }

    pub(crate) fn operand_count(self, width: usize) -> usize {
        width + usize::from(self.is_mapping() || self == Self::Fork)
    }

    pub(crate) fn callback_arity(self, width: usize, operand: usize) -> Option<usize> {
        if self.is_mapping() {
            (operand == 0).then_some(width)
        } else if self == Self::Fork && operand == 0 {
            Some(width)
        } else {
            Some(1)
        }
    }

    pub(crate) fn is_mapping(self) -> bool {
        matches!(
            self,
            Self::Direct | Self::Applicative | Self::Aligned | Self::Cartesian
        )
    }
}
