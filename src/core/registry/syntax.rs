//! Parser-lowered function forms, distinct from native operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SyntaxForm {
    pub spelling: &'static str,
    pub arity: Option<usize>,
    pub ordinary: bool,
    pub referenceable: bool,
    pub signature: Option<&'static str>,
    pub summary: &'static str,
}

const fn form(
    spelling: &'static str,
    arity: Option<usize>,
    signature: Option<&'static str>,
    summary: &'static str,
) -> SyntaxForm {
    SyntaxForm {
        spelling,
        arity,
        ordinary: signature.is_some(),
        referenceable: signature.is_some(),
        signature,
        summary,
    }
}

pub const FUNCTION_SYNTAX: &[SyntaxForm] = &[
    form(
        "@.",
        Some(2),
        Some("(~b->~c) -> (~a->~b) -> ~a->~c"),
        "Compose g after f: apply f to the input and pass its output to g.",
    ),
    form(
        "@,",
        Some(2),
        Some("(~a->~b) -> (~a->~c) -> ~a->(~b,~c)"),
        "Pair two observations of the same input. The left observation runs first.",
    ),
    form(
        "@&",
        Some(2),
        Some("(~a->~b) -> (~c->~d) -> (~a,~c)->(~b,~d)"),
        "Map the two components of a pair independently, left component first.",
    ),
    form(
        "@>~",
        Some(1),
        Some("(~a->~b->~c) -> ~b->~a->~c"),
        "Flip the first two arguments of a curried callable without invoking it at construction.",
    ),
    form(
        "@>^",
        Some(2),
        Some("n (~a->~a) -> ~a->~a"),
        "Construct a function that applies its endomorphism the given number of times under the work budget.",
    ),
    form(
        "@>#",
        Some(2),
        Some("n (array[~a]->~b) -> array[~a]->array[~b]"),
        "Fix the cell rank and callback for arr.rank.",
    ),
    form(
        "@>*",
        Some(1),
        Some("(~a->~b->~c) -> array[~a]->array[~b]->array[~c]"),
        "Construct a dyadic outer application using arr.outer.",
    ),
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
        "Unary hook; prefer the equivalent fork @* f . g.",
    ),
    form(
        "@=",
        Some(1),
        None,
        "Evaluate and capture a constant when constructing the tacit function.",
    ),
    form(
        "@{",
        None,
        None,
        "Delimited fork; evaluate branches in source order before combining them.",
    ),
];

pub fn syntax_form(spelling: &str) -> Option<&'static SyntaxForm> {
    FUNCTION_SYNTAX
        .iter()
        .find(|form| form.spelling == spelling)
}
