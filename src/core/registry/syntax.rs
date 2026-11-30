//! Symbolic availability and parser-lowered function forms, distinct from native operations.

/// Whether a registered symbolic form is usable in canonical source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SyntaxStatus {
    Canonical,
    Historical { replacement: Option<&'static str> },
    Retired,
    Reserved,
    Unimplemented,
}

/// New contextual compounds leave historical lexical boundaries untouched.
pub(crate) const COMPOSITIO_SYMBOLS: &[&str] = &["@>.", "@//"];

pub(crate) const WINDOW_MAP: &str = "@[]";
const WINDOW_MODIFIER: &str = "@>[]";
pub(crate) const VICINIA_SYMBOLS: &[&str] = &[WINDOW_MODIFIER, WINDOW_MAP];

/// Stable lowering identity, independent of the spelling used in source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Combinator {
    Compose,
    BindCompose,
    Pair,
    Product,
    Flip,
    Iterate,
    Rank,
    Outer,
    WindowMap,
}

impl Combinator {
    /// The outer operation in the elaborated callable. Products and pairs
    /// use this operation on each branch, then build ordinary tuples.
    pub(crate) const fn lowering_head(self) -> &'static str {
        match self {
            Self::Compose | Self::Pair | Self::Product => "@",
            Self::BindCompose => "@>>",
            Self::Flip => "@@",
            Self::Iterate => "iter.repeat",
            Self::Rank => "arr.rankmap",
            Self::Outer => "arr.outer",
            Self::WindowMap => WINDOW_MAP,
        }
    }

    pub(crate) fn modifier_callback_arity(self) -> Option<usize> {
        match self {
            Self::Flip | Self::Outer => Some(2),
            Self::Iterate | Self::Rank | Self::WindowMap => Some(1),
            Self::Compose | Self::BindCompose | Self::Pair | Self::Product => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SyntaxForm {
    pub spelling: &'static str,
    pub arity: Option<usize>,
    pub ordinary: bool,
    pub referenceable: bool,
    pub signature: Option<&'static str>,
    pub summary: &'static str,
}

struct FormEntry {
    form: SyntaxForm,
    historical_alias: Option<&'static str>,
    status: SyntaxStatus,
    combinator: Option<Combinator>,
}

const fn form(
    spelling: &'static str,
    arity: Option<usize>,
    signature: Option<&'static str>,
    summary: &'static str,
) -> FormEntry {
    FormEntry {
        form: SyntaxForm {
            spelling,
            arity,
            ordinary: signature.is_some(),
            referenceable: signature.is_some(),
            signature,
            summary,
        },
        historical_alias: None,
        status: SyntaxStatus::Canonical,
        combinator: None,
    }
}

impl FormEntry {
    const fn lowering(mut self, combinator: Combinator) -> Self {
        self.combinator = Some(combinator);
        self
    }

    const fn alias(mut self, historical: &'static str) -> Self {
        self.historical_alias = Some(historical);
        self
    }

    const fn historical(mut self, replacement: Option<&'static str>) -> Self {
        self.status = SyntaxStatus::Historical { replacement };
        self
    }
}

macro_rules! function_forms {
    ($($entry:expr),+ $(,)?) => {
        const FORMS: &[FormEntry] = &[$($entry),+];
        pub const FUNCTION_SYNTAX: &[SyntaxForm] = &[$($entry.form),+];
    };
}

function_forms! {
    form(
        "@.",
        Some(2),
        Some("(~b->~c) -> (~a->~b) -> ~a->~c"),
        "Compose g after f: apply f to the input and pass its output to g.",
    )
    .lowering(Combinator::Compose),
    form(
        "@>.",
        Some(2),
        Some("(~b -> _M_[~c]) -> (~a -> _M_[~b]) -> ~a -> _M_[~c]"),
        "Compose context-producing functions: apply the right function and bind the left over its result. The context must be statically known.",
    )
    .lowering(Combinator::BindCompose),
    form(
        "@,",
        Some(2),
        Some("(~a->~b) -> (~a->~c) -> ~a->(~b,~c)"),
        "Pair two observations of the same input. The left observation runs first.",
    )
    .lowering(Combinator::Pair),
    form(
        "@&",
        Some(2),
        Some("(~a->~b) -> (~c->~d) -> (~a,~c)->(~b,~d)"),
        "Map the two components of a pair independently, left component first.",
    )
    .lowering(Combinator::Product),
    form(
        "@~",
        Some(1),
        Some("(~a->~b->~c) -> ~b->~a->~c"),
        "Flip the first two arguments of a curried callable without invoking it at construction.",
    )
    .lowering(Combinator::Flip)
    .alias("@>~"),
    form(
        "@**",
        Some(2),
        Some("n (~a->~a) -> ~a->~a"),
        "Construct a function that applies its endomorphism the given number of times under the work budget.",
    )
    .lowering(Combinator::Iterate)
    .alias("@>^"),
    form(
        "@#",
        Some(2),
        Some("n (array[~a]->~b) -> array[~a]->array[~b]"),
        "Fix the cell rank and callback for arr.rank.",
    )
    .lowering(Combinator::Rank)
    .alias("@>#"),
    form(
        "@*:",
        Some(1),
        Some("(~a->~b->~c) -> array[~a]->array[~b]->array[~c]"),
        "Construct a dyadic outer application using arr.outer.",
    )
    .lowering(Combinator::Outer)
    .alias("@>*"),
    form(
        WINDOW_MODIFIER,
        Some(2),
        Some("n -> ([~a] -> ~b) -> [~a] -> [~b]"),
        "Construct a unary sequence-window transform. Evaluate the width and callback at construction; visit windows only when the resulting function is applied.",
    )
    .lowering(Combinator::WindowMap),
    form(
        "@*",
        Some(3),
        None,
        "Apply a combiner to two branches of the same inputs.",
    ),
    form(
        "@?",
        Some(2),
        None,
        "Unary hook; use an explicit identity branch, e.g. @* f . g.",
    )
    .historical(None),
    form(
        "@=",
        Some(1),
        None,
        "Evaluate and capture a constant when constructing the tacit function.",
    ),
    form(
        "@ =>",
        None,
        None,
        "Layout fork; evaluate branches in source order before combining them.",
    )
    .alias("@{"),
}

fn form_entry(spelling: &str) -> Option<&'static FormEntry> {
    FORMS
        .iter()
        .find(|entry| entry.form.spelling == spelling || entry.historical_alias == Some(spelling))
}

pub fn syntax_form(spelling: &str) -> Option<&'static SyntaxForm> {
    form_entry(spelling).map(|entry| &entry.form)
}

pub(crate) fn combinator(spelling: &str) -> Option<(Combinator, &'static SyntaxForm)> {
    let entry = form_entry(spelling)?;
    Some((entry.combinator?, &entry.form))
}

pub(crate) fn historical_modifier_replacement(spelling: &str) -> Option<&'static str> {
    let entry = form_entry(spelling)?;
    entry.combinator?.modifier_callback_arity()?;
    (entry.historical_alias == Some(spelling)).then_some(entry.form.spelling)
}

pub(crate) fn historical_function_spellings() -> impl Iterator<Item = &'static str> {
    FORMS.iter().filter_map(|entry| match entry.status {
        SyntaxStatus::Historical { .. } => Some(entry.form.spelling),
        _ => entry.historical_alias,
    })
}

/// Syntax forms that have no independently callable operation or arity.
/// Keep authored computation openers distinct from delimiters reused for
/// structural data; for example `{` remains active for record schemas.
pub(crate) fn structural_syntax(spelling: &str) -> Option<(SyntaxStatus, &'static str)> {
    let active = SyntaxStatus::Canonical;
    let historical = |replacement| SyntaxStatus::Historical {
        replacement: Some(replacement),
    };
    Some(match spelling {
        "=>" => (active, "Introduce a body whose grammar is determined by its header."),
        ":=" => (active, "Introduce an immutable value or callable body."),
        "::" => (active, "Declare a type or schema."),
        "->" => (active, "Separate a function input from its result in a type, or introduce a lambda body."),
        "<<" => (active, "Import a native namespace or a source module."),
        ">>" => (active, "Export declarations from a source module."),
        "&" => (active, "Reify a callable or introduce an anonymous tacit body."),
        "." => (active, "Identity in a unary tacit body or as a first-class value."),
        ";" => (active, "Separate stages inside a collection comprehension, not statements."),
        "|>" => (active, "Introduce a pipeline of unary tacit stages."),
        "|>>" => (active, "Introduce a pipeline of ordered contextual bind stages."),
        "$" => (active, "Refer to the previous pipeline stage's result or introduce an attached tacit argument index."),
        ".{" => (active, "Introduce a compact structural record."),
        "#{" => (active, "Introduce a compact dictionary."),
        "?=" => (active, "Match a value against a sequence of patterns."),
        "^=" => (active, "Recover from a typed failure using authored arms."),
        "^:" => (active, "Raise a typed failure to the nearest fallible boundary."),
        "^?" => (active, "Extract success or propagate failure to the nearest fallible boundary."),
        "?{" => (historical("? =>"), "Historical guard block."),
        "^{" => (historical("^ =>"), "Historical fallible block."),
        "!{" => (historical("! =>"), "Historical suspended action block."),
        "!^{" => (historical("!^ =>"), "Historical fallible action block."),
        "|{" => (historical("| =>"), "Historical pipeline block."),
        "&{" => (historical("& =>"), "Historical anonymous tacit body; compact bodies can also use &(BODY)."),
        _ => return None,
    })
}

/// Status of a symbolic spelling recognized by the lexer or registry.
///
/// This is a closed catalogue, not a grammar for composing glyphs. The
/// native registry still owns checked operation identities and arities.
pub fn syntax_status(spelling: &str) -> Option<SyntaxStatus> {
    if let Some(entry) = form_entry(spelling) {
        return Some(if entry.historical_alias == Some(spelling) {
            SyntaxStatus::Historical {
                replacement: Some(entry.form.spelling),
            }
        } else {
            entry.status
        });
    }
    if let Some((status, _)) = structural_syntax(spelling) {
        return Some(status);
    }
    Some(match spelling {
        "@>" | "<@" | "+//" | "?/" | "~/" | "~:" => SyntaxStatus::Retired,
        _ if super::concordia_replacement(spelling).is_some() => SyntaxStatus::Historical {
            replacement: super::concordia_replacement(spelling),
        },
        _ => match super::lookup(spelling)?.availability {
            super::Availability::Runtime => SyntaxStatus::Canonical,
            super::Availability::Recognized => SyntaxStatus::Unimplemented,
        },
    })
}

fn modifier_spelling_at(bytes: &[u8], signa: bool) -> Option<&'static str> {
    FORMS.iter().find_map(|form| {
        let alias = form.historical_alias?;
        form.combinator?.modifier_callback_arity()?;
        let spelling = if signa { form.form.spelling } else { alias };
        bytes.starts_with(spelling.as_bytes()).then_some(spelling)
    })
}

/// Only call for the shared @ prefix. Lexical policy chooses which
/// attachment is admitted before falling back to the original vocabulary.
pub(crate) fn signa_modifier_at(bytes: &[u8]) -> Option<&'static str> {
    modifier_spelling_at(bytes, true)
}

pub(crate) fn historical_modifier_at(bytes: &[u8]) -> Option<&'static str> {
    modifier_spelling_at(bytes, false)
}
