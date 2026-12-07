//! Recover authored table producers whose unresolved columns contain no
//! payloads, and verify the uses of those checked layouts.
use super::super::kernel_call::tabular_transport::{
    structural_table_row, EmptyExtension, TableMaterializer,
};
use super::native_prefix::remaining_type;
use super::table_operand::{checked_arguments, checked_arguments_with, TableOperandProof};
use super::*;
use std::collections::{HashMap, HashSet};

mod deferred;
mod unused_formals;

#[derive(Default)]
pub(super) struct TableLayouts {
    extensions: HashSet<ExprId>,
    materializers: HashMap<ExprId, TableValueKind>,
    materializer_applications: HashMap<ExprId, ExprId>,
    materializer_references: HashSet<ExprId>,
    reference_values: HashSet<ExprId>,
    extension_returns: HashMap<ExprId, ExprId>,
    materializer_returns: HashMap<ExprId, ExprId>,
    values: HashMap<ExprId, TableValueKind>,
    rejected: HashSet<ExprId>,
    rejected_passive_uses: HashSet<ExprId>,
    deferred: deferred::DeferredExtensions,
    unused_formals: HashMap<ExprId, HashSet<u32>>,
}

impl TableLayouts {
    pub(super) fn derive(
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
        aliases: &HashMap<ExprId, Vec<ExprId>>,
        operands: &mut TableOperandProof<'_>,
    ) -> Self {
        let ir = ExecutionIr::from_prepared(source);
        let mut producers: HashMap<_, _> = definitions
            .iter()
            .filter_map(|&def| {
                prove_producer(ir, bindings, scopes, operands, def).map(|proof| (def.body, proof))
            })
            .collect();
        unused_formals::record(source, scopes, &mut producers);
        let mut result = Self::default();
        for proof in producers.values() {
            match proof.layout {
                ProducerLayout::Extension(_) => {
                    result.extensions.insert(proof.origin);
                }
                ProducerLayout::Materializer(_, kind) => {
                    result.materializers.insert(proof.origin, kind);
                }
            }
        }
        let bindings_with_values = monomorphic_bindings(source, definitions);
        let mut inline = Vec::new();
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            let (operand, kind) = match &node.kind {
                ExprKind::Call(
                    Target::Builtin(operation @ (CoreOp::TableRows | CoreOp::TableFrom)),
                    _,
                ) if !result.materializers.contains_key(&origin)
                    && !scopes.witnessed_native_operand(origin, &node.ty) =>
                {
                    let Some(proof) = TableMaterializer::at(ir, origin) else {
                        continue;
                    };
                    let kind = if *operation == CoreOp::TableFrom
                        && matches!(source.node(proof.operand).ty, Type::Seq(_))
                        && operands.prove_operand(proof.operand, TableValueKind::Empty)
                    {
                        TableValueKind::Empty
                    } else if proof.has_optional_columns()
                        && operands.prove_operand(proof.operand, TableValueKind::AbsentOptionals)
                    {
                        TableValueKind::AbsentOptionals
                    } else {
                        continue;
                    };
                    result.materializers.insert(origin, kind);
                    (proof.operand, kind)
                }
                ExprKind::Call(Target::Builtin(CoreOp::Apply), _)
                    if !scopes.witnessed_native_operand(origin, &node.ty) =>
                {
                    let Some(checked) = empty_materializer_reference(source, bindings, origin)
                    else {
                        continue;
                    };
                    if !operands.prove_operand(checked.operand, TableValueKind::Empty) {
                        continue;
                    }
                    result
                        .materializer_applications
                        .insert(origin, checked.reference);
                    result.materializer_references.insert(checked.reference);
                    (checked.operand, TableValueKind::Empty)
                }
                _ => continue,
            };
            operands.admit(operand, kind);
            inline.push((origin, operand, kind));
        }
        let concrete_only: HashSet<_> = producers
            .values()
            .filter_map(|producer| match &producer.layout {
                ProducerLayout::Materializer(proof, TableValueKind::AbsentOptionals) => Some((
                    producer.origin,
                    proof.operand,
                    TableValueKind::AbsentOptionals,
                )),
                _ => None,
            })
            .chain(inline.iter().copied())
            .filter_map(|(origin, operand, kind)| {
                (!operands.protects_symbolic_uses(operand, kind)).then_some(origin)
            })
            .collect();
        let (deferred, deferred_tables) = deferred::DeferredExtensions::derive(
            source,
            bindings,
            scopes,
            &producers,
            &bindings_with_values,
            aliases,
            operands,
        );
        result.deferred = deferred;
        let mut values: Vec<_> = deferred_tables
            .into_iter()
            .map(|origin| (origin, TableValueKind::Empty))
            .collect();
        for (origin, _, kind) in inline {
            if concrete_only.contains(&origin) {
                result.rejected.insert(origin);
            } else {
                values.push((origin, kind));
            }
        }
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            let symbol = match &node.kind {
                ExprKind::Call(Target::Symbol(symbol), _)
                | ExprKind::Reference(Target::Symbol(symbol)) => *symbol,
                _ => continue,
            };
            let Some(producer) = bindings.callable_body(symbol) else {
                continue;
            };
            let Some(proof) = producers.get(&producer) else {
                continue;
            };
            let def = proof.definition;
            match &node.kind {
                ExprKind::Call(_, args) if args.len() == def.formals.len() => {
                    if !proof.closures.is_empty() {
                        if result.deferred.site(origin).is_none()
                            && !(proof.checked_factory_arguments(source, scopes, origin, args)
                                && scopes.witnessed_native_operand(origin, &node.ty))
                        {
                            result.rejected.insert(origin);
                        }
                        continue;
                    }
                    let Some(symbolic) =
                        prove_call(source, scopes, origin, def, &proof.layout, args)
                    else {
                        result.rejected.insert(origin);
                        continue;
                    };
                    if symbolic && concrete_only.contains(&proof.origin) {
                        result.rejected.insert(origin);
                        continue;
                    }
                    let kind = match proof.layout {
                        ProducerLayout::Extension(_) => {
                            result.extension_returns.insert(origin, proof.origin);
                            TableValueKind::Empty
                        }
                        ProducerLayout::Materializer(_, kind) => {
                            result.materializer_returns.insert(origin, proof.origin);
                            kind
                        }
                    };
                    if symbolic {
                        values.push((origin, kind));
                    }
                }
                _ if node.ty.find_map(Type::variable_id).is_some()
                    && (proof.closures.is_empty()
                        || !scopes.witnessed_native_operand(origin, &node.ty)) =>
                {
                    result.rejected.insert(origin);
                }
                _ => {}
            }
        }
        while let Some((origin, kind)) = values.pop() {
            if result.values.insert(origin, kind).is_some() {
                continue;
            }
            if let Some(reads) = aliases.get(&origin) {
                values.extend(reads.iter().map(|&read| (read, kind)));
            }
            if bindings_with_values.contains(&origin) {
                continue;
            }
            let allowed = match scopes.parents[origin.0].map(ExprId) {
                Some(parent) => {
                    passive_observation(source, bindings, parent, origin, kind)
                        || empty_query::admits_source_operand(ir, bindings, parent, origin)
                }
                // A direct function return still needs an independently
                // verified producer and return site.
                None => {
                    let materialized_here = result.materializers.contains_key(&origin)
                        || result.materializer_applications.contains_key(&origin)
                        || result.deferred.site(origin).is_some();
                    !(kind == TableValueKind::Empty && materialized_here)
                }
            };
            if !allowed {
                if scopes.parents[origin.0].is_some() {
                    result.rejected_passive_uses.insert(origin);
                } else {
                    result.rejected.insert(origin);
                }
            }
        }
        result.check_reference_uses(source, bindings, scopes, definitions);
        result.unused_formals = producers
            .into_iter()
            .filter_map(|(origin, producer)| {
                (!producer.unused_formals.is_empty()).then_some((origin, producer.unused_formals))
            })
            .collect();
        result
    }

    fn check_reference_uses(
        &mut self,
        source: &HirProgram,
        bindings: &captura::CapturaBindings,
        scopes: &evidence_scope::EvidenceScopes,
        definitions: &[&Definition],
    ) {
        if self.materializer_references.is_empty() {
            return;
        }
        let stored: HashSet<_> = definitions
            .iter()
            .filter_map(|def| {
                (def.formals.is_empty()
                    && def.scheme.row_lacks.is_empty()
                    && def.scheme.constraints.is_empty())
                .then_some(def.body)
            })
            .collect();
        for (index, node) in source.arena.iter().enumerate() {
            let origin = ExprId(index);
            if !matches!(node.ty, Type::Fun(..))
                || scopes.witnessed_native_operand(origin, &node.ty)
            {
                continue;
            }
            let mut reference = origin;
            for _ in 0..32 {
                if self.materializer_references.contains(&reference) {
                    self.reference_values.insert(origin);
                    let applied = scopes.parents[index].is_some_and(|parent| {
                        self.materializer_applications.get(&ExprId(parent)) == Some(&reference)
                            && matches!(&source.arena[parent].kind, ExprKind::Call(_, args)
                                if args.first() == Some(&origin))
                    });
                    if !stored.contains(&origin) && !applied {
                        self.rejected.insert(origin);
                    }
                    break;
                }
                let ExprKind::Load(symbol) = source.node(reference).kind else {
                    break;
                };
                let Some(value) = bindings.immutable_value(symbol) else {
                    break;
                };
                reference = value;
            }
        }
    }

    pub(super) fn extension(&self, origin: ExprId) -> bool {
        self.extensions.contains(&origin)
    }

    pub(super) fn materializer(&self, origin: ExprId) -> Option<TableValueKind> {
        self.materializers.get(&origin).copied()
    }

    pub(super) fn value(&self, origin: ExprId) -> Option<TableValueKind> {
        self.values.get(&origin).copied()
    }

    pub(super) fn materializer_application(&self, origin: ExprId) -> Option<ExprId> {
        self.materializer_applications.get(&origin).copied()
    }

    pub(super) fn materializer_reference(&self, origin: ExprId) -> bool {
        self.materializer_references.contains(&origin)
    }

    pub(super) fn retains_reference(&self, origin: ExprId) -> bool {
        self.reference_values.contains(&origin)
    }

    pub(super) fn rejects(&self, origin: ExprId) -> bool {
        self.rejected.contains(&origin) || self.deferred.rejects(origin)
    }

    pub(super) fn rejects_passive_use(&self, origin: ExprId) -> bool {
        self.rejected_passive_uses.contains(&origin)
    }

    pub(super) fn deferred_extension(&self, origin: ExprId) -> Option<DeferredExtensionSite> {
        self.deferred.site(origin)
    }

    pub(super) fn retains_deferred_extension(&self, origin: ExprId) -> bool {
        self.deferred.retains(origin)
    }

    pub(super) fn omits_ordinary_capture(
        &self,
        body: ExprId,
        owner: ExprId,
        variable: u32,
    ) -> bool {
        self.deferred.vacant_capture(body, variable)
            || self
                .unused_formals
                .get(&owner)
                .is_some_and(|variables| variables.contains(&variable))
    }

    pub(super) fn extension_return(&self, origin: ExprId) -> Option<ExprId> {
        self.extension_returns.get(&origin).copied()
    }

    pub(super) fn materializer_return(&self, origin: ExprId) -> Option<ExprId> {
        self.materializer_returns.get(&origin).copied()
    }
}

fn empty_materializer_reference<'a>(
    source: &'a HirProgram,
    bindings: &captura::CapturaBindings,
    origin: ExprId,
) -> Option<native_callable::UnaryCoreReference<'a>> {
    let checked = native_callable::checked_unary_core_reference(source, bindings, origin)?;
    let reference = source.node(checked.reference);
    let Type::Fun(input, output) = &reference.ty else {
        return None;
    };
    let exact = super::super::NativeKernelSite::passive_empty_table_from_reference;
    (checked.operation == CoreOp::TableFrom
        && reference.evidence.is_none()
        && exact(input, output)
        && exact(checked.input, checked.output))
    .then_some(checked)
}

pub(super) fn monomorphic_bindings(
    source: &HirProgram,
    definitions: &[&Definition],
) -> HashSet<ExprId> {
    definitions
        .iter()
        .filter_map(|def| {
            (def.formals.is_empty()
                && def.scheme.vars.is_empty()
                && def.scheme.row_lacks.is_empty()
                && def.scheme.constraints.is_empty()
                && def.scheme.ty == source.node(def.body).ty)
                .then_some(def.body)
        })
        .collect()
}

pub(super) fn passive_observation(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    parent: ExprId,
    operand: ExprId,
    kind: TableValueKind,
) -> bool {
    let node = source.node(parent);
    let direct = match &node.kind {
        ExprKind::Call(Target::Builtin(operation), args) if args.as_slice() == [operand] => {
            match operation {
                CoreOp::TableSchemaInfo | CoreOp::TableDescribeInfo | CoreOp::Count => true,
                CoreOp::IoPrint => ContextSite::leaf_source(source, parent),
                _ => false,
            }
        }
        ExprKind::Call(Target::Projection(_), _) => {
            passive_column_projection(source, parent, operand)
        }
        _ => false,
    };
    direct
        || empty_table_observer::admit_for_operand(source, bindings, parent, operand, kind)
            .is_some()
}

pub(super) fn passive_column_projection(
    source: &HirProgram,
    origin: ExprId,
    operand: ExprId,
) -> bool {
    let node = source.node(origin);
    let ExprKind::Call(Target::Projection(field), args) = &node.kind else {
        return false;
    };
    let input = &source.node(operand).ty;
    let fixed_layout = matches!(input, Type::Table(row) if matches!(row.as_ref(),
        Type::Record(row) if row.tail.is_none()) || matches!(row.as_ref(), Type::Tuple(_)));
    args.as_slice() == [operand]
        && fixed_layout
        && matches!(&node.ty, Type::Seq(item) if item.find_map(Type::variable_id).is_none())
        && node.lift_mode.is_none()
        && node.callee_type.is_none()
        && node.table_schema.is_none()
        && matches!(&node.evidence, Some(Operation::Builtin(name))
            if name.strip_prefix('.') == Some(field.as_ref()))
        && structural_projection(Some(source), input, field, &node.ty, true).is_some()
}

enum ProducerLayout<'a> {
    Extension(EmptyExtension<'a>),
    Materializer(TableMaterializer<'a>, TableValueKind),
}

struct TableProducer<'a> {
    definition: &'a Definition,
    origin: ExprId,
    layout: ProducerLayout<'a>,
    closures: Vec<ReturnedClosure>,
    unused_formals: HashSet<u32>,
}

impl TableProducer<'_> {
    fn checked_factory_arguments(
        &self,
        source: &HirProgram,
        scopes: &evidence_scope::EvidenceScopes,
        origin: ExprId,
        args: &[ExprId],
    ) -> bool {
        checked_arguments_with(
            source,
            origin,
            &self.definition.scheme.ty,
            args,
            |formal, argument| {
                scopes.witnessed_native_operand(origin, &source.node(argument).ty)
                    || unused_formals::optional_variable(formal)
                        .is_some_and(|variable| self.unused_formals.contains(&variable))
                        && unused_formals::authored_absence(source, argument)
            },
        )
    }
}

fn prove_producer<'a>(
    ir: ExecutionIr<'a>,
    bindings: &captura::CapturaBindings,
    scopes: &evidence_scope::EvidenceScopes,
    operands: &mut TableOperandProof<'_>,
    def: &'a Definition,
) -> Option<TableProducer<'a>> {
    if def.formals.is_empty()
        || !def.scheme.constraints.is_empty()
        || ir.program().shape_contracts(def.symbol).is_some()
    {
        return None;
    }
    let source = ir.program();
    let closures = checked_returned_closures(source, def).unwrap_or_default();
    let body = closures.last().map_or(def.body, |closure| closure.body);
    let arity = def.formals.len() + closures.iter().map(|closure| closure.arity).sum::<usize>();
    let origin = table_origin(source, bindings, body)?;
    // A local alias may return this activation's authored table. A
    // separately published table cannot acquire this activation's layout.
    if !std::iter::successors(Some(origin), |id| scopes.parents[id.0].map(ExprId))
        .any(|ancestor| ancestor == body)
    {
        return None;
    }
    let result = remaining_type(&def.scheme.ty, arity)?;
    if let Some(proof) = TableMaterializer::at(ir, origin) {
        if !closures.is_empty() || !equivalent_type(result, proof.output) {
            return None;
        }
        let mut unwitnessed = false;
        let invalid = proof.output.find_map(|ty| {
            let Type::Var(id) = ty else {
                return None;
            };
            if scopes.formal_type(origin, *id) {
                return None;
            }
            unwitnessed = true;
            (!def.scheme.vars.contains(id)).then_some(())
        });
        if !unwitnessed || invalid.is_some() {
            return None;
        }
        let kind = if operands.prove_operand(proof.operand, TableValueKind::Empty) {
            TableValueKind::Empty
        } else if proof.has_optional_columns()
            && operands.prove_operand(proof.operand, TableValueKind::AbsentOptionals)
        {
            TableValueKind::AbsentOptionals
        } else {
            return None;
        };
        operands.admit(proof.operand, kind);
        return Some(TableProducer {
            definition: def,
            origin,
            layout: ProducerLayout::Materializer(proof, kind),
            closures,
            unused_formals: HashSet::new(),
        });
    }
    let proof = EmptyExtension::at(ir, origin)?;
    let row = structural_table_row(proof.output)?;
    let vacancy = |variable| {
        def.scheme.vars.contains(&variable)
            && row
                .fields
                .iter()
                .any(|(name, _)| proof.vacant_variable(name) == Some(variable))
    };
    let evidence = ResidualRowEvidence {
        definition: None,
        lexical: Some((scopes, origin)),
    };
    if !equivalent_type(result, proof.output)
        || !row.fields.iter().any(|(name, _)| {
            proof
                .vacant_variable(name)
                .is_some_and(|id| !scopes.formal_type(origin, id) && vacancy(id))
        })
        || !evidence.proves_types(&[proof.columns_type, proof.input], proof.output, vacancy)
        || !operands.prove_operand(proof.columns, TableValueKind::Empty)
    {
        return None;
    }
    operands.admit(proof.columns, TableValueKind::Empty);
    Some(TableProducer {
        definition: def,
        origin,
        layout: ProducerLayout::Extension(proof),
        closures,
        unused_formals: HashSet::new(),
    })
}

fn table_origin(
    source: &HirProgram,
    bindings: &captura::CapturaBindings,
    mut origin: ExprId,
) -> Option<ExprId> {
    for _ in 0..32 {
        let node = source.node(origin);
        let next = match &node.kind {
            ExprKind::Call(
                Target::Builtin(CoreOp::Extend | CoreOp::TableRows | CoreOp::TableFrom),
                _,
            ) => return Some(origin),
            ExprKind::Block {
                suspended: false,
                tail: Some(next),
                ..
            } => *next,
            ExprKind::Load(symbol) => bindings.immutable_value(*symbol)?,
            _ => return None,
        };
        if !equivalent_type(&source.node(next).ty, &node.ty) {
            return None;
        }
        origin = next;
    }
    None
}

/// Return whether the exact direct call leaves a vacant type unwitnessed.
fn prove_call(
    source: &HirProgram,
    scopes: &evidence_scope::EvidenceScopes,
    origin: ExprId,
    def: &Definition,
    proof: &ProducerLayout<'_>,
    args: &[ExprId],
) -> Option<bool> {
    let node = source.node(origin);
    if node.table_schema != source.instance_schema(&node.ty)
        || !checked_arguments(source, scopes, origin, &def.scheme.ty, args)
    {
        return None;
    }
    let witnessed = |ty: &Type| scopes.witnessed_native_operand(origin, ty);
    let proof = match proof {
        ProducerLayout::Extension(proof) => proof,
        ProducerLayout::Materializer(proof, _) => {
            // A witnessed cell type can itself contain a row that is
            // resolved before dispatch. The symbolic exception still
            // requires a layout with no unresolved row variables.
            let symbolic = !witnessed(&node.ty);
            return (!symbolic || proof.accepts_layout(source, &node.ty)).then_some(symbolic);
        }
    };
    prove_extension_result(scopes, origin, &node.ty, proof).then(|| !witnessed(&node.ty))
}

fn prove_extension_result(
    scopes: &evidence_scope::EvidenceScopes,
    origin: ExprId,
    result: &Type,
    proof: &EmptyExtension<'_>,
) -> bool {
    let Some(output) = structural_table_row(result) else {
        return false;
    };
    output.tail.is_none_or(|tail| {
        scopes.row_exclusions(origin, tail).is_some_and(|excluded| {
            output
                .fields
                .iter()
                .all(|(name, _)| excluded.contains(name))
        })
    }) && proof.covers_result_fields(output, |ty| scopes.witnessed_native_operand(origin, ty))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{KernelFamily, TableSchema};

    const SOURCE: &str = r#"<< df
grow(rows:#.{id:z, | ~r}):#.{id:z,x:~a,y:~a,z:~b, | ~r} := df.extend .{y := [], z := [], x := []} rows
other(rows:#.{id:z, | ~r}):#.{id:z,x:~a,y:~a,z:~b, | ~r} := df.extend .{y := [], z := [], x := []} rows
empty:#.{tag:s,id:z} := #[]
kept := grow empty
alias := kept
total := # alias
"#;

    const MATERIALIZERS: &str = r#"<< df
nil(unit:()):[(n,?~a,~a)] := []
columns(unit:()):.{id:[z],cell:[~a]} := .{cell := [], id := []}
literal(unit:()):#(n,?~a,~a) := #[]
rows(unit:()):#(n,?~a,~a) := #: (nil unit)
packed(unit:()):#.{cell:~a,id:z} := #: (columns unit)
held_literal := literal ()
alias := held_literal
held_rows := rows ()
held_packed := packed ()
total := # alias
"#;

    const ABSENT_MATERIALIZERS: &str = r#"<< df
columns(unit:()):.{id:[z],reason:[?~t]} := .{reason := [?0 ?0], id := [1z 2z]}
packed(unit:()):#.{id:z,reason:?~t} := #: (columns unit)
held := packed ()
alias := held
held_inline := #[.{id := 3z, reason := ?0}]
total := # alias
inline_total := # held_inline
"#;

    const FIRST_CLASS_EMPTY_MATERIALIZERS: &str = r#"<< df
<< query
nil(unit:()):[.{label:s, cell:~t}] := []
nil_positional(unit:()):[(n, ~t)] := []
convert:[.{label:s, cell:~t}] -> #.{label:s, cell:~t} := & #:
assemble:[(n, ~t)] -> #(n, ~t) := & #:
converter := convert
rows := nil ()
made := @ converter rows
positioned := @ assemble (nil_positional ())
direct := #: (nil ())
!^ =>
    ! print (df.schema made, # positioned, @ &df.schema direct)
"#;

    fn scopes(source: &HirProgram) -> evidence_scope::EvidenceScopes {
        evidence_scope::EvidenceScopes::derive(source, &captura::CapturaBindings::new(source, true))
            .unwrap()
    }

    #[test]
    fn unary_empty_materializers_require_the_exact_unbound_reference_and_operand() {
        let syntax = crate::parser::parse(FIRST_CLASS_EMPTY_MATERIALIZERS).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let definitions: Vec<_> = source.groups.iter().flatten().collect();
        let [_, _, convert, assemble, _, _, made, positioned, direct] = definitions.as_slice()
        else {
            panic!("unexpected materializer definitions");
        };
        let proof = scopes(source);
        assert_eq!(
            proof.empty_table_materializer(made.body),
            Some(convert.body)
        );
        assert_eq!(
            proof.empty_table_materializer(positioned.body),
            Some(assemble.body)
        );
        assert_eq!(
            proof.table_materializer_kind(direct.body),
            Some(TableValueKind::Empty)
        );
        let mut image = lower::complete_startup(ir).expect("verified fixed-layout materializers");
        verify::module(ir, &image).unwrap();
        let site = image
            .sites
            .iter()
            .position(|call| call.empty_table_materializer == Some(convert.body))
            .unwrap();
        for forged in [None, Some(assemble.body)] {
            image.sites[site].empty_table_materializer = forged;
            assert!(verify::module(ir, &image).is_err());
        }
        image.sites[site].empty_table_materializer = Some(convert.body);
        let mut wrong_schema = source.clone();
        wrong_schema.arena[convert.body.0].table_schema = None;
        assert!(scopes(&wrong_schema)
            .empty_table_materializer(made.body)
            .is_none());
        assert!(verify::module(ExecutionIr::from_prepared(&wrong_schema), &image).is_err());
        let mut duplicate_input = source.clone();
        let Type::Fun(input, _) = &mut duplicate_input.arena[convert.body.0].ty else {
            unreachable!();
        };
        let Type::Seq(row) = input.as_mut() else {
            unreachable!();
        };
        let Type::Record(row) = row.as_mut() else {
            unreachable!();
        };
        row.fields[1] = row.fields[0].clone();
        assert!(scopes(&duplicate_input)
            .empty_table_materializer(made.body)
            .is_none());
        assert!(verify::module(ExecutionIr::from_prepared(&duplicate_input), &image).is_err());
        let mut wrong_application = source.clone();
        wrong_application.arena[made.body.0].evidence = None;
        assert!(scopes(&wrong_application)
            .empty_table_materializer(made.body)
            .is_none());
        assert!(verify::module(ExecutionIr::from_prepared(&wrong_application), &image).is_err());
    }

    #[test]
    fn new_empty_materializers_supply_existing_callback_free_queries() {
        let text = FIRST_CLASS_EMPTY_MATERIALIZERS.to_owned()
            + concat!(
                "    ! print (df.schema (query.run (query.limit 2n (query.from direct))))\n",
                "    ! print (df.schema (@ &query.run (query.limit 0n (@ &query.from made))))\n",
            );
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let startup = ExecutableModule::admit_complete_startup_plan(ir)
            .unwrap()
            .expect("verified materializer startup");
        let (_, selection) = startup.select(ir, None).unwrap();
        let actions = ExecutableModule::admit_composed_actions(ir, selection.plan().unwrap())
            .unwrap()
            .expect("verified callback-free queries over the exact materializers");
        assert!(actions.sites.iter().any(|call| {
            matches!(call.callee, Callee::Query(query) if query.empty_plan.is_some())
        }));
        assert!(actions.sites.iter().any(|call| {
            matches!(
                call.empty_query_application,
                Some(EmptyQueryApplication::Terminal {
                    operation: CoreOp::QueryMaterialize,
                    ..
                })
            )
        }));
    }

    #[test]
    fn empty_materializers_compose_with_first_class_values_and_queries() {
        for (source, expected) in [
            (
                FIRST_CLASS_EMPTY_MATERIALIZERS.replace(
                    "made := @ converter rows",
                    "unrelated := @ & # rows\nmade := @ converter rows",
                ),
                "([(label, s) (cell, ~t19)], 0, [(label, s) (cell, ~t26)])\n",
            ),
            (
                FIRST_CLASS_EMPTY_MATERIALIZERS.replace("df.schema made,", "query.from made,"),
                "(<query>, 0, [(label, s) (cell, ~t22)])\n",
            ),
            (
                FIRST_CLASS_EMPTY_MATERIALIZERS
                    .replace(
                        "!^ =>",
                        "reshape(rows:#.{label:s,cell:~t}):#.{label:s,cell:~t} := df.take 0n rows\n!^ =>",
                    )
                    .replace(
                        "df.schema made,",
                        "df.schema (query.run (query.reshape &reshape (query.from made))),",
                    ),
                "([(label, s) (cell, ~t15)], 0, [(label, s) (cell, ~t22)])\n",
            ),
            (
                FIRST_CLASS_EMPTY_MATERIALIZERS.replace("df.schema made,", "converter,"),
                "(<function>, 0, [(label, s) (cell, ~t22)])\n",
            ),
        ] {
            super::super::generic_tests::compare_instances(&source, expected.as_bytes());
        }
    }

    #[test]
    fn empty_extension_returns_require_the_exact_checked_producer() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let definitions: Vec<_> = source.groups.iter().flatten().collect();
        let grow = definitions[0].body;
        let other = definitions[1].body;
        let retained = definitions[3].body;
        let alias = definitions[4].body;
        let total = definitions[5].body;
        let proof = scopes(source);
        assert!(proof.empty_extension_origin(grow));
        assert_eq!(proof.empty_extension_return(retained), Some(grow));
        assert!(proof.local_value(alias) && !proof.rejects_table_layout_use(alias));
        assert!(proof.table_layout_count(ir, total).is_some());
        let mut image =
            lower::complete_startup(ir).expect("checked named producer and eager alias");
        verify::module(ir, &image).unwrap();
        let call = image
            .sites
            .iter()
            .position(|call| call.empty_extension_return == Some(grow))
            .unwrap();
        for forged in [None, Some(other)] {
            image.sites[call].empty_extension_return = forged;
            assert!(verify::module(ir, &image).is_err());
        }

        let mut forged = source.clone();
        let ExprKind::Call(_, args) = &mut forged.arena[total.0].kind else {
            unreachable!();
        };
        args[0] = definitions[2].body;
        assert!(proof
            .table_layout_count(ExecutionIr::from_prepared(&forged), total)
            .is_none());
    }

    #[test]
    fn empty_extension_needs_literal_columns_and_checked_exclusions() {
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let mut forged = source.clone();
        let grow = forged.groups.iter_mut().flatten().next().unwrap();
        let origin = grow.body;
        let row = grow.scheme.row_lacks.values_mut().next().unwrap();
        assert!(row.remove("x"));
        assert!(!scopes(&forged).empty_extension_origin(origin));

        let mut forged = source.clone();
        let ExprKind::Call(_, args) = &source.node(origin).kind else {
            unreachable!();
        };
        let ExprKind::Record(fields) = &source.node(args[0]).kind else {
            unreachable!();
        };
        forged.arena[fields[0].1 .0].kind = source.node(args[1]).kind.clone();
        assert!(!scopes(&forged).empty_extension_origin(origin));

        let mut forged = source.clone();
        forged.arena[origin.0].table_schema =
            Some(std::rc::Rc::new(TableSchema::Named(Vec::new())));
        assert!(EmptyExtension::at(ExecutionIr::from_prepared(&forged), origin).is_none());
    }

    #[test]
    fn open_and_closed_empty_extension_producers_keep_the_live_layout_guard() {
        let closed = SOURCE
            .replace(", | ~r", "")
            .replace("empty:#.{tag:s,id:z}", "empty:#.{id:z}");
        for text in [SOURCE, closed.as_str()] {
            let syntax = crate::parser::parse(text).unwrap();
            let prepared =
                crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
            let ir = prepared.execution_ir();
            let grow = ir.program().groups.iter().flatten().next().unwrap().body;
            let mut image = lower::complete_startup(ir).expect("certified empty extension");
            verify::module(ir, &image).unwrap();
            let (call, mut kernel) = image
                .sites
                .iter_mut()
                .find_map(|call| match call.callee {
                    Callee::Native(kernel) if kernel.origin == grow => Some((call, kernel)),
                    _ => None,
                })
                .unwrap();
            assert_eq!(kernel.family, KernelFamily::EmptyExtension);
            kernel.family = KernelFamily::Leaf;
            call.callee = Callee::Native(kernel);
            assert!(verify::module(ir, &image).is_err());
        }
    }

    #[test]
    fn indirect_empty_extension_uses_the_ordinary_call_contract() {
        let text = SOURCE
            .replace("kept := grow empty", "kept := @ &grow empty")
            .replace("total := # alias\n", "");
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let reference = source
            .arena
            .iter()
            .position(|node| matches!(node.kind, ExprKind::Reference(Target::Symbol(_))))
            .map(ExprId)
            .unwrap();
        assert!(scopes(source).rejects_table_layout_use(reference));
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("ordinary indirect call");
        verify::module(ir, &image).unwrap();
        assert!(image
            .sites
            .iter()
            .all(|site| site.empty_extension_return.is_none()));
    }

    #[test]
    fn materializers_require_exact_producers_and_keep_the_checked_layout_guard() {
        let syntax = crate::parser::parse(MATERIALIZERS).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let definitions: Vec<_> = source.groups.iter().flatten().collect();
        let literal = definitions[2].body;
        let rows = definitions[3].body;
        let packed = definitions[4].body;
        let alias = definitions[6].body;
        let total = definitions[9].body;
        let proof = scopes(source);
        assert_eq!(
            proof.verified_table_layout(alias),
            Some(TableValueKind::Empty)
        );
        assert!(proof.table_layout_count(ir, total).is_some());

        let lower = || lower::complete_startup(ir).expect("verified empty table producers");
        let mut image = lower();
        verify::module(ir, &image).unwrap();
        for producer in [literal, rows, packed] {
            assert_eq!(
                proof.table_materializer_kind(producer),
                Some(TableValueKind::Empty)
            );
            assert!(image.sites.iter().any(|site| {
                matches!(site.callee, Callee::Native(kernel)
                    if kernel.origin == producer && kernel.family == KernelFamily::EmptyTable)
            }));
        }
        let call = image
            .sites
            .iter_mut()
            .find(|site| site.table_materializer_return == Some(literal))
            .unwrap();
        call.table_materializer_return = Some(rows);
        assert!(verify::module(ir, &image).is_err());

        let mut image = lower();
        let (call, mut kernel) = image
            .sites
            .iter_mut()
            .find_map(|site| match site.callee {
                Callee::Native(kernel) if kernel.origin == packed => Some((site, kernel)),
                _ => None,
            })
            .unwrap();
        kernel.family = KernelFamily::Leaf;
        call.callee = Callee::Native(kernel);
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn materializers_need_an_authored_layout_and_empty_operands() {
        let syntax = crate::parser::parse(MATERIALIZERS).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let definitions: Vec<_> = source.groups.iter().flatten().collect();
        let literal = definitions[2].body;
        let mut forged = source.clone();
        forged.arena[literal.0].table_schema = None;
        assert!(scopes(&forged).table_materializer_kind(literal).is_none());

        let computed = MATERIALIZERS.replace(
            "nil(unit:()):[(n,?~a,~a)] := []",
            "nil(unit:()):[(n,?~a,~a)] := df.take 0n []",
        );
        let syntax = crate::parser::parse(&computed).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let rows = source.groups.iter().flatten().nth(3).unwrap().body;
        assert_eq!(
            scopes(source).table_materializer_kind(rows),
            Some(TableValueKind::Empty)
        );
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("checked slice of an empty sequence");
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn materializer_preserves_a_cell_layout_witnessed_by_the_caller() {
        let syntax = crate::parser::parse(
            r#"<< df
empty(unit:()):#.{cell:~a} := #[]
build(witness:.{id:z, | ~r}):#.{cell:.{id:z, | ~r}} := empty ()
witness := .{id := 1z, tag := "has a witness"}
retained := build witness
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("existing nested row witness");
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn absent_materializers_and_operand_returns_keep_their_exact_proof_kind() {
        let syntax = crate::parser::parse(ABSENT_MATERIALIZERS).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let source = ir.program();
        let definitions: Vec<_> = source.groups.iter().flatten().collect();
        let columns = definitions[0].body;
        let packed = definitions[1].body;
        let alias = definitions[3].body;
        let inline = definitions[4].body;
        let proof = scopes(source);
        assert_eq!(
            proof.verified_table_layout(alias),
            Some(TableValueKind::AbsentOptionals)
        );
        assert_eq!(
            proof.table_materializer_kind(inline),
            Some(TableValueKind::AbsentOptionals)
        );

        let lower = || lower::complete_startup(ir).expect("verified absent-column materializers");
        let mut image = lower();
        verify::module(ir, &image).unwrap();
        let returned = image
            .sites
            .iter_mut()
            .find_map(|site| site.table_operand_return.as_mut())
            .unwrap();
        assert_eq!(
            (returned.origin, returned.kind),
            (columns, TableValueKind::AbsentOptionals)
        );
        returned.kind = TableValueKind::Empty;
        assert!(verify::module(ir, &image).is_err());

        let mut image = lower();
        let (call, mut kernel) = image
            .sites
            .iter_mut()
            .find_map(|site| match site.callee {
                Callee::Native(kernel) if kernel.origin == packed => Some((site, kernel)),
                _ => None,
            })
            .unwrap();
        assert_eq!(kernel.family, KernelFamily::AbsentTable);
        kernel.family = KernelFamily::EmptyTable;
        call.callee = Callee::Native(kernel);
        assert!(verify::module(ir, &image).is_err());
    }

    #[test]
    fn sibling_operand_reads_allow_direct_and_first_class_counts() {
        const SOURCE: &str = r#"<< df
rows(unit:()):[.{tag:s,cell:?~t}] := [.{tag := "row", cell := ?0}]
make(unit:()):#.{tag:s,cell:?~t} :=
    =>
        held := rows unit
        size := # held
        #: held
retained := make ()
"#;
        let syntax = crate::parser::parse(SOURCE).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let count = ir
            .program()
            .arena
            .iter()
            .position(|node| matches!(node.kind, ExprKind::Call(Target::Builtin(CoreOp::Count), _)))
            .map(ExprId)
            .unwrap();
        assert!(scopes(ir.program()).table_layout_count(ir, count).is_some());
        let image = lower::complete_startup(ir).expect("certified length observation");
        verify::module(ir, &image).unwrap();

        let text = SOURCE.replace("# held", "@ & # held");
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let retained = source.groups.iter().flatten().last().unwrap().body;
        assert!(scopes(source).rejects_table_layout_use(retained));
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("ordinary first-class count");
        verify::module(ir, &image).unwrap();

        let text = SOURCE.replace("retained :=", "retained:#.{tag:s,cell:?n} :=");
        let syntax = crate::parser::parse(&text).unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("concretely typed sibling operand");
        verify::module(ir, &image).unwrap();
    }

    #[test]
    fn present_optional_payloads_use_ordinary_materialization() {
        let syntax = crate::parser::parse(
            r#"<< df
make(unit:()):#.{id:z,reason:?[~t]} := #[.{id := 1z, reason := ?1 []}]
retained := make ()
"#,
        )
        .unwrap();
        let prepared = crate::semantic::prepare(&syntax, crate::semantic::Mode::Script).unwrap();
        let source = prepared.hir();
        let producer = source.groups.iter().flatten().next().unwrap().body;
        assert!(scopes(source).table_materializer_kind(producer).is_none());
        let ir = prepared.execution_ir();
        let image = lower::complete_startup(ir).expect("ordinary optional row materialization");
        verify::module(ir, &image).unwrap();
    }
}
