//! Verify the compiler image by consuming instructions against admitted HIR,
//! not by running the emitter a second time. Exact structural control flow
//! also proves register initialization: every read consumes a verified
//! formal, global, or completed child; an arm-local register cannot escape
//! except through its case result move.
#[cfg(test)]
mod tests;

use super::{startup::StartupClaim, *};
use crate::{
    hir::{Definition, ExprKind, HirProgram, Target},
    resolve::SymbolId,
    types::Type,
};
use std::collections::HashMap;

mod actio;
mod constructio;
mod exceptio;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StreamClaims {
    None,
    Local,
    ComposedLocalReturned,
}

pub(super) fn module(ir: ExecutionIr<'_>, image: &ExecutableModule) -> Result<(), Error> {
    module_with_startup(ir, image, None)
}

pub(super) fn module_with_startup(
    ir: ExecutionIr<'_>,
    image: &ExecutableModule,
    startup: Option<&VerifiedStartup>,
) -> Result<(), Error> {
    let stream = if startup.is_some() {
        StreamClaims::Local
    } else {
        StreamClaims::None
    };
    module_with_policy(
        ir,
        image,
        startup,
        false,
        stream,
        StartupClaim::Ordinary,
        false,
    )
}

pub(super) fn module_with_stream_startup(
    ir: ExecutionIr<'_>,
    image: &ExecutableModule,
) -> Result<(), Error> {
    let proof = startup::StreamStartup::derive(ir)
        .ok_or_else(|| diagnose(Span::default(), "incorrect startup-only stream image"))?;
    module_with_policy(
        ir,
        image,
        None,
        false,
        StreamClaims::None,
        StartupClaim::Stream(proof),
        false,
    )
}

pub(super) fn module_with_eager_matmul(
    ir: ExecutionIr<'_>,
    image: &ExecutableModule,
) -> Result<(), Error> {
    let proof = startup::MatmulStartup::derive(ir)
        .ok_or_else(|| diagnose(Span::default(), "incorrect strict eager matrix product"))?;
    if !image
        .functions
        .iter()
        .any(|function| function.origin == proof.owner)
    {
        return Err(diagnose(
            Span::default(),
            "missing strict eager matrix product owner",
        ));
    }
    module_with_policy(
        ir,
        image,
        None,
        false,
        StreamClaims::None,
        StartupClaim::Matmul(proof),
        false,
    )
}

pub(super) fn module_with_closed_data(
    ir: ExecutionIr<'_>,
    image: &ExecutableModule,
) -> Result<(), Error> {
    let proof = startup::DataStartup::derive(ir)
        .ok_or_else(|| diagnose(Span::default(), "incorrect numeric data startup image"))?;
    module_with_policy(
        ir,
        image,
        None,
        false,
        StreamClaims::None,
        StartupClaim::ClosedData(proof),
        false,
    )
}

pub(super) fn module_with_literal_rows(
    ir: ExecutionIr<'_>,
    image: &ExecutableModule,
) -> Result<(), Error> {
    let proof = startup::LiteralRowsStartup::derive(ir)
        .ok_or_else(|| diagnose(Span::default(), "incorrect literal rows startup image"))?;
    module_with_policy(
        ir,
        image,
        None,
        false,
        StreamClaims::None,
        StartupClaim::LiteralRows(proof),
        false,
    )
}

#[cfg(test)]
pub(super) fn module_with_local_streams(
    ir: ExecutionIr<'_>,
    image: &ExecutableModule,
) -> Result<(), Error> {
    module_with_policy(
        ir,
        image,
        None,
        false,
        StreamClaims::Local,
        StartupClaim::Ordinary,
        false,
    )
}

pub(super) fn module_with_formals(
    ir: ExecutionIr<'_>,
    image: &ExecutableModule,
) -> Result<(), Error> {
    module_with_policy(
        ir,
        image,
        None,
        true,
        StreamClaims::Local,
        StartupClaim::Ordinary,
        false,
    )
}

pub(super) fn module_with_imported_formals(
    ir: ExecutionIr<'_>,
    image: &ExecutableModule,
    startup: &VerifiedStartup,
) -> Result<(), Error> {
    module_with_policy(
        ir,
        image,
        Some(startup),
        true,
        StreamClaims::Local,
        StartupClaim::Ordinary,
        false,
    )
}

pub(super) fn module_with_seeded_choices(
    ir: ExecutionIr<'_>,
    image: &ExecutableModule,
) -> Result<(), Error> {
    if !image.general_actions() || !image.action_imports.is_empty() {
        return Err(diagnose(Span::default(), "invalid reducer-choice image"));
    }
    module_with_policy(
        ir,
        image,
        None,
        false,
        StreamClaims::Local,
        StartupClaim::Ordinary,
        true,
    )
}

pub(super) fn module_with_composed_local_return(
    ir: ExecutionIr<'_>,
    image: &ExecutableModule,
    startup: &VerifiedStartup,
) -> Result<(), Error> {
    if !image.general_actions() {
        return Err(diagnose(
            Span::default(),
            "invalid composed local-return image",
        ));
    }
    module_with_policy(
        ir,
        image,
        Some(startup),
        false,
        StreamClaims::ComposedLocalReturned,
        StartupClaim::Ordinary,
        false,
    )
}

fn module_with_policy(
    ir: ExecutionIr<'_>,
    image: &ExecutableModule,
    startup: Option<&VerifiedStartup>,
    admit_formals: bool,
    stream_claims: StreamClaims,
    startup_claim: StartupClaim,
    admit_seeded_choices: bool,
) -> Result<(), Error> {
    if image.complete_callables
        && (!image.islands
            || image.entry.is_some()
            || !image.action_imports.is_empty()
            || startup.is_some()
            || !matches!(
                startup_claim,
                StartupClaim::Ordinary | StartupClaim::ClosedData(_)
            ))
    {
        return Err(diagnose(
            Span::default(),
            "invalid complete startup callable claim",
        ));
    }
    if image.startup_claim != startup_claim
        || startup_claim != StartupClaim::Ordinary && (!image.islands || image.general_actions())
    {
        let message = match (&startup_claim, &image.startup_claim) {
            (StartupClaim::Ordinary, StartupClaim::Stream(_)) => {
                "unexpected startup-only stream image"
            }
            (StartupClaim::Ordinary, StartupClaim::ClosedData(_)) => {
                "unexpected numeric data startup image"
            }
            (StartupClaim::Ordinary, StartupClaim::LiteralRows(_)) => {
                "unexpected literal rows startup image"
            }
            (StartupClaim::Ordinary, _) => "unexpected strict eager matrix product",
            (StartupClaim::Stream(_), _) => "incorrect startup-only stream image",
            (StartupClaim::Matmul(_), _) => "incorrect strict eager matrix product",
            (StartupClaim::ClosedData(_), _) => "incorrect numeric data startup image",
            (StartupClaim::LiteralRows(_), _) => "incorrect literal rows startup image",
        };
        return Err(diagnose(Span::default(), message));
    }
    image.verify_action_imports(ir, startup)?;
    let strict_action_claims = stream_claims != StreamClaims::None && image.general_actions();
    let mut verifier = Verify::new(ir.program(), image, strict_action_claims)?;
    verifier.local_stream_aliases = stream_claims == StreamClaims::Local && image.general_actions();
    if stream_claims == StreamClaims::ComposedLocalReturned {
        let proof = startup
            .map(|plan| plan.composed_local_return(ir, &image.action_imports))
            .transpose()?
            .flatten()
            .ok_or_else(|| diagnose(Span::default(), "missing composed table publication"))?;
        verifier.stream_formals =
            stream_site::formals::FormalSuppliers::derive_composed_local_return(
                ir.program(),
                &verifier.captura,
                proof,
                &image.action_imports,
            )
            .ok_or_else(|| diagnose(Span::default(), "missing composed local returned stream"))?;
    }
    if verifier.local_stream_aliases && image.action_imports.is_empty() {
        verifier.stream_formals =
            stream_site::formals::FormalSuppliers::derive(ir.program(), &verifier.captura);
        verifier.captured_streams =
            stream_site::captures::ScopedPlans::derive(ir.program(), &verifier.captura);
    } else if verifier.local_stream_aliases {
        let stream = startup
            .map(|plan| plan.stream_import(ir, &image.action_imports))
            .transpose()?
            .flatten();
        if let Some(proof) = stream {
            verifier.stream_formals = stream_site::formals::FormalSuppliers::derive_with_stream(
                ir.program(),
                &verifier.captura,
                proof,
            )
            .ok_or_else(|| diagnose(Span::default(), "missing sealed stream formal consumer"))?;
        }
    }
    verifier.admit_seeded_choices = admit_seeded_choices;
    if admit_formals {
        if !image.general_actions() || image.action_imports.is_empty() != startup.is_none() {
            return Err(diagnose(Span::default(), "invalid callable-formal image"));
        }
        let donors = startup
            .map(|startup| captura::ImportedDonors::checked(ir, startup, &image.action_imports))
            .transpose()?;
        verifier.formal_bindings =
            captura::FormalBindings::derive(ir.program(), &verifier.captura, donors.as_ref())
                .ok_or_else(|| {
                    diagnose(
                        Span::default(),
                        "missing independently proved callable formal",
                    )
                })?;
    }
    verifier.verify()?;
    if image.complete_callables
        && (VerifiedStartup::claim(ir, image)?.is_none()
            || image.code.iter().any(|instruction| {
                matches!(instruction.op, Instruction::Capture(Capture::Pure { .. }))
            }))
    {
        return Err(diagnose(
            Span::default(),
            "complete ordinary image lacks an independently owned startup schedule",
        ));
    }
    let expected_factory_forces = if image.general_actions() {
        let bindings = super::captura::CapturaBindings::new(ir.program(), true);
        super::action::action_force_ownership(ir.program(), image, &bindings).map_err(|span| {
            diagnose(
                span,
                "force has no closed action producer in its verified image",
            )
        })?
    } else {
        (Vec::new(), false)
    };
    if (image.factory_forces.as_slice(), image.dynamic_forces)
        != (
            expected_factory_forces.0.as_slice(),
            expected_factory_forces.1,
        )
    {
        return Err(diagnose(
            Span::default(),
            "local factory force ownership differs from admitted source",
        ));
    }
    if image.islands
        && (image.complete_callables
            || !image.action_imports.is_empty()
            || image.sites.iter().any(|site| {
                matches!(
                    site.callee,
                    Callee::Seeded(_)
                        | Callee::Context(_)
                        | Callee::Stream(_)
                        | Callee::Query(_)
                        | Callee::Traversal(_)
                        | Callee::Map(_)
                        | Callee::NominalMethod(_)
                        | Callee::NominalStructure(_)
                        | Callee::WitnessedContext(_)
                        | Callee::Sort(_)
                        | Callee::WindowMap(_)
                        | Callee::PartialContext(_)
                        | Callee::SequenceApplicative(_)
                        | Callee::DictionaryComprehension(_)
                        | Callee::ContextTraversal(_)
                        | Callee::StructuralFold(_)
                        | Callee::OrderedTraversal(_)
                        | Callee::Numerical(_)
                        | Callee::SeqBind(_)
                        | Callee::Join(_)
                        | Callee::Filter(_)
                        | Callee::SequenceReduction(_)
                        | Callee::Iterate(_)
                        | Callee::DistinctBy(_)
                        | Callee::GroupSummary(_)
                        | Callee::Group(_)
                        | Callee::WindowColumn(_)
                        | Callee::TableSelect(_)
                        | Callee::TableReshape(_)
                        | Callee::Pairwise(_)
                        | Callee::CellMap(_)
                        | Callee::AxisReduction(_)
                        | Callee::DerivedContraction(_)
                        | Callee::MultiInput(_)
                        | Callee::ScalarLift(_)
                        | Callee::RecordUpdate(_)
                        | Callee::Spectral(_)
                        | Callee::CapturedIndirect { .. }
                        | Callee::CapturedChoice(_)
                        | Callee::StagedTuple(_)
                        | Callee::WithEvidence(_)
                )
            }))
    {
        let mut graph = seeded_graph::SeededGraph::new(image.functions.len());
        for (owner, function) in image.functions.iter().enumerate() {
            let body = &image.code[function.start.0 as usize..function.end.0 as usize];
            for instruction in body {
                if let Instruction::Call { site, .. } = instruction.op {
                    graph.observe(owner, image.sites[site.0 as usize].callee);
                }
            }
        }
        if image.complete_callables && graph.has_legacy_demand()
            || image.general_actions()
                && (graph.unsafe_dynamic_action_image()
                    || !image.action_imports.is_empty() && graph.has_legacy_demand())
        {
            return Err(diagnose(
                Span::default(),
                "verified callback image can reach an unowned deferred native callback",
            ));
        }
        let bad = graph.unsafe_seeded_owners().next();
        if let Some(bad) = bad {
            let root = image.code[image.functions[bad].start.0 as usize].source;
            return Err(diagnose(
                ir.program().node(root).span,
                "seeded owner can reach a deferred native callback",
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Owner<'a> {
    origin: Origin,
    body: ExprId,
    formals: &'a [SymbolId],
}

struct Verify<'a> {
    source: &'a HirProgram,
    image: &'a ExecutableModule,
    owners: Vec<Owner<'a>>,
    globals: HashMap<SymbolId, GlobalSlot>,
    callables: HashMap<SymbolId, FunctionId>,
    captura: captura::CapturaBindings,
    local_stream_aliases: bool,
    stream_formals: stream_site::formals::FormalSuppliers,
    captured_streams: stream_site::captures::ScopedPlans,
    formal_bindings: captura::FormalBindings,
    admit_seeded_choices: bool,
    strict_action_claims: bool,
    call_evidence: call_evidence::CallEvidence,
    bodies: HashMap<ExprId, FunctionId>,
    actions: HashMap<ExprId, FunctionId>,
    callable_types: HashMap<&'a Type, Ty>,
    whole_types: HashMap<&'a Type, Ty>,
    pc: usize,
    constant: usize,
    literal_bytes: usize,
    site: usize,
    evidence_scopes: Option<evidence_scope::EvidenceScopes>,
    constructor_scopes: Option<constructor_evidence::ConstructorScopes>,
}

struct Frame<'a> {
    owner: Owner<'a>,
    info: &'a Function,
    next_register: usize,
    root_locals: HashMap<SymbolId, (u16, Ty)>,
    root_locals_frame: bool,
    checking_root_tail: bool,
    recovery_handler: Option<ExprId>,
    boundaries: Vec<ExprId>,
}

impl<'a> Verify<'a> {
    fn checked_stream_site(&self, owner: Owner<'_>, id: ExprId) -> Option<StreamSite> {
        StreamSite::admit(
            self.source,
            id,
            &self.captura,
            |body| {
                let function = *self.bodies.get(&body)?;
                let code = self.image.functions.get(function.0 as usize)?;
                (code.arity == 1
                    && code.variables.is_empty()
                    && self.image.capture_heads(function).next().is_none())
                .then_some(function)
            },
            self.local_stream_aliases,
            &self.stream_formals,
            self.captured_streams
                .callback_at(Some((owner.origin, owner.body)), id),
        )
        .or_else(|| {
            self.image
                .generic_calls()
                .then(|| StreamSite::admit_generic(self.source, id))
                .flatten()
        })
    }

    fn new(
        source: &'a HirProgram,
        image: &'a ExecutableModule,
        strict_action_claims: bool,
    ) -> Result<Self, Error> {
        let invalid = |message| diagnose(Span::default(), message);
        if source.arena.len() > MAX_NODES
            || source.groups.len() > MAX_NODES
            || image.code.len() > MAX_CODE
            || image.functions.len() > MAX_NODES + 1
            || image.callable_types.len() > MAX_CALLABLE_TYPES
            || image.whole_types.len() > MAX_WHOLE_TYPES
            || !image.islands && !image.whole_types.is_empty()
            // A checked source arm can also have an independently owned
            // entry, duplicating its descriptors in separate code ranges.
            // Every pool entry must still be consumed by an instruction.
            || image.constants.len() > image.code.len()
            || image.sites.len() > image.code.len()
            || !image.islands
                && source
                    .early_callables()
                    .is_some_and(|early| !early.positions.is_empty())
        {
            return Err(invalid("unsupported module dimensions or startup"));
        }
        if image.types != SCALARS
            || image.sources.len() != source.arena.len()
            || image
                .sources
                .iter()
                .zip(&source.arena)
                .any(|(m, h)| m.span != h.span || m.syntax != h.source_id)
        {
            return Err(invalid("type or provenance table mismatch"));
        }

        let mut callable_types = HashMap::new();
        for (index, signature) in image.callable_types.iter().enumerate() {
            let id =
                Ty::Callable(u16::try_from(index).map_err(|_| invalid("too many callable types"))?);
            if !callable_type(signature) || callable_types.insert(signature, id).is_some() {
                return Err(invalid("unsupported or duplicate callable type"));
            }
        }
        // A rejected startup candidate can leave an inert type descriptor.
        // Only an independently verified startup owner may use this allowance.
        let has_startup = image.islands && !image.general_actions();
        let mut whole_types = HashMap::new();
        for (index, ty) in image.whole_types.iter().enumerate() {
            if !(image.admits_whole_type(ty, strict_action_claims)
                || has_startup && image.startup_claim.register_type(ty))
                || whole_types.insert(ty, Ty::Whole(index as u16)).is_some()
            {
                return Err(invalid("unsupported or duplicate whole register type"));
            }
        }
        let captura = captura::CapturaBindings::new(source, image.islands);
        let mut result = Self {
            source,
            image,
            owners: Vec::new(),
            globals: HashMap::new(),
            callables: HashMap::new(),
            local_stream_aliases: false,
            stream_formals: Default::default(),
            captured_streams: Default::default(),
            formal_bindings: captura::FormalBindings::default(),
            admit_seeded_choices: false,
            strict_action_claims,
            call_evidence: if image.generic_calls() {
                call_evidence::CallEvidence::admit(
                    source,
                    !image.action_imports.is_empty(),
                    strict_action_claims || image.complete_callables,
                )
                .ok_or_else(|| invalid("unproved lexical callable evidence"))?
            } else {
                Default::default()
            },
            bodies: HashMap::new(),
            actions: HashMap::new(),
            callable_types,
            whole_types,
            pc: 0,
            constant: 0,
            literal_bytes: 0,
            site: 0,
            evidence_scopes: if image.generic_calls() {
                Some(
                    evidence_scope::EvidenceScopes::derive(source, &captura)
                        .ok_or_else(|| invalid("unproved source lexical type-evidence scopes"))?,
                )
            } else {
                None
            },
            captura,
            constructor_scopes: None,
        };
        let empty_query_callbacks = result.evidence_scopes.as_ref().map_or(
            &[][..],
            evidence_scope::EvidenceScopes::empty_query_callbacks,
        );
        if image.empty_query_callbacks != empty_query_callbacks {
            return Err(invalid("unproved empty query callback links"));
        }
        let empty_query_joins = result
            .evidence_scopes
            .as_ref()
            .map_or(&[][..], evidence_scope::EvidenceScopes::empty_query_joins);
        if image.empty_query_joins != empty_query_joins {
            return Err(invalid("unproved symbolic query joins"));
        }
        let ordinary_query_links = result.evidence_scopes.as_ref().map_or(
            &[][..],
            evidence_scope::EvidenceScopes::ordinary_query_links,
        );
        if image.ordinary_query_links != ordinary_query_links {
            return Err(invalid("unproved ordinary query branches"));
        }
        if image.generic_calls() {
            result.constructor_scopes = Some(
                constructor_evidence::ConstructorScopes::derive(
                    source,
                    &result
                        .evidence_scopes
                        .as_ref()
                        .expect("complete scopes")
                        .parents,
                    strict_action_claims || image.complete_callables,
                )
                .ok_or_else(|| invalid("unproved source constructor-evidence scopes"))?,
            );
        }
        if image.islands {
            result.verify_island_owners()?;
            return Ok(result);
        }
        if source.groups.len() != image.groups.len() {
            return Err(invalid("startup group count mismatch"));
        }
        for (group, (defs, range)) in source.groups.iter().zip(&image.groups).enumerate() {
            if range.first.0 as usize != result.owners.len() {
                return Err(invalid("misordered startup group"));
            }
            for (slot, def) in defs.iter().enumerate() {
                result.verify_definition(def, group, slot)?;
            }
            if range.end.0 as usize != result.owners.len() {
                return Err(invalid("invalid startup group extent"));
            }
        }
        if result.globals.len() != image.globals.len() {
            return Err(invalid("unowned global initializer"));
        }

        match (source.entry, image.entry) {
            (None, None) => {}
            (Some(body), Some(Entry::Reference(entry)))
                if body == entry
                    && !result.owners.is_empty()
                    && reference_entry(source.node(body)) => {}
            (Some(root), Some(Entry::ClosedAction { scope, tail })) => {
                let root_index = result.owners.len();
                if root != scope || tail.0 as usize != root_index {
                    return Err(invalid("closed action cannot claim a foreign root"));
                }
                let root = source.node(root);
                let (
                    Type::Action(expected),
                    ExprKind::Block {
                        suspended: true,
                        steps,
                        tail: Some(body),
                    },
                ) = (&root.ty, &root.kind)
                else {
                    return Err(invalid("closed root does not name a plain suspension"));
                };
                let function = image
                    .functions
                    .get(root_index)
                    .ok_or_else(|| invalid("missing closed root tail"))?;
                let closed = result.globals.is_empty()
                    && matches!(expected.as_ref(), Type::Prim(Prim::N | Prim::Unit));
                // Declaration ownership, scheme agreement and global order
                // are verified above. A full root can only use startup's
                // independently claimable scalar initializer cohort.
                let value = scalar_value_root(steps, expected)
                    && image.globals.iter().all(|id| {
                        image
                            .functions
                            .get(id.0 as usize)
                            .is_some_and(|def| matches!(def.result, Ty::Scalar(_)))
                    });
                if steps.len() > MAX_ROOT_LOCALS
                    || !steps.is_empty() && function.registers.len() > MAX_ROOT_LOCAL_REGISTERS
                    || !closed && !value
                    || source.node(*body).ty != **expected
                    || function.origin != (Origin::RootActionTail { scope })
                    || function.arity != 0
                    || !function.variables.is_empty()
                    || Some(function.result) != scalar(expected)
                {
                    return Err(invalid("closed root tail owner or signature mismatch"));
                }
                // The instruction walk separately verifies authored
                // definition order, slot readiness and the tail body.
                result.owners.push(Owner {
                    origin: function.origin,
                    body: *body,
                    formals: &[],
                });
                // Derive the nested owner from the admitted source, not
                // from the emitter's function ordering or operand encoding.
                for step in steps {
                    let (definition, _) = root_local_definition(source, scope, step)
                        .ok_or_else(|| invalid("unsupported definition in closed root"))?;
                    let Some((body, ty)) = nested_action_body(source, definition.body) else {
                        continue;
                    };
                    if result.owners.len() != root_index + 1 {
                        return Err(invalid("a root can own only one nested suspension"));
                    }
                    let nested = image
                        .functions
                        .get(root_index + 1)
                        .ok_or_else(|| invalid("missing nested action body"))?;
                    let origin = Origin::NestedActionBody {
                        scope: definition.body,
                    };
                    if nested.origin != origin
                        || nested.arity != 0
                        || !nested.variables.is_empty()
                        || nested.result != ty
                        || root_index == 0
                            && nested.register_count()
                                > MAX_ROOT_LOCAL_REGISTERS - function.register_count()
                    {
                        return Err(invalid(
                            "nested action body owner, signature or scratch bound mismatch",
                        ));
                    }
                    result.owners.push(Owner {
                        origin,
                        body,
                        formals: &[],
                    });
                }
            }
            (Some(body), Some(Entry::Scalar(entry))) if entry.0 as usize == result.owners.len() => {
                let function = image
                    .functions
                    .get(entry.0 as usize)
                    .ok_or_else(|| invalid("missing entry function"))?;
                if function.origin != Origin::Entry
                    || function.arity != 0
                    || Some(function.result) != scalar(&source.node(body).ty)
                {
                    return Err(invalid("entry function signature mismatch"));
                }
                result.owners.push(Owner {
                    origin: Origin::Entry,
                    body,
                    formals: &[],
                });
            }
            _ => return Err(invalid("entry function does not belong to the source")),
        }
        if result.owners.len() != image.functions.len() {
            return Err(invalid("unowned executable function"));
        }
        Ok(result)
    }

    fn verify_island_owners(&mut self) -> Result<(), Error> {
        let invalid = |message| diagnose(Span::default(), message);
        if !self.image.groups.is_empty()
            || !self.image.globals.is_empty()
            || self.image.entry.is_some() && !self.image.general_actions()
            || !self.image.callable_types.is_empty()
            || self.image.functions.is_empty()
        {
            return Err(invalid("invalid executable island table"));
        }
        let mut seen = std::collections::HashSet::new();
        for (index, function) in self.image.functions.iter().enumerate() {
            if let Origin::ActionBody { scope } = function.origin {
                self.verify_action_owner(scope, FunctionId(index as u32), function)?;
                self.owners.push(Owner {
                    origin: function.origin,
                    body: scope,
                    formals: &[],
                });
                continue;
            }
            if let Origin::MatchArm { scope, arm } | Origin::RecoveryArm { scope, arm } =
                function.origin
            {
                let node = self
                    .source
                    .arena
                    .get(scope.0)
                    .ok_or_else(|| invalid("invalid control arm scope owner"))?;
                let position = arm as usize;
                let body = match (function.origin, &node.kind) {
                    (Origin::MatchArm { .. }, ExprKind::Match { arms, .. }) => {
                        arms.get(position).map(|arm| arm.body)
                    }
                    (Origin::RecoveryArm { .. }, ExprKind::Recover { result, arms })
                        if matches!(&self.source.node(*result).ty, Type::Result(success, _) if **success == node.ty) =>
                    {
                        arms.get(position).map(|arm| arm.body)
                    }
                    _ => None,
                }
                .ok_or_else(|| invalid("invalid control arm owner or typed recovery input"))?;
                let body_type = &self.source.node(body).ty;
                if body_type != &node.ty
                    || scalar(body_type) != Some(function.result)
                    || function.arity != 0
                    || !function.variables.is_empty()
                {
                    return Err(invalid("invalid scalar control arm signature"));
                }
                if !seen.insert(body) {
                    return Err(invalid("duplicate executable body owner"));
                }
                self.owners.push(Owner {
                    origin: function.origin,
                    body,
                    formals: &[],
                });
                continue;
            }
            if matches!(function.origin, Origin::Initializer { .. }) {
                let def = function
                    .origin
                    .definition(self.source)
                    .ok_or_else(|| invalid("startup owner is not an eager root definition"))?;
                let body = def.body;
                if self.image.general_actions()
                    || !seen.insert(body)
                    || function.arity != 0
                    || !function.variables.is_empty()
                    || !startup::initializer_signature(
                        self.source,
                        def,
                        self.image.complete_callables,
                        || {
                            self.evidence_scopes
                                .as_ref()
                                .is_some_and(|scopes| scopes.retained_query_bundle(def.body))
                        },
                    )
                    || !startup::initializer_value(
                        ExecutionIr::from_prepared(self.source),
                        function.origin,
                        def,
                        &self.image.startup_claim,
                        || {
                            self.image.complete_callables
                                && self.evidence_scopes.as_ref().is_some_and(|scopes| {
                                    scopes.register_template(self.source, def.body)
                                })
                        },
                    )
                    || scalar(&def.scheme.ty)
                        .or_else(|| self.whole_types.get(&def.scheme.ty).copied())
                        != Some(function.result)
                {
                    return Err(invalid(
                        "startup owner or its closed result signature differs",
                    ));
                }
                self.owners.push(Owner {
                    origin: function.origin,
                    body,
                    formals: &[],
                });
                continue;
            }
            let (body, formals, declared, symbol) = match function.origin {
                Origin::Anonymous(expr) => {
                    let node = self
                        .source
                        .arena
                        .get(expr.0)
                        .ok_or_else(|| invalid("invalid anonymous owner"))?;
                    let ExprKind::Closure { formals, body } = &node.kind else {
                        return Err(invalid("anonymous executable owner is not a closure"));
                    };
                    (*body, formals.as_slice(), &node.ty, None)
                }
                origin => {
                    let def = origin
                        .definition(self.source)
                        .ok_or_else(|| invalid("invalid lexical callable owner"))?;
                    if def
                        .scheme
                        .constraints
                        .iter()
                        .any(|witness| witness.class != crate::types::Class::Applicative)
                        && !(self.image.generic_calls()
                            && constructor_evidence::definition(def).is_some())
                        && !((self.strict_action_claims || self.image.complete_callables)
                            && scalar_evidence::definition(def))
                        || !(def.scheme.row_lacks.is_empty()
                            || (self.strict_action_claims || self.image.complete_callables)
                                && checked_row_contract(
                                    self.source,
                                    def,
                                    self.evidence_scopes.as_ref(),
                                ))
                        || self.source.shape_contracts(def.symbol).is_some()
                            && shape_call::shaped_declaration(
                                self.source,
                                origin,
                                self.strict_action_claims || self.image.complete_callables,
                            )
                            .is_none()
                        || !self.strict_action_claims
                            && !self.image.complete_callables
                            && self
                                .source
                                .action_effect_contracts()
                                .contains_key(&def.symbol)
                    {
                        return Err(invalid("unsupported island callable contract"));
                    }
                    (
                        def.body,
                        def.formals.as_slice(),
                        &def.scheme.ty,
                        Some(def.symbol),
                    )
                }
            };
            if !seen.insert(body) {
                return Err(invalid("duplicate executable body owner"));
            }
            let (inputs, result, variables) =
                island_signature(declared, formals.len(), self.image.generic_calls(), |ty| {
                    self.image
                        .admits_whole_type(ty, self.strict_action_claims)
                        .then(|| self.whole_types.get(ty).copied())
                        .flatten()
                })
                .ok_or_else(|| invalid("unsupported island callable signature"))?;
            if function.result != result
                || usize::from(function.arity) != formals.len()
                || !function.registers.starts_with(&inputs)
                || *function.variables != variables
                || function.constructor_variables.as_ref()
                    != if self.image.generic_calls() {
                        constructor_evidence::heads(declared)
                    } else {
                        Vec::new()
                    }
            {
                return Err(invalid(
                    "island formal, result or compact evidence mismatch",
                ));
            }
            let function_id = FunctionId(index as u32);
            if let Some(symbol) = symbol {
                self.callables.insert(symbol, function_id);
            }
            self.bodies.insert(body, function_id);
            self.owners.push(Owner {
                origin: function.origin,
                body,
                formals,
            });
        }
        if self.image.general_actions() {
            self.verify_action_coverage()?;
        } else if self.image.complete_callables {
            self.verify_callable_coverage()?;
        }
        Ok(())
    }

    fn nested_owner(&self) -> Option<(FunctionId, Origin)> {
        let (_, tail) = self.image.closed_root_action()?;
        let index = tail.0.checked_add(1)? as usize;
        let origin = self.owners.get(index)?.origin;
        matches!(origin, Origin::NestedActionBody { .. })
            .then_some((FunctionId(index as u32), origin))
    }

    fn frame_type(&self, ty: &Type, frame: &Frame<'_>, local_template: bool) -> Option<Ty> {
        if self.image.generic_calls()
            && constructor_evidence::heads(ty)
                .iter()
                .any(|head| frame.info.constructor(*head).is_none())
        {
            return None;
        }
        if self.image.generic_calls()
            && !available_signature_evidence(ty, &frame.info.variables, &frame.info.inherited)
            && !local_template
            && !startup::initializer_template_register(self.source, frame.owner.origin, ty)
        {
            return None;
        }
        if self.image.islands {
            return scalar(ty).or_else(|| match ty {
                Type::Never => Some(Ty::Never),
                Type::Var(id)
                    if available_signature_evidence(
                        ty,
                        &frame.info.variables,
                        &frame.info.inherited,
                    ) =>
                {
                    Some(Ty::Variable(*id))
                }
                _ if self.image.admits_whole_type(ty, self.strict_action_claims)
                    || matches!(frame.owner.origin, Origin::Initializer { .. })
                        && self.image.startup_claim.register_type(ty) =>
                {
                    self.whole_types.get(ty).copied()
                }
                _ => None,
            });
        }
        if frame.root_locals_frame {
            if let Some(ty) = scalar_result(ty) {
                return Some(ty);
            }
        }
        if frame.root_locals_frame && self.nested_owner().is_some() {
            if let Some(ty) = suspension_type(ty) {
                return Some(ty);
            }
        }
        self.ty(ty)
    }

    fn ty(&self, ty: &Type) -> Option<Ty> {
        scalar(ty).or_else(|| self.callable_types.get(ty).copied())
    }

    fn verify_definition(
        &mut self,
        def: &'a Definition,
        group: usize,
        slot: usize,
    ) -> Result<(), Error> {
        let invalid = |message| diagnose(def.span, message);
        if !def.scheme.vars.is_empty()
            || !def.scheme.constraints.is_empty()
            || !def.scheme.row_lacks.is_empty()
            || self.source.shape_contracts(def.symbol).is_some()
            || self
                .source
                .action_effect_contracts()
                .contains_key(&def.symbol)
        {
            return Err(invalid("non-scalar declaration contract"));
        }
        let number = self.owners.len();
        let function = self
            .image
            .functions
            .get(number)
            .ok_or_else(|| invalid("missing declaration function"))?;
        let origin = Origin::Named {
            group: group as u32,
            slot: slot as u32,
        };
        if function.origin != origin || usize::from(function.arity) != def.formals.len() {
            return Err(invalid(
                "function does not match declaration ownership or arity",
            ));
        }
        let mut signature = &def.scheme.ty;
        for i in 0..def.formals.len() {
            let Type::Fun(input, rest) = signature else {
                return Err(invalid("invalid scalar declaration signature"));
            };
            if scalar(input).is_none_or(|p| function.registers.get(i) != Some(&p)) {
                return Err(invalid("formal register type mismatch"));
            }
            signature = rest;
        }
        let result = if def.formals.is_empty() {
            self.ty(signature)
        } else {
            scalar(signature)
        };
        if Some(function.result) != result {
            return Err(invalid("function result type mismatch"));
        }
        let id = FunctionId(number as u32);
        if def.formals.is_empty() {
            let position = self.globals.len();
            if self.image.globals.get(position) != Some(&id) {
                return Err(invalid("incorrect global initializer owner"));
            }
            self.globals.insert(def.symbol, GlobalSlot(position as u32));
        } else {
            self.callables.insert(def.symbol, id);
        }
        self.owners.push(Owner {
            origin,
            body: def.body,
            formals: &def.formals,
        });
        Ok(())
    }

    fn verify(mut self) -> Result<(), Error> {
        for i in 0..self.owners.len() {
            let owner = self.owners[i];
            let info = &self.image.functions[i];
            let invalid = |message| diagnose(self.source.node(owner.body).span, message);
            let inherited = self
                .evidence_scopes
                .as_ref()
                .map(|scopes| {
                    scopes.inherited(
                        owner.body,
                        matches!(
                            owner.origin,
                            Origin::Named { .. } | Origin::Scoped { .. } | Origin::Anonymous(_)
                        ),
                        self.strict_action_claims || self.image.complete_callables,
                    )
                })
                .unwrap_or_else(|| Some(Vec::new()))
                .ok_or_else(|| invalid("invalid inherited type-evidence owner"))?;
            if info.inherited.as_ref() != inherited {
                return Err(invalid("inherited type-evidence provenance mismatch"));
            }
            let (constructors, inherited_constructors) = self
                .constructor_scopes
                .as_ref()
                .map(|scopes| {
                    scopes.authority(
                        owner.body,
                        matches!(
                            owner.origin,
                            Origin::Named { .. } | Origin::Scoped { .. } | Origin::Anonymous(_)
                        ),
                    )
                })
                .unwrap_or_else(|| Some((Vec::new(), Vec::new())))
                .ok_or_else(|| invalid("invalid constructor-evidence source owner"))?;
            if info.constructors.as_ref() != constructors
                || info.inherited_constructors.as_ref() != inherited_constructors
            {
                return Err(invalid("constructor-evidence provenance mismatch"));
            }
            if self.image.generic_calls()
                && info
                    .registers
                    .iter()
                    .filter_map(|ty| self.image.checked_type(*ty))
                    .any(|ty| {
                        constructor_evidence::heads(&ty)
                            .iter()
                            .any(|head| info.constructor(*head).is_none())
                    })
            {
                return Err(invalid("constructor slot lacks source authority"));
            }
            let end = info.end.0 as usize;
            if info.origin != owner.origin
                || (!self.image.islands && !info.variables.is_empty())
                || self.pc != info.start.0 as usize
                || end <= self.pc
                || end > self.image.code.len()
            {
                return Err(invalid("overlapping or invalid function instruction range"));
            }
            let mut frame = Frame {
                owner,
                info,
                next_register: owner.formals.len(),
                root_locals: HashMap::new(),
                root_locals_frame: false,
                checking_root_tail: false,
                recovery_handler: None,
                boundaries: Vec::new(),
            };
            if let Origin::RootActionTail { scope } = owner.origin {
                let ExprKind::Block { steps, .. } = &self.source.node(scope).kind else {
                    return Err(invalid("missing checked root block"));
                };
                frame.root_locals_frame = !steps.is_empty();
                for step in steps {
                    let (definition, slot) = root_local_definition(self.source, scope, step)
                        .ok_or_else(|| invalid("unsupported definition in closed root"))?;
                    let span = definition.span;
                    self.expect(
                        definition.body,
                        &frame,
                        Instruction::PrepareRootLocal { slot, span },
                    )?;
                    let value = self.expression(definition.body, &mut frame, 0, None)?;
                    self.expect(
                        definition.body,
                        &frame,
                        Instruction::StoreRootLocal {
                            slot,
                            source: value,
                            span,
                        },
                    )?;
                    let ty = self
                        .frame_type(&definition.scheme.ty, &frame, false)
                        .ok_or_else(|| invalid("invalid root binding type"))?;
                    if frame
                        .root_locals
                        .insert(definition.symbol, (slot, ty))
                        .is_some()
                    {
                        return Err(invalid("duplicate root binding"));
                    }
                }
                frame.checking_root_tail = true;
            }
            let result = if let Origin::ActionBody { scope } = owner.origin {
                self.verify_action_body(scope, &mut frame)?
            } else {
                self.expression(owner.body, &mut frame, 0, None)?
            };
            let returned = info.registers.get(usize::from(result.0));
            let equivalent_return = self.image.generic_calls()
                && returned
                    .and_then(|returned| self.image.checked_type(*returned))
                    .zip(self.image.checked_type(info.result))
                    .is_some_and(|(returned, declared)| equivalent_type(&returned, &declared));
            if returned != Some(&info.result) && !equivalent_return {
                return Err(invalid("function return register type mismatch"));
            }
            self.expect(owner.body, &frame, Instruction::Return(result))?;
            if self.pc != end || frame.next_register != info.registers.len() {
                return Err(invalid("unowned instruction or register in function"));
            }
        }
        if !self.formal_bindings.suppliers_verified() {
            return Err(diagnose(
                Span::default(),
                "unverified callable-formal supplier",
            ));
        }
        if !self.stream_formals.verified() {
            return Err(diagnose(
                Span::default(),
                "unverified stream-formal supplier",
            ));
        }
        if self.pc != self.image.code.len()
            || self.constant != self.image.constants.len()
            || self.site != self.image.sites.len()
        {
            return Err(diagnose(
                Span::default(),
                "unowned instruction, constant or call site",
            ));
        }
        Ok(())
    }

    fn query_site(&self, source: ExprId) -> Option<QuerySite> {
        if let Some(plan) = self
            .evidence_scopes
            .as_ref()
            .filter(|_| self.strict_action_claims || self.image.complete_callables)
            .and_then(|scopes| scopes.empty_query_terminal(source))
        {
            return QuerySite::admit_empty_plan(self.source, source, plan);
        }
        QuerySite::admit(
            self.source,
            source,
            &self.captura,
            self.image.query_window_lane(),
            |body| {
                let function = *self.bodies.get(&body)?;
                let code = self.image.functions.get(function.0 as usize)?;
                (code.arity == 1
                    && code.variables.is_empty()
                    && self.image.capture_heads(function).next().is_none())
                .then_some(function)
            },
        )
        .or_else(|| {
            self.image
                .generic_calls()
                .then(|| QuerySite::admit_generic(self.source, source))
                .flatten()
        })
    }

    fn take(&mut self, id: ExprId, frame: &Frame<'_>) -> Result<&'a Instruction, Error> {
        let invalid = |message| diagnose(self.source.node(id).span, message);
        if self.pc >= frame.info.end.0 as usize {
            return Err(invalid("instruction outside its function"));
        }
        let located = &self.image.code[self.pc];
        if located.source != id {
            return Err(invalid("instruction source/operand order mismatch"));
        }
        self.pc += 1;
        Ok(&located.op)
    }

    fn expect(&mut self, id: ExprId, frame: &Frame<'_>, op: Instruction) -> Result<(), Error> {
        if self.take(id, frame)? != &op {
            return Err(diagnose(
                self.source.node(id).span,
                "unexpected or ill-typed instruction",
            ));
        }
        Ok(())
    }

    fn expression(
        &mut self,
        id: ExprId,
        frame: &mut Frame<'_>,
        depth: usize,
        assigned: Option<Reg>,
    ) -> Result<Reg, Error> {
        let node = self.source.node(id);
        let invalid = |message| diagnose(node.span, message);
        if (self.strict_action_claims || self.image.complete_callables)
            && self
                .evidence_scopes
                .as_ref()
                .is_some_and(|scopes| scopes.requires_table_layout_proof(self.source, id))
        {
            return Err(invalid("unverified use of a table with unresolved columns"));
        }
        let initializer = matches!(frame.owner.origin, Origin::Initializer { .. });
        let local_template = (self.strict_action_claims || self.image.complete_callables)
            && self
                .evidence_scopes
                .as_ref()
                .is_some_and(|scopes| scopes.register_template(self.source, id));
        if initializer
            && !local_template
            && !startup::may_evaluate(
                ExecutionIr::from_prepared(self.source),
                frame.owner.origin,
                id,
                &self.image.startup_claim,
            )
        {
            return Err(invalid(
                "operation is not an admitted eager initializer expression",
            ));
        }
        let nested = self.nested_owner();
        if depth >= MAX_DEPTH
            || self.image.general_actions() && depth >= MAX_ACTION_IMAGE_DEPTH
            || frame.root_locals_frame && depth >= MAX_ROOT_LOCAL_DEPTH
            || nested.is_some() && depth >= MAX_SUSPENDED_BODY_DEPTH
        {
            return Err(invalid("expression nesting exceeds executable limit"));
        }
        let Some(ty) = self.frame_type(&node.ty, frame, local_template) else {
            return Err(invalid("unsupported value type"));
        };
        let abrupt_aggregate = ty == Ty::Never
            && (self.strict_action_claims || self.image.complete_callables)
            && matches!(
                node.kind,
                ExprKind::Record(_) | ExprKind::Sequence(_) | ExprKind::Dictionary(_)
            );
        if ty == Ty::Never
            && !abrupt_aggregate
            && !matches!(node.kind, ExprKind::Raise { .. } | ExprKind::Pipeline(_))
            && !((self.strict_action_claims || self.image.complete_callables)
                && frame.boundaries.last().is_some_and(|&owner| {
                    table_operand::raises_to_fallible_boundary(self.source, id, owner)
                }))
        {
            return Err(invalid(
                "non-returning slot lacks a checked control transfer",
            ));
        }
        let dest = if let Some(reg) = assigned {
            reg
        } else {
            let reg =
                Reg(u16::try_from(frame.next_register).map_err(|_| invalid("register overflow"))?);
            frame.next_register += 1;
            reg
        };
        if frame.info.registers.get(usize::from(dest.0)) != Some(&ty) {
            return Err(invalid("missing or incorrectly typed destination register"));
        }
        let entry = if frame.recovery_handler == Some(id) {
            Instruction::EnterRecoveryArm
        } else {
            Instruction::Enter
        };
        self.expect(id, frame, entry)?;

        let roundtrip = (self.strict_action_claims || self.image.complete_callables)
            && node.table_schema.is_none()
            && matches!(
                node.kind,
                ExprKind::Call(Target::Builtin(CoreOp::TableFrom), _)
            );
        let table = roundtrip
            .then(|| {
                super::super::kernel_call::tabular_transport::table_roundtrip_source(
                    ExecutionIr::from_prepared(self.source),
                    id,
                )
            })
            .flatten();
        match &node.kind {
            ExprKind::Literal(Literal::String(text)) if self.image.islands => {
                if node.ty != Type::Prim(Prim::S) {
                    return Err(invalid("text literal type mismatch"));
                }
                self.literal_bytes += text.len();
                if self.literal_bytes > MAX_LITERAL_BYTES {
                    return Err(invalid("literal spelling storage exceeds executable limit"));
                }
                self.expect(id, frame, Instruction::Construct(Construct::Text(dest)))?;
            }
            ExprKind::Literal(literal) => {
                let value = ConstId(self.constant as u32);
                let constant = self
                    .image
                    .constants
                    .get(self.constant)
                    .ok_or_else(|| invalid("missing constant"))?;
                if constant.ty != ty || &constant.literal != literal {
                    return Err(invalid("incorrect constant payload or type"));
                }
                self.literal_bytes += literal_bytes(ty, literal)
                    .ok_or_else(|| invalid("incorrect constant representation"))?;
                if self.literal_bytes > MAX_LITERAL_BYTES {
                    return Err(invalid(
                        "constant spelling storage exceeds executable limit",
                    ));
                }
                self.constant += 1;
                self.expect(id, frame, Instruction::Constant { dest, value })?;
            }
            ExprKind::Load(symbol) if frame.root_locals_frame => {
                let (slot, expected) = *frame
                    .root_locals
                    .get(symbol)
                    .ok_or_else(|| invalid("read of an uninitialized or captured root local"))?;
                if expected != ty || !root_local_read(self.source, id, slot) {
                    return Err(invalid("invalid root local slot or type"));
                }
                self.expect(id, frame, Instruction::ReadRootLocal { dest, slot })?;
            }
            ExprKind::Load(symbol) => {
                let (binding, expected) = if let Some(i) =
                    frame.owner.formals.iter().position(|s| s == symbol)
                {
                    (
                        Binding::Formal(Reg(i as u16)),
                        frame.info.registers.get(i).copied(),
                    )
                } else if self.image.islands {
                    (
                        lexical_binding(self.source, frame.owner.origin, frame.owner.body, *symbol),
                        Some(ty),
                    )
                } else {
                    let global = *self
                        .globals
                        .get(symbol)
                        .ok_or_else(|| invalid("invalid lexical access"))?;
                    let init = self.image.globals[global.0 as usize];
                    (
                        Binding::Global(global),
                        Some(self.image.functions[init.0 as usize].result),
                    )
                };
                if expected != Some(ty) {
                    return Err(invalid("invalid lexical access type"));
                }
                self.expect(id, frame, Instruction::Read { dest, binding })?;
            }
            ExprKind::Closure { body, formals } if self.image.islands => {
                let descriptor = self
                    .source
                    .callable_descriptor(*body)
                    .ok_or_else(|| invalid("missing independently admitted closure descriptor"))?;
                if descriptor.body != *body
                    || descriptor.formals.as_ref() != formals
                    || descriptor.declared != node.ty
                {
                    return Err(invalid("wrong closure body, formals or type"));
                }
                self.expect(
                    id,
                    frame,
                    Instruction::Capture(Capture::Make { dest, body: *body }),
                )?;
            }
            ExprKind::Reference(Target::Projection(_))
                if initializer
                    && self
                        .image
                        .startup_claim
                        .join_key_reference(frame.owner.origin, id) =>
            {
                self.expect(id, frame, Instruction::Capture(Capture::JoinKey { dest }))?;
            }
            ExprKind::Reference(Target::Builtin(_))
                if (self.strict_action_claims || self.image.complete_callables)
                    && self.evidence_scopes.as_ref().is_some_and(|scopes| {
                        scopes.empty_table_observer_reference(id)
                            || scopes.empty_table_materializer_reference(id)
                            || scopes.empty_query_reference(id)
                    }) =>
            {
                self.expect(id, frame, Instruction::Capture(Capture::Native { dest }))?;
            }
            ExprKind::Reference(Target::Builtin(_))
                if (self.strict_action_claims || self.image.complete_callables)
                    && self
                        .evidence_scopes
                        .as_ref()
                        .is_some_and(|scopes| scopes.native_template(id)) =>
            {
                self.expect(
                    id,
                    frame,
                    Instruction::Capture(Capture::NativeTemplate { dest }),
                )?;
            }
            ExprKind::Reference(Target::Contextual(_, head))
                if (self.strict_action_claims || self.image.complete_callables)
                    && map_site::lexical_method_reference(node, *head).is_some_and(
                        |evidence| {
                            evidence.supplied_by(|head, required| {
                                frame
                                    .info
                                    .constructor(head)
                                    .is_some_and(|entry| entry.entails(required))
                            })
                        },
                    ) =>
            {
                self.expect(
                    id,
                    frame,
                    Instruction::Capture(Capture::WitnessedMethod { dest, head: *head }),
                )?;
            }
            ExprKind::Reference(Target::Builtin(operation))
                if (self.strict_action_claims
                    || self.image.complete_callables && node.table_schema.is_none())
                    && node.lift_mode.is_none()
                    && node.callee_type.is_none()
                    && (eager_map_reference(*operation, &node.ty)
                        || *operation == CoreOp::ActionMap && action_map_reference(&node.ty)) =>
            {
                self.expect(id, frame, Instruction::Capture(Capture::Native { dest }))?;
            }
            ExprKind::Reference(Target::OrderedContext(..))
                if self.image.generic_calls()
                    && (self.strict_action_claims || self.image.complete_callables)
                    && OrderedTraversalSite::reference_head(self.source, node).is_some_and(
                        |head| {
                            frame.info.constructor(head).is_some_and(|entry| {
                                entry.entails(crate::types::Class::Traversable)
                            })
                        },
                    ) =>
            {
                self.expect(id, frame, Instruction::Capture(Capture::Native { dest }))?;
            }
            ExprKind::Reference(
                Target::Builtin(_)
                | Target::OrderedContext(..)
                | Target::Projection(_)
                | Target::Constructor(_),
            ) if self.image.generic_calls()
                && (map_site::leaf_reference(
                    self.source,
                    id,
                    self.strict_action_claims || self.image.complete_callables,
                    Some(frame.owner.origin),
                    self.evidence_scopes
                        .as_ref()
                        .map(|scopes| (scopes, frame.owner.body)),
                ) || (self.strict_action_claims || self.image.complete_callables)
                    && StructuralFoldSite::reference_head(node).is_some_and(|head| {
                        frame
                            .info
                            .constructor(head)
                            .is_some_and(|entry| entry.entails(crate::types::Class::Foldable))
                    })) =>
            {
                self.expect(id, frame, Instruction::Capture(Capture::Native { dest }))?;
            }
            ExprKind::Reference(Target::NominalContext(role, method))
                if (self.strict_action_claims || self.image.complete_callables)
                    && role.form().is_some() =>
            {
                let function = *self
                    .callables
                    .get(method)
                    .ok_or_else(|| invalid("missing authored contextual reference owner"))?;
                let declaration = self.owners[function.0 as usize].origin;
                if !map_site::nominal_method_reference(self.source, id, declaration, *method) {
                    return Err(invalid("invalid authored contextual reference signature"));
                }
                self.expect(
                    id,
                    frame,
                    Instruction::Capture(Capture::NominalMethod {
                        dest,
                        method: *method,
                        function,
                    }),
                )?;
            }
            ExprKind::Reference(Target::Symbol(symbol)) if self.image.islands => {
                if self.image.generic_calls() {
                    if let Some(function) = self.callables.get(symbol) {
                        let descriptor = self
                            .source
                            .callable_descriptor(self.owners[function.0 as usize].body)
                            .ok_or_else(|| invalid("missing constructor callable descriptor"))?;
                        if !constructor_evidence::heads(&descriptor.declared).is_empty()
                            && !signature_instance_in(
                                (self.strict_action_claims || self.image.complete_callables)
                                    .then_some(self.source),
                                &descriptor.declared,
                                &node.ty,
                            )
                        {
                            return Err(invalid(
                                "constructor callable reference changed its source instance",
                            ));
                        }
                    }
                }
                if !matches!(node.ty, Type::Fun(..))
                    || self
                        .source
                        .lexical_slots()
                        .and_then(|slots| slots.binding(*symbol))
                        .is_none()
                {
                    return Err(invalid("invalid named capture owner"));
                }
                self.expect(
                    id,
                    frame,
                    Instruction::Capture(Capture::Reify {
                        dest,
                        symbol: *symbol,
                    }),
                )?;
            }
            ExprKind::Reference(Target::Symbol(symbol)) if !self.image.islands => {
                let function = *self
                    .callables
                    .get(symbol)
                    .ok_or_else(|| invalid("invalid executable reference target"))?;
                let owner = self.owners[function.0 as usize];
                let Origin::Named { group, slot } = owner.origin else {
                    return Err(invalid("reference owner is not a declaration"));
                };
                let decl = &self.source.groups[group as usize][slot as usize];
                if decl.scheme.ty != node.ty {
                    return Err(invalid("reference type mismatch"));
                }
                self.expect(id, frame, Instruction::Reference { dest, function })?;
            }
            ExprKind::Block {
                suspended: true, ..
            } if self.image.islands && !self.image.general_actions() => {
                self.expect(
                    id,
                    frame,
                    Instruction::Construct(Construct::SuspendInert(dest)),
                )?;
            }
            ExprKind::Block {
                suspended: true, ..
            } if self.image.general_actions() => {
                let function = *self
                    .actions
                    .get(&id)
                    .ok_or_else(|| invalid("suspension has no independently checked owner"))?;
                self.expect(
                    id,
                    frame,
                    Instruction::Action(ActionInstruction::Suspend { dest, function }),
                )?;
            }
            ExprKind::Call(Target::Builtin(CoreOp::Execute), _)
                if (frame.root_locals_frame
                    || matches!(frame.owner.origin, Origin::ActionBody { .. }))
                    && HostLeafSite::admit(self.source, id).is_some() =>
            {
                let site = HostLeafSite::admit(self.source, id)
                    .ok_or_else(|| invalid("unsupported host leaf contract"))?;
                let bound = if self.image.general_actions() {
                    MAX_ACTION_IMAGE_DEPTH
                } else if nested.is_some() {
                    MAX_SUSPENDED_BODY_DEPTH
                } else {
                    MAX_ROOT_LOCAL_DEPTH
                };
                if depth + 1 >= bound {
                    return Err(invalid("host operand exceeds executable depth proof"));
                }
                let operand_type = &self.source.node(site.operand).ty;
                let action_type = match ty {
                    Ty::Whole(_) if self.image.general_actions() => {
                        self.frame_type(operand_type, frame, false)
                    }
                    _ => suspension_type(operand_type),
                }
                .ok_or_else(|| invalid("host leaf has an unsupported action type"))?;
                let action = Reg(u16::try_from(frame.next_register)
                    .map_err(|_| invalid("host action register overflow"))?);
                if frame.info.registers.get(frame.next_register) != Some(&action_type) {
                    return Err(invalid("invalid typed host action register"));
                }
                frame.next_register += 1;
                self.expect(site.operand, frame, Instruction::Enter)?;
                self.expect(
                    site.operand,
                    frame,
                    Instruction::ConstructHostLeaf { dest: action, site },
                )?;
                self.expect(site.operand, frame, Instruction::Finish(action))?;
                self.expect(id, frame, Instruction::ForceHostLeaf { dest, action, site })?;
            }
            ExprKind::Call(Target::Builtin(CoreOp::Execute), args)
                if self.image.general_actions() =>
            {
                let [operand] = args.as_slice() else {
                    return Err(invalid("force requires one operand"));
                };
                if !matches!(frame.owner.origin, Origin::ActionBody { .. })
                    || !action_force_type(self.source, id, *operand, self.strict_action_claims)
                {
                    return Err(invalid(
                        "force does not own its lexical effect scope or exact payload",
                    ));
                }
                let action = self.expression(*operand, frame, depth + 1, None)?;
                self.expect(
                    id,
                    frame,
                    Instruction::Action(ActionInstruction::Force { dest, action }),
                )?;
            }
            ExprKind::Block {
                suspended: true, ..
            } if frame.root_locals_frame && depth == 0 => {
                if nested.map(|(_, origin)| origin) != Some(Origin::NestedActionBody { scope: id })
                    || frame.checking_root_tail
                    || suspension_type(&node.ty) != Some(ty)
                {
                    return Err(invalid(
                        "suspension does not name the checked local action owner",
                    ));
                }
                self.expect(
                    id,
                    frame,
                    Instruction::SuspendBlock {
                        dest,
                        function: nested.expect("checked nested owner").0,
                    },
                )?;
            }
            ExprKind::Call(Target::Builtin(CoreOp::Execute), args)
                if frame.root_locals_frame && nested.is_some() =>
            {
                let [source] = args.as_slice() else {
                    return Err(invalid("block force requires exactly one operand"));
                };
                let Ty::Scalar(result) = ty else {
                    return Err(invalid("block force requires a scalar result"));
                };
                let operand = self.source.node(*source);
                let (function, _) = nested.expect("checked nested owner");
                if self.image.functions[function.0 as usize].result != ty
                    || suspension_type(&operand.ty) != Some(Ty::Suspended(result))
                    || !matches!(operand.kind, ExprKind::Load(_))
                    || node.lift_mode.is_some()
                    || !matches!(&node.evidence, Some(Operation::Builtin(name)) if name == "!")
                {
                    return Err(invalid(
                        "force does not read the checked action with its exact result type",
                    ));
                }
                let action = self.expression(*source, frame, depth + 1, None)?;
                self.expect(
                    id,
                    frame,
                    Instruction::ForceBlock {
                        dest,
                        action,
                        function,
                    },
                )?;
            }
            ExprKind::Block {
                suspended: false, ..
            } if self.image.islands => {
                if self.verify_block(id, dest, frame, depth)? {
                    return Ok(dest);
                }
            }
            ExprKind::Record(_) | ExprKind::Sequence(_) | ExprKind::Dictionary(_)
                if self.image.islands =>
            {
                if abrupt_aggregate {
                    self.verify_abrupt_aggregate(id, frame, depth)?;
                    return Ok(dest);
                }
                self.verify_aggregate(id, dest, frame, depth)?;
            }
            ExprKind::Call(Target::Constructor(_), _) if self.image.islands => {
                self.verify_variant(id, dest, frame, depth)?;
            }
            ExprKind::Tuple(items) if self.image.islands => {
                let Type::Tuple(types) = &node.ty else {
                    return Err(invalid("tuple result lacks a closed tuple type"));
                };
                if !(structural_type(&node.ty)
                    || (self.strict_action_claims || self.image.complete_callables)
                        && (constructor_evidence::carrier_template(&node.ty)
                            || structural_value_type_in(&node.ty, true, true)))
                    || items.len() != types.len()
                {
                    return Err(invalid(
                        "tuple operands do not match the closed result type",
                    ));
                }
                self.expect(
                    id,
                    frame,
                    Instruction::BeginTuple {
                        width: u16::try_from(items.len())
                            .map_err(|_| invalid("tuple stage count overflow"))?,
                    },
                )?;
                for (&child, expected) in items.iter().zip(types) {
                    if &self.source.node(child).ty != expected {
                        return Err(invalid("tuple operand type mismatch"));
                    }
                    let child = self.expression(child, frame, depth + 1, None)?;
                    self.expect(id, frame, Instruction::PushTuple { child })?;
                }
                self.expect(id, frame, Instruction::FinishTuple { dest })?;
            }
            ExprKind::Call(Target::Projection(field), args) if self.image.islands => {
                let &[child] = args.as_slice() else {
                    return Err(invalid("invalid structural projection arity"));
                };
                let field_slot = structural_projection(
                    Some(self.source),
                    &self.source.node(child).ty,
                    field,
                    &node.ty,
                    self.strict_action_claims || self.image.complete_callables,
                )
                .ok_or_else(|| invalid("invalid structural projection field or result"))?;
                let operand = self.expression(child, frame, depth + 1, None)?;
                self.expect(
                    id,
                    frame,
                    Instruction::Project {
                        dest,
                        operand,
                        field_slot,
                    },
                )?;
            }
            ExprKind::Call(Target::Builtin(CoreOp::ResultSuccess | CoreOp::ResultFailure), _)
                if frame.root_locals_frame =>
            {
                let payload = scalar_result_operand(self.source, id)
                    .ok_or_else(|| invalid("invalid closed scalar Result constructor"))?;
                let payload = self.expression(payload, frame, depth + 1, None)?;
                self.expect(id, frame, Instruction::WrapScalarResult { dest, payload })?;
            }
            ExprKind::Recover { result, arms }
                if frame.root_locals_frame && depth == 0 && frame.checking_root_tail =>
            {
                let handler = scalar_recovery_handler(self.source, id, *result, arms)
                    .ok_or_else(|| invalid("invalid closed wildcard recovery"))?;
                let result = self.expression(*result, frame, depth + 1, None)?;
                let Instruction::RecoverScalarResult {
                    dest: actual_dest,
                    result: actual_result,
                    handler: actual_handler,
                    success,
                } = *self.take(id, frame)?
                else {
                    return Err(invalid("missing verified recovery branch"));
                };
                if (actual_dest, actual_result, actual_handler) != (dest, result, handler) {
                    return Err(invalid(
                        "recovery operand, result or handler owner mismatch",
                    ));
                }
                frame.recovery_handler = Some(handler);
                let source = self.expression(handler, frame, depth + 1, None)?;
                frame.recovery_handler = None;
                if frame.info.registers[usize::from(source.0)] != ty {
                    return Err(invalid("recovery handler result register type mismatch"));
                }
                self.expect(id, frame, Instruction::Move { dest, source })?;
                if success.0 as usize != self.pc {
                    return Err(invalid("success cannot enter the recovery handler"));
                }
                return Ok(dest);
            }
            ExprKind::Call(Target::Contextual(CoreOp::ContextPure, head), args)
                if self.image.islands
                    && (!self.image.generic_calls()
                        || !(self.strict_action_claims || self.image.complete_callables)
                            && self.call_evidence.owner_head(
                                self.source,
                                frame.owner.origin,
                                frame.owner.body,
                            ) == Some(*head)) =>
            {
                let [child] = args.as_slice() else {
                    return Err(invalid("invalid contextual injection arity"));
                };
                if node.lift_mode.is_some()
                    || !matches!(&node.ty, Type::ApplyCtor(id, item)
                        if *id == *head && **item == self.source.node(*child).ty)
                {
                    return Err(invalid(
                        "contextual injection does not own this constructor or payload",
                    ));
                }
                let operand = self.expression(*child, frame, depth + 1, None)?;
                self.expect(
                    id,
                    frame,
                    Instruction::Capture(Capture::Pure {
                        dest,
                        operand,
                        head: *head,
                    }),
                )?;
            }
            ExprKind::Match { .. } | ExprKind::Recover { .. } if self.image.islands => {
                self.verify_arms(id, dest, frame, depth)?;
                return Ok(dest);
            }
            ExprKind::Pipeline(_) if self.image.islands => {
                self.verify_pipeline(id, dest, frame, depth)?;
                return Ok(dest);
            }
            ExprKind::Fallible { .. } if self.image.islands => {
                self.verify_fallible(id, dest, frame, depth)?;
            }
            ExprKind::Raise { boundary, payload } if self.image.islands => {
                if self.control_failure(frame, *boundary, node.span)?
                    != &self.source.node(*payload).ty
                {
                    return Err(invalid("raised payload differs from lexical error type"));
                }
                let payload = self.expression(*payload, frame, depth + 1, None)?;
                self.expect(
                    id,
                    frame,
                    Instruction::Control(ControlEdge::Raise { payload }),
                )?;
            }
            ExprKind::Propagate { boundary, result } if self.image.islands => {
                let Type::Result(ok, failure) = &self.source.node(*result).ty else {
                    return Err(invalid("propagation operand is not Result"));
                };
                if **ok != node.ty
                    || self.control_failure(frame, *boundary, node.span)? != failure.as_ref()
                {
                    return Err(invalid("propagation payload differs from lexical Result"));
                }
                let value = self.expression(*result, frame, depth + 1, None)?;
                self.expect(
                    id,
                    frame,
                    Instruction::Control(ControlEdge::Propagate { value, dest }),
                )?;
            }
            ExprKind::Call(Target::Builtin(CoreOp::Default), _)
                if self.image.generic_calls()
                    && (self.strict_action_claims || self.image.complete_callables) =>
            {
                let (fallback, stored) = checked_optional_default(self.source, id)
                    .ok_or_else(|| invalid("invalid optional default operands"))?;
                let stored = self.expression(stored, frame, depth + 1, None)?;
                let &Instruction::OptionalDefault {
                    stored: actual,
                    dest: target,
                    join,
                } = self.take(id, frame)?
                else {
                    return Err(invalid("missing optional default branch"));
                };
                if actual != stored || target != dest {
                    return Err(invalid(
                        "optional default branch reads or writes a foreign register",
                    ));
                }
                self.expect(id, frame, Instruction::TailArm)?;
                let source = self.expression(fallback, frame, depth + 1, None)?;
                self.expect(id, frame, Instruction::Move { dest, source })?;
                if join.0 as usize != self.pc {
                    return Err(invalid(
                        "optional default branch has a misdirected join edge",
                    ));
                }
                return Ok(dest);
            }
            ExprKind::Call(Target::Builtin(CoreOp::TableFrom), _) if table.is_some() => {
                let table = table.ok_or_else(|| invalid("missing verified table operand"))?;
                let source = self.expression(table, frame, depth + 1, None)?;
                if !self
                    .image
                    .equivalent_register_types(frame.info.registers[usize::from(source.0)], ty)
                {
                    return Err(invalid("table round trip changes its operand type"));
                }
                self.expect(id, frame, Instruction::Move { dest, source })?;
            }
            ExprKind::Call(target, args) => {
                let site = CallId(self.site as u32);
                let call = self
                    .image
                    .sites
                    .get(self.site)
                    .ok_or_else(|| invalid("missing call descriptor"))?;
                let native_prefix = (self.strict_action_claims || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.native_prefix_site(id))
                    .flatten();
                if native_prefix
                    .is_some_and(|expected| call.callee != Callee::NativePrefix(expected))
                {
                    return Err(invalid("native prefix source or retained operands differ"));
                }
                let native_prefix_return = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| {
                        self.evidence_scopes
                            .as_ref()?
                            .native_prefix_return(id, call.callee)
                    })
                    .flatten();
                if call.native_prefix_return != native_prefix_return {
                    return Err(invalid("native prefix return template differs"));
                }
                let empty_extension_return = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.empty_extension_return(id))
                    .flatten();
                if call.empty_extension_return != empty_extension_return
                    || empty_extension_return.is_some() && !matches!(call.callee, Callee::Direct(_))
                {
                    return Err(invalid("empty table extension return source differs"));
                }
                let table_materializer_return = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.table_materializer_return(id))
                    .flatten();
                if call.table_materializer_return != table_materializer_return
                    || table_materializer_return.is_some()
                        && !matches!(call.callee, Callee::Direct(_))
                {
                    return Err(invalid("table materializer return source differs"));
                }
                let table_operand_return = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.table_operand_return(id))
                    .flatten();
                if call.table_operand_return != table_operand_return
                    || table_operand_return.is_some() && !matches!(call.callee, Callee::Direct(_))
                {
                    return Err(invalid("table operand factory return source differs"));
                }
                let predicate_return = (self.strict_action_claims || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.predicate_return(id))
                    .flatten();
                if call.predicate_return != predicate_return
                    || predicate_return.is_some() && !matches!(call.callee, Callee::Direct(_))
                {
                    return Err(invalid("predicate factory return source differs"));
                }
                let deferred_extension = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.deferred_extension(id))
                    .flatten();
                if call.deferred_extension != deferred_extension
                    || deferred_extension.is_some()
                        && !matches!(
                            (target, call.callee),
                            (Target::Symbol(_), Callee::Direct(_))
                                | (Target::Builtin(CoreOp::Apply), Callee::Indirect)
                        )
                {
                    return Err(invalid("deferred table extension source differs"));
                }
                let empty_table_observer = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.empty_table_observer(id))
                    .flatten();
                if call.empty_table_observer != empty_table_observer
                    || empty_table_observer.is_some() && !matches!(call.callee, Callee::Indirect)
                {
                    return Err(invalid("empty table observer source differs"));
                }
                let empty_table_materializer = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.empty_table_materializer(id))
                    .flatten();
                if call.empty_table_materializer != empty_table_materializer
                    || empty_table_materializer.is_some()
                        && !matches!(call.callee, Callee::Indirect)
                {
                    return Err(invalid("empty table materializer source differs"));
                }
                let empty_query_application = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.empty_query_application(id))
                    .flatten();
                if call.empty_query_application != empty_query_application
                    || empty_query_application.is_some_and(|site| !site.accepts_callee(call.callee))
                {
                    return Err(invalid("empty query application source differs"));
                }
                let symbolic_query_return = (self.strict_action_claims
                    || self.image.complete_callables)
                    .then(|| self.evidence_scopes.as_ref()?.symbolic_query_return(id))
                    .flatten();
                let symbolic_plan_supplier = (self.strict_action_claims
                    || self.image.complete_callables)
                    && self
                        .evidence_scopes
                        .as_ref()
                        .is_some_and(|scopes| scopes.symbolic_plan_supplier(id));
                if call.symbolic_query_return != symbolic_query_return
                    || (symbolic_query_return.is_some() || symbolic_plan_supplier)
                        && !matches!(call.callee, Callee::Direct(_))
                {
                    return Err(invalid("symbolic query direct transfer differs"));
                }
                let native_lift = (self.image.islands
                    && node.lift_mode.is_some_and(|mode| mode != LiftMode::Scalar))
                .then(|| {
                    let ir = ExecutionIr::from_prepared(self.source);
                    if matches!(frame.owner.origin, Origin::Initializer { .. }) {
                        startup::initializer_kernel(
                            ir,
                            frame.owner.origin,
                            id,
                            &self.image.startup_claim,
                            self.image.complete_callables,
                        )
                    } else {
                        self.image.lifted_native_site(
                            ir,
                            frame.owner.origin,
                            frame.owner.body,
                            id,
                            self.strict_action_claims || self.image.complete_callables,
                        )
                    }
                })
                .flatten();
                if call.lift != node.lift_mode
                    || call.lift.is_some_and(|mode| mode != LiftMode::Scalar)
                        && native_lift.is_none()
                    || call.evidence != node.evidence
                    || call.operands.len() != args.len()
                {
                    return Err(invalid("call arity, lifting or evidence mismatch"));
                }
                let window = OperandWindow::new(frame.next_register, args.len())
                    .ok_or_else(|| invalid("operand register window overflow"))?;
                if window != call.operands {
                    return Err(invalid(
                        "call operand register window is not its ordered children",
                    ));
                }
                frame.next_register += args.len();
                self.site += 1;
                let callee = call.callee;
                let lexical = self
                    .evidence_scopes
                    .as_ref()
                    .map(|scopes| (scopes, frame.owner.body));
                let returns_to_frame = match (target, callee) {
                    (_, Callee::ScalarLift(actual))
                        if self.strict_action_claims || self.image.complete_callables =>
                    {
                        let expected = ScalarLiftSite::admit(self.source, id, |symbol| {
                            let function = *self.callables.get(&symbol)?;
                            let decl = self.image.functions.get(function.0 as usize)?;
                            Some((decl.origin, function))
                        });
                        if expected != Some(actual) {
                            return Err(invalid("invalid scalar lift declaration or signature"));
                        }
                        if actual.target.is_some() {
                            self.expect(id, frame, Instruction::Resolve(site))?;
                        }
                        false
                    }
                    (Target::Builtin(op), Callee::Scalar(actual))
                        if *op == actual
                            && scalar_kernel(*op)
                            && (scalar(&node.ty).is_some()
                                && args
                                    .iter()
                                    .all(|arg| scalar(&self.source.node(*arg).ty).is_some())
                                || (self.strict_action_claims
                                    || self.image.complete_callables)
                                    && self.evidence_scopes.as_ref().is_some_and(|scopes| {
                                        scalar_evidence::scalar_call(
                                            self.source,
                                            frame.owner.body,
                                            node,
                                            scopes,
                                        )
                                    }))
                            && crate::builtins::for_operation(*op)
                                .is_some_and(|b| b.arity == args.len()) =>
                    {
                        false
                    }
                    (Target::Builtin(CoreOp::Fold | CoreOp::Scan), Callee::Seeded(plan))
                        if self.image.islands =>
                    {
                        let ir = ExecutionIr::from_prepared(self.source);
                        let site = super::super::SeededSite::admit(ir, id).ok_or_else(|| {
                            invalid("invalid seeded reduction source or signature")
                        })?;
                        let target = |flow: super::captura::CallableFlow| {
                            let function = *self.bodies.get(&flow.body)?;
                            let code = self.image.functions.get(function.0 as usize)?;
                            let shape = &self.source.callable_descriptor(flow.body)?.shape_contract;
                            (code.arity == flow.arity
                                && code.variables.is_empty()
                                && self.image.capture_heads(function).next().is_none())
                            .then_some(SeededTarget {
                                function,
                                bound: flow.bound,
                                shaped: shape.is_some(),
                                returns_shape: shape
                                    .as_ref()
                                    .is_some_and(|shape| shape.output.is_some()),
                            })
                        };
                        if self.captura.seeded_plan(
                            self.source,
                            site,
                            self.admit_seeded_choices,
                            target,
                        ) != Some(plan)
                        {
                            return Err(invalid(
                                "reducer mode, callback owner or prefix bind differs",
                            ));
                        }
                        // Finish belongs to the kernel expression: a native
                        // callback has its own return lease and cannot skip it.
                        false
                    }
                    (Target::Builtin(op), Callee::Context(actual))
                        if self.image.generic_calls()
                            && ContextSite::supports(
                                *op,
                                self.strict_action_claims || self.image.complete_callables,
                            )
                            && ContextSite::admit(
                                self.source,
                                id,
                                &self.captura,
                                self.strict_action_claims || self.image.complete_callables,
                                |body| {
                                    // An eager plan survives into another image.
                                    if self.image.complete_callables {
                                        return None;
                                    }
                                    let function = *self.bodies.get(&body)?;
                                    let code = self.image.functions.get(function.0 as usize)?;
                                    (code.arity == 1
                                        && code.variables.is_empty()
                                        && self.image.capture_heads(function).next().is_none())
                                    .then_some(function)
                                },
                            )
                            .or_else(|| {
                                (self.strict_action_claims || self.image.complete_callables)
                                    .then(|| ContextSite::admit_dynamic(self.source, id))
                                    .flatten()
                            }) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(_), Callee::Stream(actual))
                        if self.image.islands
                            && self.checked_stream_site(frame.owner, id) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(_), Callee::Query(actual))
                        if self.image.islands && self.query_site(id) == Some(actual) =>
                    {
                        false
                    }
                    (
                        Target::NominalContext(crate::core::operation::ContextMethod::Map, method),
                        Callee::Map(actual),
                    ) if self.strict_action_claims => {
                        let expected = self.callables.get(method).and_then(|&function| {
                            let declaration = self.owners.get(function.0 as usize)?.origin;
                            MapSite::admit_authored(self.source, id, declaration, function)
                        });
                        if expected != Some(actual) {
                            return Err(invalid("invalid authored map method or signature"));
                        }
                        true
                    }
                    (_, Callee::NominalStructure(actual))
                        if (self.strict_action_claims || self.image.complete_callables)
                            && NominalStructureSite::admit(
                                self.source,
                                id,
                                |head| {
                                    frame.info.constructor(head).is_some_and(|entry| {
                                        entry.entails(crate::types::Class::TraversalEffect)
                                    })
                                },
                                |method| {
                                    let target = *self.callables.get(&method)?;
                                    Some((self.owners.get(target.0 as usize)?.origin, target))
                                },
                            ) == Some(actual) =>
                    {
                        true
                    }
                    (
                        Target::Builtin(CoreOp::Fold | CoreOp::Scan),
                        Callee::StructuralFold(actual),
                    ) if (self.strict_action_claims || self.image.complete_callables)
                        && StructuralFoldSite::admit(self.source, id, |head| {
                            frame
                                .info
                                .constructor(head)
                                .is_some_and(|entry| entry.entails(crate::types::Class::Foldable))
                        }) == Some(actual) =>
                    {
                        true
                    }
                    (Target::OrderedContext(..), Callee::OrderedTraversal(actual))
                        if (self.strict_action_claims || self.image.complete_callables)
                            && OrderedTraversalSite::admit(self.source, id, |head| {
                                frame.info.constructor(head).is_some_and(|entry| {
                                    entry.entails(crate::types::Class::Traversable)
                                })
                            }) == Some(actual) =>
                    {
                        actual.transfers_to_authored()
                    }
                    (Target::NominalContext(role, method), Callee::NominalMethod(function))
                        if (self.strict_action_claims || self.image.complete_callables)
                            && role.form().is_some()
                            && !(self.strict_action_claims
                                && *role == crate::core::operation::ContextMethod::Map)
                            && self.callables.get(method) == Some(&function)
                            && self.owners.get(function.0 as usize).is_some_and(|owner| {
                                map_site::nominal_method_call(self.source, id, owner.origin)
                            }) =>
                    {
                        true
                    }
                    (Target::Contextual(CoreOp::Map, head), Callee::Map(actual))
                        if self.image.generic_calls()
                            && actual.head == Some(*head)
                            && frame.info.constructor(*head).is_some_and(|entry| {
                                entry.entails(crate::types::Class::Functor)
                            })
                            && MapSite::admit_with_witness(
                                self.source,
                                id,
                                self.strict_action_claims || self.image.complete_callables,
                            ) == Some(actual) =>
                    {
                        actual.nominal_witness
                    }
                    (Target::Contextual(operation, _), Callee::WitnessedContext(actual))
                        if *operation != CoreOp::Map
                            && self.image.generic_calls()
                            && (self.strict_action_claims || self.image.complete_callables)
                            && WitnessedContextSite::admit(self.source, id).is_some_and(
                                |(expected, evidence)| {
                                    expected == actual
                                        && evidence.supplied_by(|head, required| {
                                            frame
                                                .info
                                                .constructor(head)
                                                .is_some_and(|entry| entry.entails(required))
                                        })
                                },
                            ) =>
                    {
                        true
                    }
                    (
                        Target::Builtin(
                            CoreOp::Map
                            | CoreOp::ArrayMap
                            | CoreOp::OptMap
                            | CoreOp::ResMap
                            | CoreOp::ResMapErr,
                        ),
                        Callee::Map(actual),
                    ) if self.image.generic_calls()
                        && MapSite::admit_with_witness(
                            self.source,
                            id,
                            self.strict_action_claims || self.image.complete_callables,
                        ) == Some(actual) =>
                    {
                        false
                    }
                    (
                        Target::Builtin(CoreOp::ComprehensionDictionary),
                        Callee::DictionaryComprehension(actual),
                    ) if (self.strict_action_claims || self.image.complete_callables)
                        && DictionarySite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (
                        Target::Builtin(CoreOp::SeqAp | CoreOp::SeqLift2),
                        Callee::SequenceApplicative(actual),
                    ) if (self.strict_action_claims || self.image.complete_callables)
                        && SequenceApplicativeSite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(op), Callee::PartialContext(actual))
                        if PartialContextSite::supports(*op)
                            && (self.strict_action_claims || self.image.complete_callables)
                            && PartialContextSite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (
                        Target::Builtin(
                            CoreOp::SequenceWindowMap
                            | CoreOp::SequenceBlockMap
                            | CoreOp::PrefixWindowMap
                            | CoreOp::SuffixWindowMap,
                        ),
                        Callee::WindowMap(actual),
                    ) if (self.strict_action_claims || self.image.complete_callables)
                        && WindowMapSite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (
                        Target::Builtin(CoreOp::SortAsc | CoreOp::SortDesc | CoreOp::ArrayGrade),
                        Callee::Sort(actual),
                    ) if self.image.generic_calls()
                        && SortSite::admit(self.source, id, lexical) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(CoreOp::SeqBind), Callee::SeqBind(actual))
                        if self.image.generic_calls()
                            && SeqBindSite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(op), Callee::Join(actual))
                        if self.image.generic_calls()
                            && JoinSite::supports(
                                *op,
                                self.strict_action_claims || self.image.complete_callables,
                            )
                            && JoinSite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(CoreOp::Filter | CoreOp::DropNa), Callee::Filter(actual))
                        if self.image.generic_calls()
                            && FilterSite::admit(
                                self.source,
                                id,
                                self.strict_action_claims || self.image.complete_callables,
                            ) == Some(actual) =>
                    {
                        false
                    }
                    (
                        Target::Builtin(CoreOp::RecOver | CoreOp::RecOverSome),
                        Callee::RecordUpdate(actual),
                    ) if (self.strict_action_claims || self.image.complete_callables)
                        && RecordUpdateSite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (
                        Target::Builtin(CoreOp::ArrayZip | CoreOp::ArrayOuter),
                        Callee::Pairwise(site),
                    ) if (self.strict_action_claims || self.image.complete_callables)
                        && PairwiseSite::admit(self.source, id) == Some(site) =>
                    {
                        false
                    }
                    (
                        Target::Builtin(CoreOp::ArrayRankMap | CoreOp::ArrayWindowMap),
                        Callee::CellMap(site),
                    ) if (self.strict_action_claims || self.image.complete_callables)
                        && CellMapSite::admit(self.source, id) == Some(site) =>
                    {
                        false
                    }
                    (
                        Target::Builtin(
                            CoreOp::ArrayRankPair
                            | CoreOp::ArrayRankMany
                            | CoreOp::ArrayCartesianMany
                            | CoreOp::AlignedMap
                            | CoreOp::SequencePairMap,
                        ),
                        Callee::MultiInput(site),
                    ) if (self.strict_action_claims || self.image.complete_callables)
                        && MultiInputSite::admit(self.source, id) == Some(site) =>
                    {
                        false
                    }
                    (Target::Builtin(op), Callee::AxisReduction(site))
                        if *op == site.operation
                            && (self.strict_action_claims || self.image.complete_callables)
                            && AxisReductionSite::admit(self.source, id) == Some(site) =>
                    {
                        false
                    }
                    (
                        Target::Builtin(CoreOp::ArrayDerivedContract),
                        Callee::DerivedContraction(site),
                    ) if (self.strict_action_claims || self.image.complete_callables)
                        && DerivedContractionSite::admit(self.source, id) == Some(site) =>
                    {
                        false
                    }
                    (Target::Builtin(op), Callee::WindowColumn(actual))
                        if WindowColumnSite::supports(*op)
                            && (self.strict_action_claims || self.image.complete_callables)
                            && WindowColumnSite::admit(
                                self.source,
                                id,
                                Some(frame.owner.origin),
                            ) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(op), Callee::Group(actual))
                        if GroupSite::supports(*op)
                            && (self.strict_action_claims || self.image.complete_callables)
                            && GroupSite::admit(
                                self.source,
                                id,
                                Some(frame.owner.origin),
                                lexical,
                            ) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(op), Callee::GroupSummary(actual))
                        if op.grouped_summary()
                            && (self.strict_action_claims || self.image.complete_callables)
                            && GroupSummarySite::admit(
                                self.source,
                                id,
                                Some(frame.owner.origin),
                            ) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(CoreOp::DistinctBy), Callee::DistinctBy(actual))
                        if (self.strict_action_claims || self.image.complete_callables)
                            && DistinctBySite::admit(
                                self.source,
                                id,
                                Some(frame.owner.origin),
                                lexical,
                            ) == Some(actual) =>
                    {
                        false
                    }
                    (
                        Target::Builtin(
                            CoreOp::TableExplode | CoreOp::TableUnpivot | CoreOp::TablePivot,
                        ),
                        Callee::TableReshape(actual),
                    ) if (self.strict_action_claims || self.image.complete_callables)
                        && TableReshapeSite::admit(self.source, id, Some(frame.owner.origin))
                            == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(CoreOp::TableSelect), Callee::TableSelect(actual))
                        if (self.strict_action_claims || self.image.complete_callables)
                            && TableSelectSite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(CoreOp::Iterate), Callee::Iterate(actual))
                        if (self.strict_action_claims || self.image.complete_callables)
                            && IterateSite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(op), Callee::SequenceReduction(actual))
                        if self.image.generic_calls()
                            && SequenceReductionSite::supports(
                                *op,
                                self.strict_action_claims || self.image.complete_callables,
                            )
                            && SequenceReductionSite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (
                        Target::Builtin(
                            CoreOp::OptTraverse | CoreOp::ResTraverse | CoreOp::SeqTraverse,
                        ),
                        Callee::ContextTraversal(actual),
                    ) if (self.strict_action_claims || self.image.complete_callables)
                        && ContextTraversalSite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(_), Callee::Numerical(actual))
                        if (self.strict_action_claims || self.image.complete_callables)
                            && NumericalSite::admit(self.source, id) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(op), Callee::Traversal(actual))
                        if self.image.islands
                            && TraversalSite::supports(*op)
                            && TraversalSite::admit(self.source, id, &self.captura, |body| {
                                let function = *self.bodies.get(&body)?;
                                let code = self.image.functions.get(function.0 as usize)?;
                                (code.arity == 1
                                    && code.variables.is_empty()
                                    && self.image.capture_heads(function).next().is_none())
                                .then_some(function)
                            }) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(op), Callee::Spectral(actual))
                        if self.image.islands
                            && (!initializer
                                || self.strict_action_claims
                                || self.image.complete_callables)
                            && SpectralSite::supports(*op)
                            && SpectralSite::admit(
                                self.source,
                                id,
                                &self.captura,
                                self.strict_action_claims || self.image.complete_callables,
                                |body| {
                                    let function = *self.bodies.get(&body)?;
                                    let code = self.image.functions.get(function.0 as usize)?;
                                    (code.arity == 1
                                        && code.variables.is_empty()
                                        && self.image.capture_heads(function).next().is_none())
                                    .then_some(function)
                                },
                            ) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Builtin(_), Callee::Native(actual))
                        if self.image.islands
                            && (actual.operation != CoreOp::StreamCollect
                                || self.checked_stream_site(frame.owner, id).is_none())
                            && (!matches!(
                                actual.operation,
                                CoreOp::QueryMaterialize | CoreOp::QueryProfile
                            ) || self.query_site(id).is_none())
                            && (if initializer {
                                let ir = ExecutionIr::from_prepared(self.source);
                                let materializer = self
                                    .image
                                    .complete_callables
                                    .then(|| {
                                        self.evidence_scopes
                                            .as_ref()?
                                            .table_materializer_kernel(ir, id)
                                    })
                                    .flatten();
                                materializer
                                    .or_else(|| {
                                        startup::initializer_kernel(
                                            ir,
                                            frame.owner.origin,
                                            id,
                                            &self.image.startup_claim,
                                            self.image.complete_callables,
                                        )
                                    })
                                    .or_else(|| {
                                        self.image.record_lens_site(
                                            ir,
                                            id,
                                            self.strict_action_claims,
                                        )
                                    })
                                    .or_else(|| {
                                        if !self.image.complete_callables {
                                            return None;
                                        }
                                        let scopes = self.evidence_scopes.as_ref()?;
                                        scopes
                                            .table_layout_count(ir, id)
                                            .or_else(|| scopes.empty_query_constructor(ir, id))
                                    })
                            } else {
                                self.image
                                    .post_operand_site(
                                        ExecutionIr::from_prepared(self.source),
                                        frame.owner.origin,
                                        id,
                                        self.strict_action_claims,
                                        self.evidence_scopes
                                            .as_ref()
                                            .map(|scopes| (scopes, frame.owner.body)),
                                    )
                                    .or(native_lift)
                            }) == Some(actual) =>
                    {
                        false
                    }
                    (Target::Symbol(symbol), Callee::WithEvidence(transfer))
                        if self.image.generic_calls()
                            && self.callables.get(symbol) == Some(&transfer.function) =>
                    {
                        let target = &self.image.functions[transfer.function.0 as usize];
                        let proof = self.call_evidence.site(
                            self.source,
                            id,
                            (frame.owner.origin, frame.owner.body),
                            (target.origin, transfer.function),
                        );
                        if proof != Some(transfer)
                            || args.len() != usize::from(target.arity)
                            || target.result != ty
                        {
                            return Err(invalid(
                                "invalid direct lexical evidence or return contract",
                            ));
                        }
                        self.expect(id, frame, Instruction::Resolve(site))?;
                        true
                    }
                    (
                        Target::Symbol(symbol),
                        Callee::Direct(actual) | Callee::Shaped(ShapeSite { target: actual, .. }),
                    ) if self.callables.get(symbol) == Some(&actual)
                        && !self.call_evidence.has_named(*symbol) =>
                    {
                        let function = &self.image.functions[actual.0 as usize];
                        let generic =
                            self.image.generic_calls() && function.has_signature_evidence();
                        let structural = self.strict_action_claims || self.image.complete_callables;
                        let compatible = |left: &Type, right: &Type| {
                            left == right || (generic || structural) && equivalent_type(left, right)
                        };
                        let owner = self.owners[actual.0 as usize].origin;
                        let decl = owner
                            .definition(self.source)
                            .ok_or_else(|| invalid("direct call owner is not a declaration"))?;
                        match call.callee {
                            Callee::Shaped(site) => {
                                if !self.image.islands
                                    || ShapeSite::admit(
                                        self.source,
                                        id,
                                        owner,
                                        actual,
                                        self.strict_action_claims || self.image.complete_callables,
                                    ) != Some(site)
                                {
                                    return Err(invalid("invalid shaped call descriptor"));
                                }
                            }
                            _ if self.source.shape_contracts(decl.symbol).is_some() => {
                                return Err(invalid("shaped call requires its checked descriptor"));
                            }
                            _ => {}
                        }
                        if args.is_empty()
                            || args.len() > usize::from(function.arity)
                            || self.image.islands
                                && (!function.variables.is_empty() && !generic
                                    || self.image.capture_heads(actual).next().is_some())
                        {
                            return Err(invalid("direct call signature mismatch"));
                        }
                        let declared = &decl.scheme.ty;
                        let mut signature = if generic {
                            node.callee_type
                                .as_ref()
                                .ok_or_else(|| invalid("generic call lacks its checked instance"))?
                        } else {
                            declared
                        };
                        if generic
                            && !signature_instance_in(
                                (self.strict_action_claims || self.image.complete_callables)
                                    .then_some(self.source),
                                declared,
                                signature,
                            )
                            || !generic
                                && node
                                    .callee_type
                                    .as_ref()
                                    .is_some_and(|checked| !compatible(checked, signature))
                        {
                            return Err(invalid("direct call specialization mismatch"));
                        }
                        for (arg, formal) in args.iter().zip(&function.registers[..args.len()]) {
                            let Type::Fun(input, next) = signature else {
                                return Err(invalid("direct call operand type mismatch"));
                            };
                            let register_type = scalar(input)
                                .or_else(|| self.whole_types.get(input.as_ref()).copied());
                            if !compatible(input, &self.source.node(*arg).ty)
                                || !generic && register_type != Some(*formal)
                            {
                                return Err(invalid("direct call operand type mismatch"));
                            }
                            signature = next;
                        }
                        if !compatible(signature, &node.ty) {
                            return Err(invalid("direct call result type mismatch"));
                        }
                        self.expect(id, frame, Instruction::Resolve(site))?;
                        let saturated = args.len() == usize::from(function.arity);
                        if saturated
                            && function.result != ty
                            && !generic
                            && !(structural
                                && self.image.equivalent_register_types(function.result, ty))
                        {
                            return Err(invalid("direct call return register type mismatch"));
                        }
                        saturated
                    }
                    (Target::Builtin(CoreOp::ApplyTuple), Callee::StagedTuple(actual))
                        if self.image.islands =>
                    {
                        let factory = self
                            .image
                            .complete_callables
                            .then(|| {
                                TuplePlan::initializer_factory(
                                    self.source,
                                    frame.owner.origin,
                                    id,
                                    |body| self.bodies.get(&body).copied(),
                                )
                            })
                            .flatten();
                        let expected = factory.or_else(|| {
                            TuplePlan::admit(
                                self.source,
                                id,
                                &self.captura,
                                self.image.generic_calls(),
                                |flow| {
                                    let function = *self.bodies.get(&flow.body)?;
                                    let decl = self.image.functions.get(function.0 as usize)?;
                                    (decl.variables.is_empty()
                                        && self.image.capture_heads(function).next().is_none()
                                        && decl.arity == flow.arity)
                                        .then_some(function)
                                },
                            )
                        });
                        if expected != Some(actual)
                            || actual.final_target().is_some_and(|last| {
                                let returned =
                                    self.image.functions[last.function.0 as usize].result;
                                returned != ty
                                    && !(matches!(actual, TuplePlan::Saturating { .. })
                                        && self
                                            .image
                                            .checked_type(returned)
                                            .zip(self.image.checked_type(ty))
                                            .is_some_and(|(a, b)| equivalent_type(&a, &b)))
                            })
                        {
                            return Err(invalid("staged tuple targets, prefixes or result differ"));
                        }
                        actual.transfers_call()
                    }
                    (
                        Target::Builtin(CoreOp::Apply),
                        actual @ (Callee::CapturedIndirect { .. } | Callee::CapturedChoice(_)),
                    ) if self.image.islands => {
                        let [callee, operand] = args.as_slice() else {
                            return Err(invalid("invalid captured call arity"));
                        };
                        let Type::Fun(input, output) = &self.source.node(*callee).ty else {
                            return Err(invalid("missing captured callable type"));
                        };
                        if !(**input == self.source.node(*operand).ty
                            || self.image.generic_calls()
                                && equivalent_type(input, &self.source.node(*operand).ty))
                            || !(**output == node.ty
                                || self.image.generic_calls() && equivalent_type(output, &node.ty))
                        {
                            return Err(invalid("invalid captured operand or result type"));
                        }
                        let ordinary = self.captura.application_flows(self.source, *callee);
                        let uses_formal = ordinary.is_none();
                        let [Some(first), second] = ordinary
                            .or_else(|| {
                                self.formal_bindings.flows(
                                    self.source,
                                    (frame.owner.origin, frame.owner.body),
                                    id,
                                )
                            })
                            .ok_or_else(|| {
                                invalid("indirect callable has no closed source owner")
                            })?
                        else {
                            return Err(invalid("indirect callable has no producer"));
                        };
                        let admit_target = |flow: captura::CallableFlow| {
                            let descriptor = self
                                .source
                                .callable_descriptor(flow.body)
                                .ok_or_else(|| invalid("missing checked callable descriptor"))?;
                            let function = *self
                                .bodies
                                .get(&flow.body)
                                .ok_or_else(|| invalid("missing captured call owner"))?;
                            let target = self
                                .image
                                .functions
                                .get(function.0 as usize)
                                .ok_or_else(|| invalid("missing captured call body"))?;
                            let saturated = flow.bound + 1 == flow.arity;
                            let lexical_head = self.call_evidence.owner_head(
                                self.source,
                                target.origin,
                                flow.body,
                            );
                            if flow.arity != target.arity
                                || !target.variables.is_empty()
                                || uses_formal && lexical_head.is_some()
                                || self.image.capture_heads(function).next().is_some()
                                    && lexical_head.is_none()
                                || descriptor.shape_contract.is_some()
                                    && shape_call::shaped_declaration(
                                        self.source,
                                        target.origin,
                                        self.strict_action_claims || self.image.complete_callables,
                                    )
                                    .is_none()
                                || saturated && target.result != ty
                            {
                                return Err(invalid("invalid captured body, prefix or result"));
                            }
                            Ok((
                                CapturedTarget {
                                    function,
                                    bound: flow.bound,
                                },
                                saturated,
                            ))
                        };
                        let (first, returns_first) = admit_target(first)?;
                        let (expected, saturated) = if let Some(second) = second {
                            let (second, returns_second) = admit_target(second)?;
                            (
                                Callee::CapturedChoice([first, second]),
                                returns_first || returns_second,
                            )
                        } else {
                            (
                                Callee::CapturedIndirect {
                                    function: first.function,
                                    bound: first.bound,
                                },
                                returns_first,
                            )
                        };
                        if actual != expected {
                            return Err(invalid(
                                "captured call producer identities or prefixes do not match HIR",
                            ));
                        }
                        saturated
                    }
                    (
                        Target::Builtin(CoreOp::Apply | CoreOp::ApplyTuple),
                        Callee::NativePrefix(actual),
                    ) if native_prefix == Some(actual) => false,
                    (Target::Builtin(CoreOp::Apply), Callee::Indirect)
                        if !self.image.islands || self.image.generic_calls() =>
                    {
                        let [callee, arg] = args.as_slice() else {
                            return Err(invalid("indirect call arity mismatch"));
                        };
                        let signature = &self.source.node(*callee).ty;
                        let Type::Fun(input, output) = signature else {
                            return Err(invalid("indirect call requires a typed function"));
                        };
                        if !self.image.islands && !callable_type(signature)
                            || !(**input == self.source.node(*arg).ty
                                || self.image.generic_calls()
                                    && equivalent_type(input, &self.source.node(*arg).ty))
                            || !(**output == node.ty
                                || self.image.generic_calls() && equivalent_type(output, &node.ty))
                        {
                            return Err(invalid("indirect call signature mismatch"));
                        }
                        self.image.generic_calls() || scalar(output).is_some()
                    }
                    _ => return Err(invalid("invalid or unsupported call target")),
                };
                for (arg, register) in args.iter().zip(window.iter()) {
                    self.expression(*arg, frame, depth + 1, Some(register))?;
                }
                let emitted_call = self.take(id, frame)?;
                self.expect(id, frame, Instruction::Finish(dest))?;
                let resume = if returns_to_frame {
                    if self.pc >= frame.info.end.0 as usize {
                        return Err(invalid("call continuation leaves its owner"));
                    }
                    Some(Pc(self.pc as u32))
                } else {
                    None
                };
                if emitted_call != &(Instruction::Call { dest, site, resume }) {
                    return Err(invalid("call continuation or destination mismatch"));
                }
                if !self
                    .formal_bindings
                    .verify_supply(self.source, id, target, args)
                {
                    return Err(invalid(
                        "callable-formal supplier differs from its checked source site",
                    ));
                }
                if !self.stream_formals.verify_supply(
                    self.source,
                    id,
                    target,
                    args,
                    callee,
                    |body| self.bodies.get(&body).copied(),
                ) {
                    return Err(invalid("invalid stream-formal supplier transfer"));
                }
                return Ok(dest);
            }
            ExprKind::Cases {
                branches,
                otherwise,
            } => {
                if frame.root_locals_frame
                    && (!frame.checking_root_tail
                        || id != frame.owner.body
                        || depth != 0
                        || branches.len() != 1)
                {
                    return Err(invalid(
                        "root slots support only one conditional at the authored tail",
                    ));
                }
                let mut joins = Vec::with_capacity(branches.len());
                for (predicate, arm) in branches {
                    if self.source.node(*predicate).ty != Type::Prim(Prim::B) {
                        return Err(invalid("conditional predicate is not Boolean"));
                    }
                    let cond = self.expression(*predicate, frame, depth + 1, None)?;
                    let &Instruction::BranchFalse { cond: actual, next } = self.take(id, frame)?
                    else {
                        return Err(invalid("missing conditional branch"));
                    };
                    if actual != cond {
                        return Err(invalid("conditional does not read its predicate"));
                    }
                    self.arm(id, *arm, dest, ty, frame, depth)?;
                    let &Instruction::Jump(join) = self.take(id, frame)? else {
                        return Err(invalid("missing conditional join jump"));
                    };
                    joins.push(join);
                    if next.0 as usize != self.pc {
                        return Err(invalid("conditional has a misdirected false edge"));
                    }
                }
                self.arm(id, *otherwise, dest, ty, frame, depth)?;
                // The next instruction belongs to the caller of this
                // expression (possibly the function return). In particular,
                // no branch may jump into another function or arm.
                let join = Pc(self.pc as u32);
                if joins.iter().any(|&edge| edge != join) {
                    return Err(invalid("conditional has a misdirected join edge"));
                }
                return Ok(dest);
            }
            _ => return Err(invalid("unsupported expression reached executable image")),
        }
        self.expect(id, frame, Instruction::Finish(dest))?;
        Ok(dest)
    }

    fn arm(
        &mut self,
        id: ExprId,
        arm: ExprId,
        dest: Reg,
        ty: Ty,
        frame: &mut Frame<'_>,
        depth: usize,
    ) -> Result<(), Error> {
        let actual_type = &self.source.node(arm).ty;
        let expected_type = &self.source.node(id).ty;
        let actual = self.frame_type(actual_type, frame, false);
        let checked = self.strict_action_claims || self.image.complete_callables;
        if !actual.is_some_and(|actual| {
            actual == ty
                || actual == Ty::Never
                || checked && control_types_match(actual_type, expected_type, true)
        }) {
            return Err(diagnose(
                self.source.node(id).span,
                "conditional arm type mismatch",
            ));
        }
        self.expect(id, frame, Instruction::TailArm)?;
        let source = self.expression(arm, frame, depth + 1, None)?;
        self.expect(id, frame, Instruction::Move { dest, source })
    }
}
