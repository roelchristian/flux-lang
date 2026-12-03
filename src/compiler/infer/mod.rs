//! Checked rank-one inference and its public typed metadata.
mod annotations;
mod builtin;
mod collections;
mod constraints;
mod declarations;
mod effect_contracts;
mod effects;
mod environment;
mod expressions;
mod matches;
mod nominal;
mod nominal_functors;
mod nominal_structures;
mod numeric;
mod relations;
mod shapes;
mod textus;

#[cfg(test)]
mod tests;

use self::environment::Env;
use crate::parser::{Expr, Program, Stmt, SyntaxId};
use crate::resolve::{ProgramShape, Resolution, SymbolId, SyntaxLocator};
use crate::types::{Constraint, ContextRequirements, InferCtx, NominalId, Prim, Row, Scheme, Type};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InferErrorKind {
    TypeError,
    IncompatibleError,
    ResultNeedsHandling,
    Unsupported,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferError {
    pub kind: InferErrorKind,
    pub start: usize,
    pub end: usize,
    pub message: String,
    pub expected: Option<String>,
    pub actual: Option<String>,
    pub constraint: Option<String>,
}
impl std::fmt::Display for InferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for InferError {}
pub use crate::core::operation::Operation;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constructor {
    pub owner: NominalId,
    pub id: SymbolId,
    pub payload: Vec<Type>,
}
#[derive(Debug, Default, Clone)]
pub struct InferResult {
    syntax: std::sync::Arc<SyntaxLocator>,
    pub(crate) program_shape: Option<std::sync::Arc<ProgramShape>>,
    pub expressions: HashMap<SyntaxId, Type>,
    pub bindings: HashMap<SymbolId, Scheme>,
    pub operations: HashMap<SyntaxId, Operation>,
    pub callees: HashMap<SyntaxId, Type>,
    pub schemas: HashMap<NominalId, Row>,
    /// Template variables in declaration (type argument) order.
    pub(crate) schema_params: HashMap<NominalId, Vec<u32>>,
    pub constructors: HashMap<SymbolId, Constructor>,
    pub(crate) ordered_effects:
        std::collections::BTreeMap<NominalId, crate::core::operation::OrderedEffectCarrier>,
    pub(crate) contextual_methods:
        std::collections::BTreeMap<(NominalId, crate::core::operation::ContextMethod), SymbolId>,
    pub(crate) nominal_constructor_positions:
        std::collections::BTreeMap<NominalId, std::collections::BTreeSet<usize>>,
    pub(crate) nominal_payload_positions: std::collections::BTreeMap<NominalId, usize>,
    pub boundaries: HashMap<SyntaxId, SyntaxId>,
    has_shape_annotations: bool,
    pub(crate) effect_contracts: HashMap<SymbolId, crate::hir::EffectContract>,
    shape_signatures: HashMap<SymbolId, String>,
    pub(crate) shape_contracts: HashMap<SymbolId, crate::core::shape::Contract>,
}
impl InferResult {
    pub(crate) fn constructor_parameters(&self, id: SymbolId) -> Option<Vec<u32>> {
        let c = self.constructors.get(&id)?;
        let mut result = &self.bindings.get(&id)?.ty;
        for _ in &c.payload {
            let Type::Fun(_, next) = result else {
                return None;
            };
            result = next;
        }
        let (owner, args) = result.nominal_parts()?;
        if owner != &c.owner {
            return None;
        }
        args.iter()
            .map(|arg| match arg {
                Type::Var(v) => Some(*v),
                Type::Constructor(_) => arg.constructor_variable_id(),
                _ => None,
            })
            .collect()
    }
    pub fn constructor(&self, id: SymbolId) -> Option<&Constructor> {
        self.constructors.get(&id)
    }
    pub fn boundary_of(&self, e: &Expr) -> Option<SyntaxId> {
        self.boundary_at(self.syntax.id(e)?)
    }
    pub fn boundary_at(&self, id: SyntaxId) -> Option<SyntaxId> {
        self.boundaries.get(&id).copied()
    }
    pub fn nominal_schema(&self, id: &NominalId) -> Option<&Row> {
        self.schemas.get(id)
    }
    /// Field types for this exact lexical record instance (including empty tables).
    pub fn instantiated_schema(&self, ty: &Type) -> Option<Row> {
        let (owner, args) = ty.nominal_parts()?;
        self.schemas
            .get(owner)?
            .instantiate(self.schema_params.get(owner)?, args)
    }
    pub fn type_of(&self, e: &Expr) -> Option<&Type> {
        self.type_at(self.syntax.id(e)?)
    }
    pub fn type_at(&self, id: SyntaxId) -> Option<&Type> {
        self.expressions.get(&id)
    }
    /// Render the checked shape refinement, when a declaration supplies one.
    /// `binding_type` continues to expose its rank-independent element scheme.
    pub fn shape_signature(&self, id: SymbolId) -> Option<&str> {
        self.shape_signatures.get(&id).map(String::as_str)
    }

    pub fn binding_type(&self, id: SymbolId) -> Option<&Scheme> {
        self.bindings.get(&id)
    }
    pub fn callee_type(&self, e: &Expr) -> Option<&Type> {
        self.callee_type_at(self.syntax.id(e)?)
    }
    pub fn callee_type_at(&self, id: SyntaxId) -> Option<&Type> {
        self.callees.get(&id)
    }
    pub fn operation_of(&self, e: &Expr) -> Option<&Operation> {
        self.operation_at(self.syntax.id(e)?)
    }
    pub fn operation_at(&self, id: SyntaxId) -> Option<&Operation> {
        self.operations.get(&id)
    }
}
type R<T> = Result<T, InferError>;
fn b(t: Type) -> Box<Type> {
    Box::new(t)
}
fn p(t: Prim) -> Type {
    Type::Prim(t)
}
fn result(ok: Type, err: Type) -> Type {
    Type::Result(b(ok), b(err))
}
fn s(t: Type) -> Type {
    Type::Seq(b(t))
}
fn o(t: Type) -> Type {
    Type::Optional(b(t))
}
fn a(t: Type) -> Type {
    Type::Action(b(t))
}
fn f(arg: Type, result: Type) -> Type {
    Type::Fun(b(arg), b(result))
}
fn function(args: impl DoubleEndedIterator<Item = Type>, out: Type) -> Type {
    args.rev().fold(out, |out, arg| f(arg, out))
}
fn mono(ty: Type) -> Scheme {
    Scheme::mono(ty)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AnnotationVariable {
    Type(u32),
    Row(u32),
    Constructor(u32),
}

impl AnnotationVariable {
    fn id(self) -> u32 {
        match self {
            Self::Type(id) | Self::Row(id) | Self::Constructor(id) => id,
        }
    }
}

#[derive(Clone)]
struct Signature {
    args: Vec<Type>,
    out: Type,
    explicit: HashMap<String, AnnotationVariable>,
    qualifiers: Vec<Constraint>,
    infer_contextual: bool,
}
#[derive(Clone)]
struct Engine<'r> {
    // Shared across alternatives so nested failed probes cannot multiply work.
    observation_probes: std::rc::Rc<std::cell::Cell<usize>>,
    cx: InferCtx,
    relations: relations::Relations,
    result: InferResult,
    resolver: &'r Resolution,
    schemas: HashMap<NominalId, Row>,
    schema_scopes: Vec<HashMap<String, NominalId>>,
    sums: HashMap<NominalId, Vec<SymbolId>>,
    nominal_arities: HashMap<NominalId, usize>,
    boundaries: Vec<(SyntaxId, Type, bool)>,
    combined_error_defaults: Vec<Type>,
    raised_error_types: Vec<Type>,
    discarded_results: Vec<(Type, usize, usize)>,
    entry_natural_tail: Option<SyntaxId>,
    entry_boundary: Option<SyntaxId>,
    raise_payload: Option<SyntaxId>,
    saw_result: bool,
    start: usize,
    literals: Vec<(Type, bool, usize, usize)>,
    active: Option<std::ops::Range<usize>>,
    text_render_checks: Vec<textus::RenderCheck>,
    empty_sequences: Vec<(Type, usize, usize)>,
    empty_dictionaries: Vec<(Type, usize, usize)>,
    phantom_args: Vec<(Type, usize, usize)>,
    explicit_variables: HashSet<u32>,
    qualifiers: &'r std::collections::BTreeMap<usize, Vec<(String, String)>>,
}

impl Engine<'_> {
    fn resolve(&self, ty: &Type) -> R<Type> {
        self.cx.try_resolve(ty).map_err(|error| self.err(error))
    }

    /// Optional overload hints may decline after a fatal admission error. The
    /// compilation still reports that error at its next checked boundary.
    fn resolve_hint(&self, ty: &Type) -> Option<Type> {
        self.cx.try_resolve(ty).ok()
    }

    fn free_vars(&self, ty: &Type) -> std::collections::BTreeSet<u32> {
        // Dependency and ambiguity probes may run in iterator predicates. A
        // failed probe leaves the fatal error in the context; no type is made up.
        self.cx.try_free_vars(ty).unwrap_or_default()
    }

    fn syntax_id(&self, expr: &Expr) -> SyntaxId {
        self.resolver.syntax_id(expr).expect("indexed expression")
    }
}

fn visit_inference_exprs(p: &Program, mut visit: impl FnMut(&Expr) -> R<()>) -> R<()> {
    fn walk(e: &Expr, visit: &mut impl FnMut(&Expr) -> R<()>) -> R<()> {
        visit(e)?;
        e.try_for_each_child(|child| walk(child, visit))
    }

    for (body, _) in p.defs.iter().filter_map(Stmt::body_and_arity) {
        walk(body, &mut visit)?;
    }
    if let Some(e) = &p.entry {
        walk(e, &mut visit)?;
    }
    Ok(())
}
fn find_entry_natural_tail(p: &Program, resolver: &Resolution) -> Option<SyntaxId> {
    let Expr::Action(_, Some(tail)) = p.entry.as_ref()? else {
        return None;
    };
    let (Expr::Fallible(_, Some(final_)) | Expr::FallibleActionBody(_, Some(final_))) =
        tail.as_ref()
    else {
        return None;
    };
    let nonnegative = match final_.as_ref() {
        Expr::Int(x) => *x >= 0,
        Expr::Num(raw) => !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    };
    nonnegative.then(|| resolver.syntax_id(final_)).flatten()
}
pub fn infer(p: &Program, resolver: &Resolution) -> R<InferResult> {
    let compatible = resolver.for_program(p).ok_or_else(|| InferError {
        kind: InferErrorKind::TypeError,
        start: 0,
        end: 0,
        message: "resolution metadata belongs to a different syntax tree".into(),
        expected: None,
        actual: None,
        constraint: None,
    })?;
    infer_live(p, compatible.as_ref())
}

/// The compiler pipeline borrows one unchanged program across its stages.
pub(crate) fn infer_live(p: &Program, resolver: &Resolution) -> R<InferResult> {
    // Requirements from `| _` form a finite monotone slot/class lattice.
    // Recheck a fresh lexical inference graph when a site's prerequisites
    // increase; never expose conditional HIR before evidence has stabilized.
    let mut provisional = ContextRequirements::new();
    for _ in 0..64 {
        let (mut result, inferred) = infer_once(p, resolver, &provisional)?;
        if inferred == provisional {
            shapes::check(p, resolver, &mut result)?;
            return Ok(result);
        }
        for (role, needs) in inferred {
            let prior = provisional.entry(role).or_default();
            prior.extend(needs);
            *prior = crate::types::minimal_requirements(std::mem::take(prior));
        }
    }
    Err(InferError {
        kind: InferErrorKind::TypeError,
        start: 0,
        end: 0,
        message: "nominal contextual evidence inference did not stabilize within the pass limit"
            .into(),
        expected: None,
        actual: None,
        constraint: None,
    })
}

fn infer_once(
    p: &Program,
    resolver: &Resolution,
    provisional: &ContextRequirements,
) -> R<(InferResult, ContextRequirements)> {
    let e = Engine {
        observation_probes: std::rc::Rc::new(std::cell::Cell::new(65_536)),
        cx: InferCtx::new(),
        relations: relations::Relations::default(),
        result: InferResult {
            syntax: resolver.syntax.clone(),
            program_shape: resolver.program_shape.clone(),
            ..InferResult::default()
        },
        resolver,
        schemas: HashMap::new(),
        schema_scopes: vec![HashMap::new()],
        sums: HashMap::new(),
        nominal_arities: HashMap::new(),
        boundaries: vec![],
        combined_error_defaults: vec![],
        raised_error_types: vec![],
        discarded_results: vec![],
        entry_natural_tail: find_entry_natural_tail(p, resolver),
        entry_boundary: p.entry.as_ref().and_then(|e| {
            if let Expr::Action(_, Some(tail)) = e {
                matches!(
                    tail.as_ref(),
                    Expr::Fallible(..) | Expr::FallibleActionBody(..)
                )
                .then(|| resolver.syntax_id(tail))
                .flatten()
            } else {
                None
            }
        }),
        raise_payload: None,
        saw_result: false,
        start: 0,
        literals: vec![],
        active: None,
        text_render_checks: vec![],
        empty_sequences: vec![],
        empty_dictionaries: vec![],
        phantom_args: vec![],
        explicit_variables: HashSet::new(),
        qualifiers: &p.constraints,
    };
    // The fresh context is empty. Its clone keeps only the shared admission
    // state alive after the engine returns, so optional analysis cannot turn a
    // fatal complexity failure into successful checked metadata.
    let admission = e.cx.clone();
    let outcome = infer_engine(p, resolver, e, provisional);
    if let Some(message) = admission.complexity_error() {
        let (start, end) = outcome.as_ref().err().map_or((0, 0), |e| (e.start, e.end));
        return Err(InferError {
            kind: InferErrorKind::TypeError,
            start,
            end,
            message,
            expected: None,
            actual: None,
            constraint: None,
        });
    }
    outcome
}

fn infer_engine(
    p: &Program,
    resolver: &Resolution,
    mut e: Engine<'_>,
    provisional: &ContextRequirements,
) -> R<(InferResult, ContextRequirements)> {
    let mut env = Env::new();
    e.install_effect_contracts(p)?;
    e.install_standard_errors(&p.imports)?;
    e.schema_headers(&p.defs)?;
    e.install_nominal_contexts(p, provisional)?;
    for group in &resolver.groups {
        e.group(group.iter().map(|i| &p.defs[*i]).collect(), &mut env, false)?;
    }
    let inferred = e.validate_nominal_contexts()?;
    if let Some(entry) = &p.entry {
        e.start = p.entry_start.unwrap_or(0);
        let pos = e.literals.len();
        e.expr(&env, entry, None, false)?;
        e.settle_relations()?;
        e.hint_relation_literals(pos)?;
        e.default_literals(pos)?;
    }
    e.finish_relations()?;
    e.finish_text_render_checks()?;
    e.default_combined_errors(0, std::iter::empty(), &env)?;
    for (t, start, end) in &e.discarded_results {
        let ty = e.resolve(t)?;
        let message = match ty {
            Type::Result(..) if e.saw_result => "result-valued statement would discard a failure; propagate, recover, or bind its result",
            Type::ApplyCtor(..) => "statement could discard a failure from an abstract constructor; use or explicitly bind its result",
            _ => continue,
        };
        return Err(InferError {
            kind: InferErrorKind::TypeError,
            start: *start,
            end: *end,
            expected: None,
            actual: None,
            constraint: None,
            message: message.into(),
        });
    }
    if e.saw_result {
        let quantified = e
            .result
            .bindings
            .values()
            .flat_map(|sc| sc.vars.iter().copied())
            .collect::<HashSet<_>>();
        visit_inference_exprs(p, |ex| {
            if let Some(t @ (Type::Var(_) | Type::Result(..) | Type::ApplyCtor(..))) =
                e.result.type_of(ex)
            {
                let t = e.resolve(t)?;
                if matches!(t, Type::Result(..))
                    && e.free_vars(&t).iter().any(|id| !quantified.contains(id))
                {
                    let at = resolver.offset(ex).unwrap_or(0);
                    let span = resolver.span(ex).unwrap_or(at..at);
                    return Err(InferError {
                        kind: InferErrorKind::TypeError,
                        start: span.start,
                        end: span.end,
                        expected: None,
                        actual: None,
                        constraint: None,
                        message: "ambiguous fallible result: annotate the success and error types"
                            .into(),
                    });
                }
            }
            Ok(())
        })?;
    }
    let ambiguities = [
        (
            &e.empty_sequences,
            "empty sequence has an ambiguous element type; add an annotation",
        ),
        (
            &e.empty_dictionaries,
            "empty dictionary has ambiguous key or value types; add an annotation",
        ),
        (
            &e.phantom_args,
            "ambiguous phantom record parameter; annotate the record type",
        ),
    ];
    for (occurrences, message) in ambiguities {
        for (ty, start, end) in occurrences {
            if e.free_vars(ty)
                .iter()
                .any(|id| !e.explicit_variables.contains(id))
            {
                return Err(InferError {
                    kind: InferErrorKind::TypeError,
                    start: *start,
                    end: *end,
                    expected: None,
                    actual: None,
                    constraint: None,
                    message: message.into(),
                });
            }
        }
    }
    if let Some(message) = e.cx.complexity_error() {
        return Err(e.err(message));
    }
    let expansion_error = |message| InferError {
        kind: InferErrorKind::TypeError,
        start: e.start,
        end: e.start,
        message,
        expected: None,
        actual: None,
        constraint: None,
    };
    for typ in e.result.expressions.values_mut() {
        *typ = e.cx.try_resolve(typ).map_err(expansion_error)?;
    }
    for typ in e.result.callees.values_mut() {
        *typ = e.cx.try_resolve(typ).map_err(expansion_error)?;
    }
    for scheme in e.result.bindings.values_mut() {
        scheme.ty = e.cx.try_resolve(&scheme.ty).map_err(expansion_error)?;
        for c in &mut scheme.constraints {
            c.ty = e.cx.try_resolve(&c.ty).map_err(expansion_error)?;
        }
    }
    for op in e.result.operations.values_mut() {
        if let Operation::Numeric { result, .. } = op {
            *result = e.cx.try_resolve(result).map_err(expansion_error)?;
        }
    }
    for (name, row) in std::mem::take(&mut e.schemas) {
        let Type::Record(row) =
            e.cx.try_resolve(&Type::Record(row))
                .map_err(expansion_error)?
        else {
            unreachable!()
        };
        e.result.schemas.insert(name, row);
    }
    Ok((e.result, inferred))
}
